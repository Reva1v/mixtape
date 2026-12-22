//! Decoder tests of live broadcasts (a [`LiveBuffer`] fed with ADTS segments).

use super::tests::fixture;
use super::*;

/// The raw AAC packets of `sine_aac.m4a` wrapped in ADTS headers, as a broadcast's segments
/// carry them (the real segments are checked in by the `mixtape-sync` tests).
fn adts_frames() -> Vec<Vec<u8>> {
    let file = std::fs::File::open(fixture("sine_aac.m4a")).unwrap();
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("m4a");
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .unwrap();
    let track = format.default_track(TrackType::Audio).unwrap();
    let asc = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .and_then(|p| p.extra_data.clone())
        .unwrap();
    // AudioSpecificConfig: 5 bits object type, 4 bits rate index, 4 bits channel config.
    let bits = u16::from_be_bytes([asc[0], asc[1]]);
    let (aot, rate, chan) = (bits >> 11, (bits >> 7) & 0xF, (bits >> 3) & 0xF);
    let mut frames = Vec::new();
    while let Some(p) = format.next_packet().unwrap() {
        let len = (p.data.len() + 7) as u16;
        let mut f = vec![
            0xFF,
            0xF1,
            (((aot - 1) << 6) | (rate << 2) | (chan >> 2)) as u8,
            (((chan & 3) << 6) | (len >> 11)) as u8,
            (len >> 3) as u8,
            (((len & 7) << 5) | 0x1F) as u8,
            0xFC,
        ];
        f.extend_from_slice(&p.data);
        frames.push(f);
    }
    frames
}

/// `frames` cut into segments of `per` frames.
fn segments(frames: &[Vec<u8>], per: usize) -> Vec<Vec<u8>> {
    frames.chunks(per).map(|c| c.concat()).collect()
}

fn live_decoder(buffer: &Arc<LiveBuffer>) -> Decoder {
    Decoder::open(SourceOpener::Live(buffer.clone()), Some("aac")).unwrap()
}

fn drain(dec: &mut Decoder) -> Vec<f32> {
    let mut out = Vec::new();
    loop {
        match dec.next_chunk(&mut out) {
            Ok(true) => {}
            Ok(false) => return out,
            Err(e) => panic!("{e}"),
        }
    }
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

#[test]
fn buffer_decodes_every_frame_without_a_duration() {
    let frames = adts_frames();
    let segs = segments(&frames, 20);
    assert!(segs.len() >= 4, "{} segments", segs.len());
    let buffer = LiveBuffer::new();
    // Nothing to open yet: the engine waits for `can_open`.
    assert!(!SourceOpener::Live(buffer.clone()).ready());
    for s in &segs[..3] {
        buffer.push_segment(s);
    }
    assert!(SourceOpener::Live(buffer.clone()).ready());
    let mut dec = live_decoder(&buffer);
    assert_eq!(dec.duration_frames(), None);
    assert_eq!((dec.rate(), dec.codec), (44_100, Codec::Aac));
    for s in &segs[3..] {
        buffer.push_segment(s);
    }
    buffer.finish();
    let pcm = drain(&mut dec);
    assert_eq!(pcm.len() / 2, frames.len() * 1024, "exact frame count");
    assert_eq!(dec.duration_frames(), None);
    assert!(rms(&pcm) > 0.05, "silent: {}", rms(&pcm));
    assert_eq!(dec.position(), (frames.len() * 1024) as u64);
}

#[test]
fn waits_while_short_of_the_read_ahead_and_goes_on_when_a_segment_arrives() {
    let frames = adts_frames();
    let segs = segments(&frames, 20);
    let buffer = LiveBuffer::new();
    for s in &segs[..3] {
        buffer.push_segment(s);
    }
    let mut dec = live_decoder(&buffer);
    let mut out = Vec::new();
    let mut steps = 0;
    // Decodes until the unread bytes fall below the read-ahead: Buffering, not an error.
    let stalled = loop {
        match dec.next_chunk(&mut out) {
            Ok(true) => steps += 1,
            Ok(false) => panic!("an open broadcast does not end"),
            Err(e) => break e,
        }
        assert!(steps < frames.len(), "never stalled");
    };
    assert!(matches!(stalled, Error::Buffering), "{stalled:?}");
    assert!(steps > 0, "{steps} steps");
    let before = out.len();
    // Still waiting: asking again consumes nothing.
    assert!(matches!(dec.next_chunk(&mut out), Err(Error::Buffering)));
    assert_eq!(out.len(), before);
    buffer.push_segment(&segs[3]);
    buffer.push_segment(&segs[4]);
    assert!(dec.next_chunk(&mut out).unwrap());
    assert!(out.len() > before, "continues after a segment arrived");
}

#[test]
fn ended_is_the_end_after_the_data_is_drained() {
    let frames = adts_frames();
    let buffer = LiveBuffer::new();
    for s in segments(&frames[..60], 20) {
        buffer.push_segment(&s);
    }
    let mut dec = live_decoder(&buffer);
    buffer.finish();
    let mut out = Vec::new();
    let mut chunks = 0;
    while dec.next_chunk(&mut out).unwrap() {
        chunks += 1;
    }
    assert_eq!(
        (chunks, out.len() / 2),
        (60, 60 * 1024),
        "data first, then the end"
    );
    assert!(!dec.next_chunk(&mut out).unwrap(), "the end stays");
}

#[test]
fn failed_reports_the_reason_not_a_decode_error() {
    let frames = adts_frames();
    let segs = segments(&frames, 20);
    let buffer = LiveBuffer::new();
    for s in &segs[..3] {
        buffer.push_segment(s);
    }
    let mut dec = live_decoder(&buffer);
    let mut out = Vec::new();
    assert!(dec.next_chunk(&mut out).unwrap());
    buffer.fail("The broadcast is unreachable");
    // What symphonia already holds is still decoded; then the reason comes out.
    let err = loop {
        match dec.next_chunk(&mut out) {
            Ok(true) => assert!(out.len() < 2 * 1024 * frames.len(), "never failed"),
            other => break other,
        }
    };
    match err {
        Err(Error::Live(reason)) => assert_eq!(reason, "The broadcast is unreachable"),
        other => panic!("{other:?}"),
    }
    // The message is the reason alone.
    assert_eq!(
        Error::Live("The broadcast is unreachable".into()).to_string(),
        "The broadcast is unreachable"
    );
    // Opening a failed broadcast fails the same way, instead of waiting for ever.
    let opener = SourceOpener::Live(buffer.clone());
    assert!(opener.ready());
    assert!(matches!(
        Decoder::open(opener, Some("aac")),
        Err(Error::Live(r)) if r == "The broadcast is unreachable"
    ));
}

#[test]
fn ended_before_the_first_byte_is_an_error_not_a_hang() {
    let buffer = LiveBuffer::new();
    buffer.finish();
    let opener = SourceOpener::Live(buffer);
    assert!(opener.ready());
    assert!(Decoder::open(opener, Some("aac")).is_err());
}

#[test]
fn seek_is_a_no_op() {
    let frames = adts_frames();
    let segs = segments(&frames, 20);
    let buffer = LiveBuffer::new();
    for s in &segs[..3] {
        buffer.push_segment(s);
    }
    let mut dec = live_decoder(&buffer);
    for s in &segs[3..] {
        buffer.push_segment(s);
    }
    buffer.finish();
    let mut out = Vec::new();
    for _ in 0..5 {
        assert!(dec.next_chunk(&mut out).unwrap());
    }
    let pos = dec.position();
    dec.seek(60_000).unwrap();
    dec.seek(0).unwrap();
    assert_eq!(dec.position(), pos, "a seek moves nothing");
    let n = out.len();
    assert!(dec.next_chunk(&mut out).unwrap());
    assert_eq!(out.len() - n, 2048, "the next frame follows");
    // Everything is still there, in order.
    drain(&mut dec);
    assert_eq!(dec.position(), (frames.len() * 1024) as u64);
}

#[test]
fn dry_reader_rejoins_at_the_newest_segment() {
    let frames = adts_frames();
    let buffer = LiveBuffer::new();
    for s in segments(&frames[..36], 12) {
        buffer.push_segment(&s);
    }
    let mut dec = live_decoder(&buffer);
    let mut out = Vec::new();
    for _ in 0..3 {
        assert!(dec.next_chunk(&mut out).unwrap());
    }
    let pos = dec.position();
    // A read that ran dry mid-packet leaves the reader undefined: simulate it.
    dec.dry = true;
    // The newest segment is a short one, not worth joining yet.
    buffer.push_segment(&frames[36..38].concat());
    assert!(!dec.ready());
    assert!(matches!(dec.next_chunk(&mut out), Err(Error::Buffering)));
    assert!(dec.dry);
    buffer.push_segment(&frames[38..50].concat());
    buffer.finish();
    assert!(dec.next_chunk(&mut out).unwrap());
    assert!(!dec.dry);
    assert_eq!(dec.position(), pos + 1024, "the listened time goes on");
    // What follows is the rest of the newest segment (11 more frames), not what was skipped.
    let rest = drain(&mut dec);
    assert_eq!(rest.len() / 2, 11 * 1024);
    assert_eq!(dec.position(), pos + 12 * 1024);
}

#[test]
fn dropping_the_decoder_releases_its_reader() {
    let frames = adts_frames();
    let buffer = LiveBuffer::new();
    for s in segments(&frames, 20) {
        buffer.push_segment(&s);
    }
    let dec = live_decoder(&buffer);
    assert_eq!(buffer.readers(), 1);
    drop(dec);
    assert_eq!(buffer.readers(), 0);
    assert!(buffer.idle_for().is_some());
}

#[test]
fn source_is_never_crossfaded() {
    let src = crate::Source::live("radio", LiveBuffer::new(), -2.0);
    assert!(src.is_live());
    assert!(!src.crossfade);
    assert_eq!(
        (src.hint_ext.as_deref(), src.gain_db, src.id.as_str()),
        (Some("aac"), -2.0, "radio")
    );
    assert!(!src.open.ready(), "waits for its segments");
    assert!(format!("{src:?}").contains("Live"));
    assert!(!crate::Source::file("a", "a.mp3", 0.0).is_live());
}

/// `tests/fixtures/live_sine.aac` is `sine_aac.m4a` as raw ADTS: the `mixtape-sync` tests cut it
/// into segments (they cannot read the m4a). `UPDATE_FIXTURES=1` rewrites it.
#[test]
fn live_sine_fixture_matches_the_m4a() {
    let want = adts_frames().concat();
    let path = fixture("live_sine.aac");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, &want).unwrap();
    }
    assert_eq!(std::fs::read(&path).unwrap(), want);
}
