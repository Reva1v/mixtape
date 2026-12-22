//! HLS segments to ADTS: a small MPEG-TS demuxer (PAT, PMT, the first AAC stream, PES
//! reassembly) and a pass-through for segments that already are raw ADTS. Pure bytes in, bytes
//! out; [`crate::live`] feeds the result into `mixtape_audio::LiveBuffer`, where symphonia's
//! ADTS reader decodes it.

const PACKET: usize = 188;
const SYNC: u8 = 0x47;
const PAT_PID: u16 = 0;
/// `stream_type` of AAC in ADTS.
const STREAM_AAC_ADTS: u8 = 0x0F;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    /// Neither MPEG-TS nor raw ADTS (fMP4, a web page, noise).
    #[error("unsupported segment format")]
    Unsupported,
    /// MPEG-TS, but no AAC stream in it.
    #[error("no AAC audio in the segment")]
    NoAudio,
}

/// The audio of one segment as whole ADTS frames; a trailing partial frame is dropped.
pub fn to_adts(segment: &[u8]) -> Result<Vec<u8>, FormatError> {
    if is_ts(segment) {
        let es = demux(segment)?;
        return Ok(frames(&es));
    }
    let body = skip_id3(segment);
    if is_adts_sync(body) {
        return Ok(frames(body));
    }
    Err(FormatError::Unsupported)
}

fn is_ts(b: &[u8]) -> bool {
    b.first() == Some(&SYNC) && (b.len() <= PACKET || b[PACKET] == SYNC)
}

fn is_adts_sync(b: &[u8]) -> bool {
    b.len() >= 2 && b[0] == 0xFF && b[1] & 0xF6 == 0xF0
}

/// Raw AAC segments (HLS "packed audio") start with an ID3 tag carrying a timestamp.
fn skip_id3(b: &[u8]) -> &[u8] {
    if b.len() >= 10 && &b[..3] == b"ID3" && b[6..10].iter().all(|x| x & 0x80 == 0) {
        let size = b[6..10].iter().fold(0usize, |a, x| (a << 7) | *x as usize);
        let footer = if b[5] & 0x10 != 0 { 10 } else { 0 };
        return b.get(10 + size + footer..).unwrap_or(&[]);
    }
    b
}

/// A section (PAT, PMT) being collected from packets.
#[derive(Default)]
struct Section {
    data: Vec<u8>,
    active: bool,
    done: bool,
}

impl Section {
    /// Adds a packet's payload; returns the section once complete.
    fn push(&mut self, pusi: bool, payload: &[u8]) -> Option<&[u8]> {
        if self.done {
            return None;
        }
        if pusi {
            let pointer = *payload.first()? as usize;
            self.data = payload.get(1 + pointer..)?.to_vec();
            self.active = true;
        } else if self.active {
            self.data.extend_from_slice(payload);
        } else {
            return None;
        }
        if self.data.len() < 3 {
            return None;
        }
        let total = 3 + ((usize::from(self.data[1] & 0x0F) << 8) | usize::from(self.data[2]));
        if self.data.len() >= total {
            self.done = true;
            return Some(&self.data[..total]);
        }
        None
    }
}

/// The payload of a TS packet and its flags, `None` for a damaged or payload-less packet.
struct Packet<'a> {
    pusi: bool,
    pid: u16,
    cc: u8,
    payload: &'a [u8],
}

fn packet(p: &[u8]) -> Option<Packet<'_>> {
    if p[0] != SYNC || p[1] & 0x80 != 0 {
        return None;
    }
    let afc = (p[3] >> 4) & 3;
    if afc & 1 == 0 {
        return None;
    }
    let mut at = 4;
    if afc & 2 != 0 {
        at += 1 + usize::from(p[4]);
    }
    Some(Packet {
        pusi: p[1] & 0x40 != 0,
        pid: (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]),
        cc: p[3] & 0x0F,
        payload: p.get(at..PACKET)?,
    })
}

/// The first program's PMT pid from a PAT section.
fn pat_pmt_pid(section: &[u8]) -> Option<u16> {
    if section.first() != Some(&0) {
        return None;
    }
    // After the 8 header bytes, up to the 4-byte CRC: (program, pid) pairs.
    let end = section.len().checked_sub(4)?;
    section
        .get(8..end)?
        .as_chunks::<4>()
        .0
        .iter()
        .find(|e| u16::from_be_bytes([e[0], e[1]]) != 0)
        .map(|e| (u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]))
}

/// The first AAC (ADTS) elementary stream's pid from a PMT section.
fn pmt_audio_pid(section: &[u8]) -> Option<u16> {
    if section.first() != Some(&2) {
        return None;
    }
    let end = section.len().checked_sub(4)?;
    let info = usize::from(section.get(10)? & 0x0F) << 8 | usize::from(*section.get(11)?);
    let mut at = 12 + info;
    while at + 5 <= end {
        let kind = section[at];
        let pid = (u16::from(section[at + 1] & 0x1F) << 8) | u16::from(section[at + 2]);
        let es_info = usize::from(section[at + 3] & 0x0F) << 8 | usize::from(section[at + 4]);
        if kind == STREAM_AAC_ADTS {
            return Some(pid);
        }
        at += 5 + es_info;
    }
    None
}

/// The elementary stream (ADTS bytes) of the first AAC track.
fn demux(segment: &[u8]) -> Result<Vec<u8>, FormatError> {
    let mut pat = Section::default();
    let mut pmt = Section::default();
    let mut pmt_pid = None;
    let mut audio_pid = None;
    let mut es = Vec::new();
    // The PES being collected: its payload so far (after the header).
    let mut pes: Option<Vec<u8>> = None;
    let mut last_cc: Option<u8> = None;

    let flush = |pes: &mut Option<Vec<u8>>, es: &mut Vec<u8>| {
        if let Some(p) = pes.take() {
            es.extend_from_slice(&p);
        }
    };

    for raw in segment.as_chunks::<PACKET>().0 {
        let Some(p) = packet(raw) else { continue };
        if p.pid == PAT_PID && pmt_pid.is_none() {
            if let Some(s) = pat.push(p.pusi, p.payload) {
                pmt_pid = pat_pmt_pid(s);
            }
        } else if Some(p.pid) == pmt_pid && audio_pid.is_none() {
            if let Some(s) = pmt.push(p.pusi, p.payload) {
                audio_pid = pmt_audio_pid(s);
            }
        } else if Some(p.pid) == audio_pid {
            // A repeated packet (allowed once) adds nothing; a skipped counter means lost
            // bytes: the PES in progress is cut short and the next frame start resyncs.
            match last_cc {
                Some(c) if c == p.cc => continue,
                Some(c) if (c + 1) & 0x0F != p.cc => {
                    tracing::debug!("continuity gap in the audio stream");
                    flush(&mut pes, &mut es);
                    es.push(0); // not a sync word: the frame parser resyncs here
                }
                _ => {}
            }
            last_cc = Some(p.cc);
            if p.pusi {
                flush(&mut pes, &mut es);
                pes = pes_payload(p.payload).map(<[u8]>::to_vec);
            } else if let Some(buf) = pes.as_mut() {
                buf.extend_from_slice(p.payload);
            }
        }
    }
    flush(&mut pes, &mut es);
    match audio_pid {
        Some(_) => Ok(es),
        None => Err(FormatError::NoAudio),
    }
}

/// The elementary bytes of a PES packet's first part (after its header).
fn pes_payload(b: &[u8]) -> Option<&[u8]> {
    if b.len() < 9 || b[..3] != [0, 0, 1] {
        return None;
    }
    b.get(9 + usize::from(b[8])..)
}

/// ADTS frame length of the header at `b[0..]`, if it is a plausible one.
fn frame_len(b: &[u8]) -> Option<usize> {
    if b.len() < 7 || !is_adts_sync(b) {
        return None;
    }
    // Sampling frequency index 13..15 is reserved.
    if (b[2] >> 2) & 0x0F >= 13 {
        return None;
    }
    let len = (usize::from(b[3] & 3) << 11) | (usize::from(b[4]) << 3) | usize::from(b[5] >> 5);
    let header = if b[1] & 1 == 0 { 9 } else { 7 };
    (len >= header).then_some(len)
}

/// The whole ADTS frames of `es`, skipping bytes that are no frame and dropping a partial one
/// at the end.
fn frames(es: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(es.len());
    let mut at = 0;
    let mut skipped = 0usize;
    while at < es.len() {
        match frame_len(&es[at..]) {
            Some(len) if at + len > es.len() => {
                tracing::debug!(bytes = es.len() - at, "dropping a partial trailing frame");
                break;
            }
            // A frame is believed when another one (or the end) follows it.
            Some(len)
                if at + len == es.len()
                    || frame_len(&es[at + len..]).is_some()
                    || es.len() - (at + len) < 7 =>
            {
                out.extend_from_slice(&es[at..at + len]);
                at += len;
            }
            _ => {
                at += 1;
                skipped += 1;
            }
        }
    }
    if skipped > 0 {
        tracing::debug!(skipped, "skipped bytes between ADTS frames");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake ADTS frame (header + `len - 7` bytes of `fill`), 44.1 kHz AAC-LC stereo.
    fn frame(len: usize, fill: u8) -> Vec<u8> {
        let mut f = vec![
            0xFF,
            0xF1,
            0x50,
            0x80 | ((len >> 11) & 3) as u8,
            (len >> 3) as u8,
            (((len & 7) << 5) | 0x1F) as u8,
            0xFC,
        ];
        f.resize(len, fill);
        f
    }

    fn packet_of(
        pid: u16,
        pusi: bool,
        cc: u8,
        adaptation: Option<usize>,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut p = vec![
            SYNC,
            ((pid >> 8) as u8 & 0x1F) | if pusi { 0x40 } else { 0 },
            pid as u8,
        ];
        let room = PACKET - 4;
        let af = match adaptation {
            // An adaptation field of `n` bytes after its length byte (flags + stuffing).
            Some(n) => 1 + n,
            // Stuffing to fill the packet when the payload is short.
            None if payload.len() < room => room - payload.len(),
            None => 0,
        };
        let afc = if af > 0 { 0x30 } else { 0x10 };
        p.push(afc | (cc & 0x0F));
        if af > 0 {
            p.push((af - 1) as u8);
            if af > 1 {
                p.push(0x10); // PCR flag set, content irrelevant here
                p.extend(std::iter::repeat_n(0xFF, af - 2));
            }
        }
        p.extend_from_slice(payload);
        assert_eq!(p.len(), PACKET, "payload {} af {af}", payload.len());
        p
    }

    fn section(table: u8, body: &[u8]) -> Vec<u8> {
        let len = body.len() + 4;
        let mut s = vec![table, 0xB0 | ((len >> 8) as u8 & 0x0F), len as u8];
        s.extend_from_slice(body);
        s.extend_from_slice(&[0, 0, 0, 0]); // CRC, not checked
        s
    }

    fn psi(pid: u16, cc: u8, sect: &[u8]) -> Vec<u8> {
        let mut payload = vec![0u8]; // pointer field
        payload.extend_from_slice(sect);
        packet_of(pid, true, cc, None, &payload)
    }

    fn pat(pmt: u16) -> Vec<u8> {
        let body = [0, 1, 0xC1, 0, 0, 0, 1, 0xE0 | (pmt >> 8) as u8, pmt as u8];
        psi(PAT_PID, 0, &section(0, &body))
    }

    fn pmt(pid: u16, streams: &[(u8, u16)]) -> Vec<u8> {
        let mut body = vec![0, 1, 0xC1, 0, 0, 0xE1, 0x00, 0xF0, 0x00];
        for &(kind, es) in streams {
            body.extend_from_slice(&[kind, 0xE0 | (es >> 8) as u8, es as u8, 0xF0, 0x00]);
        }
        psi(pid, 0, &section(2, &body))
    }

    /// A PES packet carrying `es`, as TS packets of `pid` with counters from `cc`.
    fn pes(pid: u16, cc: &mut u8, es: &[u8], first_adaptation: Option<usize>) -> Vec<u8> {
        let mut data = vec![0, 0, 1, 0xC0, 0, 0, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1];
        data.extend_from_slice(es);
        let mut out = Vec::new();
        let mut rest = &data[..];
        let mut first = true;
        while !rest.is_empty() {
            let adaptation = if first { first_adaptation } else { None };
            let room = PACKET - 4 - adaptation.map_or(0, |n| n + 1);
            let take = rest.len().min(room);
            out.extend(packet_of(pid, first, *cc, adaptation, &rest[..take]));
            *cc = (*cc + 1) & 0x0F;
            rest = &rest[take..];
            first = false;
        }
        out
    }

    fn video(pid: u16, cc: &mut u8, n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for i in 0..n {
            out.extend(packet_of(pid, i == 0, *cc, None, &[0x55; 184]));
            *cc = (*cc + 1) & 0x0F;
        }
        out
    }

    /// PAT + PMT (AAC on `audio`) + the PES packets of `groups` (one PES per group of frames).
    fn segment(audio: u16, groups: &[&[Vec<u8>]]) -> Vec<u8> {
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, audio)]));
        let mut cc = 0;
        for g in groups {
            seg.extend(pes(audio, &mut cc, &g.concat(), None));
        }
        seg
    }

    #[test]
    fn audio_only_segment_gives_every_frame() {
        let frames: Vec<_> = (0..12).map(|i| frame(300 + i * 40, i as u8)).collect();
        let seg = segment(0x101, &[&frames[..4], &frames[4..9], &frames[9..]]);
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
    }

    #[test]
    fn a_big_pes_splits_across_many_packets() {
        // 5 frames of ~700 bytes in one PES: 20 packets, the last one short.
        let frames: Vec<_> = (0..5).map(|i| frame(700 + i, 0x10 + i as u8)).collect();
        let seg = segment(0x101, &[&frames]);
        assert!(seg.len() / PACKET > 20);
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
    }

    #[test]
    fn a_frame_may_straddle_two_pes_packets() {
        let a = frame(900, 1);
        let b = frame(900, 2);
        let c = frame(400, 3);
        // The PES boundary falls in the middle of `b`.
        let stream = [a.clone(), b.clone(), c.clone()].concat();
        let (p1, p2) = stream.split_at(1300);
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, 0x101)]));
        let mut cc = 0;
        seg.extend(pes(0x101, &mut cc, p1, None));
        seg.extend(pes(0x101, &mut cc, p2, None));
        assert_eq!(to_adts(&seg).unwrap(), stream);
    }

    #[test]
    fn video_and_other_streams_are_dropped() {
        let frames: Vec<_> = (0..6).map(|i| frame(500, i)).collect();
        let mut seg = pat(0x1000);
        seg.extend(pmt(
            0x1000,
            &[
                (0x1B, 0x100),
                (0x03, 0x300),
                (STREAM_AAC_ADTS, 0x101),
                (0x15, 0x102),
            ],
        ));
        let (mut vcc, mut acc) = (0, 0);
        seg.extend(video(0x100, &mut vcc, 7));
        seg.extend(pes(0x101, &mut acc, &frames[..3].concat(), None));
        seg.extend(video(0x100, &mut vcc, 3));
        seg.extend(pes(0x101, &mut acc, &frames[3..].concat(), None));
        seg.extend(video(0x100, &mut vcc, 2));
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
    }

    #[test]
    fn adaptation_fields_are_skipped() {
        let frames: Vec<_> = (0..4).map(|i| frame(600, i)).collect();
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, 0x101)]));
        let mut cc = 0;
        // A PCR-style adaptation field (7 bytes) before the PES header, and a 1-byte one.
        seg.extend(pes(0x101, &mut cc, &frames[..2].concat(), Some(7)));
        seg.extend(pes(0x101, &mut cc, &frames[2..].concat(), Some(0)));
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
    }

    #[test]
    fn a_pid_change_in_a_later_segment_is_followed() {
        let frames: Vec<_> = (0..4).map(|i| frame(400, i)).collect();
        let first = segment(0x101, &[&frames[..2]]);
        let second = segment(0x1C0, &[&frames[2..]]);
        assert_eq!(to_adts(&first).unwrap(), frames[..2].concat());
        assert_eq!(to_adts(&second).unwrap(), frames[2..].concat());
    }

    #[test]
    fn the_first_aac_stream_wins() {
        let (a, b) = (frame(300, 1), frame(300, 2));
        let mut seg = pat(0x1000);
        seg.extend(pmt(
            0x1000,
            &[(STREAM_AAC_ADTS, 0x101), (STREAM_AAC_ADTS, 0x102)],
        ));
        let (mut c1, mut c2) = (0, 0);
        seg.extend(pes(0x102, &mut c2, &b, None));
        seg.extend(pes(0x101, &mut c1, &a, None));
        assert_eq!(to_adts(&seg).unwrap(), a);
    }

    #[test]
    fn a_trailing_partial_frame_is_dropped() {
        let frames: Vec<_> = (0..3).map(|i| frame(500, i)).collect();
        let mut es = frames.concat();
        es.extend_from_slice(&frame(500, 9)[..321]);
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, 0x101)]));
        let mut cc = 0;
        seg.extend(pes(0x101, &mut cc, &es, None));
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
        // Raw ADTS too, even cut in the middle of a header.
        let mut raw = frames.concat();
        raw.extend_from_slice(&frame(500, 9)[..3]);
        assert_eq!(to_adts(&raw).unwrap(), frames.concat());
    }

    #[test]
    fn raw_adts_passes_through_with_or_without_an_id3_tag() {
        let frames: Vec<_> = (0..5).map(|i| frame(350 + i, i as u8)).collect();
        let raw = frames.concat();
        assert_eq!(to_adts(&raw).unwrap(), raw);
        // ID3v2.4 tag of 20 bytes of content (synchsafe size), as packed-audio HLS segments have.
        let mut tagged = b"ID3\x04\x00\x00\x00\x00\x00\x14".to_vec();
        tagged.extend_from_slice(&[0x42; 20]);
        tagged.extend_from_slice(&raw);
        assert_eq!(to_adts(&tagged).unwrap(), raw);
        // The footer flag: ten more bytes after the content.
        let mut footed = b"ID3\x04\x00\x10\x00\x00\x00\x14".to_vec();
        footed.extend_from_slice(&[0x42; 20]);
        footed.extend_from_slice(b"3DI\x04\x00\x10\x00\x00\x00\x14");
        footed.extend_from_slice(&raw);
        assert_eq!(to_adts(&footed).unwrap(), raw);
    }

    #[test]
    fn junk_and_other_containers_are_unsupported() {
        assert_eq!(to_adts(b""), Err(FormatError::Unsupported));
        assert_eq!(to_adts(b"<html>403</html>"), Err(FormatError::Unsupported));
        // fragmented MP4: an ftyp or styp/moof box.
        let mut fmp4 = vec![0, 0, 0, 24];
        fmp4.extend_from_slice(b"ftypiso5\0\0\0\0iso5dash");
        assert_eq!(to_adts(&fmp4), Err(FormatError::Unsupported));
        assert_eq!(
            to_adts(&[0x47]),
            Err(FormatError::NoAudio),
            "sync byte alone is a TS"
        );
        assert_eq!(to_adts(&[0u8; 400]), Err(FormatError::Unsupported));
    }

    #[test]
    fn a_ts_without_aac_is_no_audio() {
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(0x1B, 0x100)]));
        let mut cc = 0;
        seg.extend(video(0x100, &mut cc, 4));
        assert_eq!(to_adts(&seg), Err(FormatError::NoAudio));
        // No PAT at all.
        let mut cc = 0;
        assert_eq!(
            to_adts(&video(0x100, &mut cc, 4)),
            Err(FormatError::NoAudio)
        );
    }

    #[test]
    fn a_lost_packet_costs_only_its_pes() {
        let frames: Vec<_> = (0..9).map(|i| frame(500, i)).collect();
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, 0x101)]));
        let mut cc = 0;
        let first = pes(0x101, &mut cc, &frames[..3].concat(), None);
        let mut second = pes(0x101, &mut cc, &frames[3..6].concat(), None);
        let third = pes(0x101, &mut cc, &frames[6..].concat(), None);
        // Drop the second packet of the middle PES.
        second.drain(PACKET..2 * PACKET);
        seg.extend(first);
        seg.extend(second);
        seg.extend(third);
        let got = to_adts(&seg).unwrap();
        // First and last groups survive whole; of the middle one only whole frames remain.
        assert!(got.starts_with(&frames[..3].concat()));
        assert!(got.ends_with(&frames[6..].concat()));
        assert!(got.len() < frames.concat().len());
        assert_eq!(frames_in(&got), got.len() / 500);
    }

    #[test]
    fn a_cut_frame_never_borrows_the_bytes_of_the_next_one() {
        // How many stream bytes the first packet of a PES carries.
        let whole = pes(0x101, &mut 0, &frame(900, 1), None);
        let kept = pes_payload(&whole[4..PACKET]).unwrap().len();
        // The cut frame's length ends exactly where the frame after the next one starts, so
        // glued together the two would look like one good frame.
        let next: Vec<_> = (0..3).map(|i| frame(500, i)).collect();
        let mut cc = 0;
        let mut cut = pes(0x101, &mut cc, &frame(kept + 500, 9), None);
        assert!(cut.len() > PACKET);
        cut.truncate(PACKET);
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, 0x101)]));
        seg.extend(cut);
        seg.extend(pes(0x101, &mut cc, &next.concat(), None));
        assert_eq!(to_adts(&seg).unwrap(), next.concat());
    }

    fn frames_in(b: &[u8]) -> usize {
        let (mut at, mut n) = (0, 0);
        while let Some(l) = frame_len(&b[at..]) {
            at += l;
            n += 1;
            if at >= b.len() {
                break;
            }
        }
        n
    }

    #[test]
    fn a_repeated_packet_is_ignored() {
        let frames: Vec<_> = (0..4).map(|i| frame(500, i)).collect();
        let mut seg = pat(0x1000);
        seg.extend(pmt(0x1000, &[(STREAM_AAC_ADTS, 0x101)]));
        let mut cc = 0;
        let mut p = pes(0x101, &mut cc, &frames.concat(), None);
        let dup = p[PACKET..2 * PACKET].to_vec();
        p.splice(PACKET..PACKET, dup);
        seg.extend(p);
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
    }

    #[test]
    fn damaged_packets_and_a_cut_last_packet_are_skipped() {
        let frames: Vec<_> = (0..4).map(|i| frame(500, i)).collect();
        let mut seg = segment(0x101, &[&frames]);
        // A 100-byte tail of a cut packet, and a packet flagged as erroneous.
        seg.extend_from_slice(&[0x47; 100]);
        let mut bad = packet_of(0x101, false, 15, None, &[0u8; 184]);
        bad[1] |= 0x80;
        let mut with_bad = segment(0x101, &[&frames[..2]]);
        with_bad.extend(bad);
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
        assert_eq!(to_adts(&with_bad).unwrap(), frames[..2].concat());
    }

    #[test]
    fn psi_sections_may_span_packets() {
        // A PMT section longer than one packet (many streams after the AAC one).
        let frames: Vec<_> = (0..2).map(|i| frame(500, i)).collect();
        let mut streams = vec![(0x03u8, 0x300u16)];
        streams.extend((0..40).map(|i| (0x06u8, 0x400 + i)));
        streams.push((STREAM_AAC_ADTS, 0x101));
        let mut body = vec![0, 1, 0xC1, 0, 0, 0xE1, 0x00, 0xF0, 0x00];
        for (kind, es) in &streams {
            body.extend_from_slice(&[*kind, 0xE0 | (es >> 8) as u8, *es as u8, 0xF0, 0x00]);
        }
        let sect = section(2, &body);
        assert!(sect.len() > PACKET);
        let mut first = vec![0u8];
        first.extend_from_slice(&sect[..183]);
        let mut seg = pat(0x1000);
        seg.extend(packet_of(0x1000, true, 0, None, &first));
        seg.extend(packet_of(0x1000, false, 1, None, &sect[183..]));
        let mut cc = 0;
        seg.extend(pes(0x101, &mut cc, &frames.concat(), None));
        assert_eq!(to_adts(&seg).unwrap(), frames.concat());
    }

    #[test]
    fn false_sync_words_before_the_frames_are_skipped() {
        let frames: Vec<_> = (0..3).map(|i| frame(400, i)).collect();
        // A sync word with a reserved sampling index, then one with a too-short length.
        let mut raw = vec![0xFF, 0xF1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        raw.extend([0xFF, 0xF1, 0x50, 0x00, 0x00, 0x20, 0xFC]);
        raw.extend(frames.concat());
        assert_eq!(to_adts(&raw).unwrap(), frames.concat());
        assert_eq!(frames_in(&frames.concat()), 3);
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn real_audio_segments_are_adts_behind_an_id3_tag() {
        // YouTube's audio-only rendition (itag 234): `seg.ts` in the URL, raw ADTS in the body.
        for (name, frames) in [("live_seg_234_0.aac", 215), ("live_seg_234_1.aac", 216)] {
            let seg = fixture(name);
            assert_eq!(&seg[..3], b"ID3");
            let out = to_adts(&seg).unwrap();
            // The 63-byte tag (+ 10 header bytes) is gone, every byte after it is a whole frame.
            assert_eq!(out, seg[73..], "{name}");
            assert_eq!(frames_in(&out), frames, "{name}");
        }
    }

    #[test]
    fn real_segments_join_into_one_clean_stream() {
        let a = to_adts(&fixture("live_seg_234_0.aac")).unwrap();
        let b = to_adts(&fixture("live_seg_234_1.aac")).unwrap();
        let joined = [a.clone(), b.clone()].concat();
        // Neither segment leaves an ID3 tag or a partial frame in the middle.
        assert_eq!(frames_in(&joined), frames_in(&a) + frames_in(&b));
        assert_eq!(frames(&joined), joined);
    }

    #[test]
    fn a_real_video_rendition_segment_has_no_audio() {
        // MPEG-TS from itag 229: PAT, PMT, video only.
        let seg = fixture("live_seg_229_video.ts");
        assert_eq!(seg[0], SYNC);
        assert_eq!(to_adts(&seg), Err(FormatError::NoAudio));
    }
}
