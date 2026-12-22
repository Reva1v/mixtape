//! HLS playlists, just enough for live audio: the master playlist (which rendition to play),
//! the media playlist (which segments exist) and the rules for what to fetch after a reload.
//! Pure text and numbers, no network; [`crate::live`] drives them.

use std::time::Duration;

use mixtape_audio::LIVE_START_SEGMENTS;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HlsError {
    #[error("not an HLS playlist")]
    NotPlaylist,
    #[error("malformed playlist: {0}")]
    Malformed(String),
}

/// One rendition a master playlist offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// Absolute URL of its media playlist.
    pub url: String,
    pub bandwidth: u64,
    /// YouTube's format id, from `/itag/<n>/` in the URL.
    pub itag: Option<u32>,
    /// No video: an `EXT-X-MEDIA` audio rendition, or a stream whose codecs are audio only.
    pub audio_only: bool,
    /// HE-AAC (`mp4a.40.5`, `.29`): our decoder plays only its lower half of the frequencies.
    pub he_aac: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Media sequence number: the playlist's first segment's number plus its index.
    pub seq: u64,
    pub dur_ms: u64,
    /// Absolute URL.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPlaylist {
    pub target_ms: u64,
    pub media_seq: u64,
    pub segments: Vec<Segment>,
    /// `#EXT-X-ENDLIST`: the broadcast is over.
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Playlist {
    Master(Vec<Variant>),
    Media(MediaPlaylist),
}

/// What to fetch after a playlist reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// The segments after the last fetched one (or the newest few on a first join), in order.
    Segments(Vec<Segment>),
    /// The playlist moved on without us (the next segment left the window, or the sequence
    /// restarted): the newest few, and playback continues from there.
    Behind(Vec<Segment>),
    Nothing,
}

/// Parses a master or media playlist; relative URIs are resolved against `base`.
pub fn parse_playlist(text: &str, base: &Url) -> Result<Playlist, HlsError> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("#EXTM3U") {
        return Err(HlsError::NotPlaylist);
    }
    let lines: Vec<&str> = lines.collect();
    let is_master = lines.iter().any(|l| {
        l.starts_with("#EXT-X-STREAM-INF:")
            || (l.starts_with("#EXT-X-MEDIA:")
                && attr(&l["#EXT-X-MEDIA:".len()..], "TYPE").as_deref() == Some("AUDIO"))
    });
    if is_master {
        parse_master(&lines, base).map(Playlist::Master)
    } else {
        parse_media(&lines, base).map(Playlist::Media)
    }
}

fn parse_master(lines: &[&str], base: &Url) -> Result<Vec<Variant>, HlsError> {
    let mut out = Vec::new();
    let mut pending: Option<&str> = None;
    for line in lines {
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
            if attr(rest, "TYPE").as_deref() == Some("AUDIO")
                && let Some(uri) = attr(rest, "URI")
            {
                out.push(variant(&uri, base, 0, true, false)?);
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(rest);
        } else if !line.starts_with('#')
            && let Some(attrs) = pending.take()
        {
            let bandwidth = attr(attrs, "BANDWIDTH")
                .or_else(|| attr(attrs, "AVERAGE-BANDWIDTH"))
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
            let audio_only = attr(attrs, "CODECS").is_some_and(|c| audio_codecs_only(&c))
                && attr(attrs, "RESOLUTION").is_none();
            let he_aac = attr(attrs, "CODECS").is_some_and(|c| has_he_aac(&c));
            out.push(variant(line, base, bandwidth, audio_only, he_aac)?);
        }
    }
    if out.is_empty() {
        return Err(HlsError::Malformed(
            "the master playlist has no streams".into(),
        ));
    }
    Ok(out)
}

fn variant(
    uri: &str,
    base: &Url,
    bandwidth: u64,
    audio_only: bool,
    he_aac: bool,
) -> Result<Variant, HlsError> {
    let url = resolve(base, uri)?;
    Ok(Variant {
        itag: itag_of(&url),
        url,
        bandwidth,
        audio_only,
        he_aac,
    })
}

fn has_he_aac(codecs: &str) -> bool {
    codecs.split(',').map(str::trim).any(|c| matches!(c, "mp4a.40.5" | "mp4a.40.29"))
}

fn parse_media(lines: &[&str], base: &Url) -> Result<MediaPlaylist, HlsError> {
    let mut target_ms = None;
    let mut media_seq = 0u64;
    let mut ended = false;
    let mut segments: Vec<Segment> = Vec::new();
    let mut dur: Option<u64> = None;
    let mut seen_tag = false;
    for line in lines {
        if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            let secs: f64 = v.trim().parse().map_err(|_| bad("TARGETDURATION", v))?;
            target_ms = Some(secs_to_ms(secs).ok_or_else(|| bad("TARGETDURATION", v))?);
            seen_tag = true;
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media_seq = v.trim().parse().map_err(|_| bad("MEDIA-SEQUENCE", v))?;
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let secs = v.split(',').next().unwrap_or("").trim();
            let secs: f64 = secs.parse().map_err(|_| bad("EXTINF", v))?;
            dur = Some(secs_to_ms(secs).ok_or_else(|| bad("EXTINF", v))?);
            seen_tag = true;
        } else if line.starts_with("#EXT-X-ENDLIST") {
            ended = true;
        } else if line.starts_with('#') {
            // Unknown or irrelevant tags (and comments).
        } else if let Some(dur_ms) = dur.take() {
            let seq = media_seq + segments.len() as u64;
            segments.push(Segment {
                seq,
                dur_ms,
                url: resolve(base, line)?,
            });
        } else {
            return Err(HlsError::Malformed(format!(
                "a segment without EXTINF: {line}"
            )));
        }
    }
    if dur.is_some() {
        return Err(HlsError::Malformed("EXTINF without a segment".into()));
    }
    if !seen_tag && !ended {
        return Err(HlsError::Malformed(
            "neither a master nor a media playlist".into(),
        ));
    }
    let target_ms = target_ms
        .or_else(|| segments.iter().map(|s| s.dur_ms).max())
        .filter(|t| *t > 0)
        .unwrap_or(5000);
    Ok(MediaPlaylist {
        target_ms,
        media_seq,
        segments,
        ended,
    })
}

fn bad(tag: &str, v: &str) -> HlsError {
    HlsError::Malformed(format!("{tag}: {v}"))
}

fn secs_to_ms(secs: f64) -> Option<u64> {
    (secs.is_finite() && secs >= 0.0).then(|| (secs * 1000.0).round() as u64)
}

fn resolve(base: &Url, uri: &str) -> Result<String, HlsError> {
    base.join(uri)
        .map(String::from)
        .map_err(|e| HlsError::Malformed(format!("bad URI {uri}: {e}")))
}

/// The value of attribute `name` in an `A=1,B="x,y"` list.
fn attr(list: &str, name: &str) -> Option<String> {
    let mut rest = list;
    loop {
        rest = rest.trim_start_matches([',', ' ']);
        let (key, after) = rest.split_once('=')?;
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => {
                let end = quoted.find('"')?;
                (&quoted[..end], &quoted[end + 1..])
            }
            None => match after.find(',') {
                Some(i) => (&after[..i], &after[i..]),
                None => (after, ""),
            },
        };
        if key.trim() == name {
            return Some(value.to_string());
        }
        rest = next;
        if rest.is_empty() {
            return None;
        }
    }
}

/// Whether a `CODECS` list names no video codec.
fn audio_codecs_only(codecs: &str) -> bool {
    let mut any = false;
    for c in codecs.split(',').map(str::trim).filter(|c| !c.is_empty()) {
        if !(c.starts_with("mp4a")
            || c.starts_with("ac-3")
            || c.starts_with("ec-3")
            || c.starts_with("opus"))
        {
            return false;
        }
        any = true;
    }
    any
}

/// The `n` of `/itag/<n>/` in a YouTube media URL.
fn itag_of(url: &str) -> Option<u32> {
    let rest = url.split("/itag/").nth(1)?;
    rest.split(['/', '?']).next()?.parse().ok()
}

/// The rendition to play: the audio-only one (itag 234, then 233, then the biggest of the
/// rest), else the lowest bandwidth (a muxed stream whose video is dropped).
pub fn pick_variant(variants: &[Variant]) -> Option<&Variant> {
    let rank = |v: &Variant| match v.itag {
        Some(234) => 2,
        Some(233) => 1,
        _ => 0,
    };
    variants
        .iter()
        .filter(|v| v.audio_only)
        .max_by_key(|v| (rank(v), v.bandwidth))
        .or_else(|| variants.iter().min_by_key(|v| (v.he_aac, v.bandwidth)))
}

/// What to fetch of `playlist` when `last` is the sequence number of the last segment already
/// taken (`None` on the first join).
pub fn plan_fetch(last: Option<u64>, playlist: &MediaPlaylist) -> Fetch {
    let segs = &playlist.segments;
    let (Some(first), Some(newest)) = (segs.first(), segs.last()) else {
        return Fetch::Nothing;
    };
    let tail = || segs[segs.len().saturating_sub(LIVE_START_SEGMENTS)..].to_vec();
    match last {
        None => Fetch::Segments(tail()),
        Some(l) if l == newest.seq => Fetch::Nothing,
        // The sequence restarted (a different playlist, a restarted encoder).
        Some(l) if l > newest.seq => Fetch::Behind(tail()),
        // The segment after the last one taken is already gone from the window.
        Some(l) if l + 1 < first.seq => Fetch::Behind(tail()),
        Some(l) => Fetch::Segments(segs.iter().filter(|s| s.seq > l).cloned().collect()),
    }
}

/// How long to wait before the next playlist reload: one target duration, half of it after a
/// reload that brought nothing new, never under a second.
pub fn reload_delay(target_ms: u64, got_new: bool) -> Duration {
    let ms = if got_new { target_ms } else { target_ms / 2 };
    Duration::from_millis(ms.max(1000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://manifest.example/api/manifest/hls_variant/id/abc/master.m3u8").unwrap()
    }

    const MASTER_AUDIO: &str = "#EXTM3U
#EXT-X-INDEPENDENT-SEGMENTS
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Default\",URI=\"https://cdn.example/api/manifest/hls_playlist/itag/233/index.m3u8\"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"High\",URI=\"https://cdn.example/api/manifest/hls_playlist/itag/234/index.m3u8\"
#EXT-X-STREAM-INF:BANDWIDTH=300000,CODECS=\"avc1.4d400c,mp4a.40.2\",RESOLUTION=256x144,AUDIO=\"a\"
https://cdn.example/api/manifest/hls_playlist/itag/91/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1200000,CODECS=\"avc1.4d401f,mp4a.40.2\",RESOLUTION=1280x720
https://cdn.example/api/manifest/hls_playlist/itag/95/index.m3u8
";

    const MASTER_MUXED: &str = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1200000,CODECS=\"avc1.4d401f,mp4a.40.2\",RESOLUTION=1280x720
rel/itag/95/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=300000,CODECS=\"avc1.4d400c,mp4a.40.2\",RESOLUTION=256x144
rel/itag/91/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=600000,CODECS=\"avc1.4d4015,mp4a.40.2\",RESOLUTION=426x240
rel/itag/92/index.m3u8
";

    const MEDIA: &str = "#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:5
#EXT-X-MEDIA-SEQUENCE:1000
#EXT-X-PROGRAM-DATE-TIME:2026-12-10T10:00:00.000Z
#EXTINF:5.000,
seg/1000.ts
#EXTINF:4.992,
seg/1001.ts
#YT-EXT-CUSTOM:whatever
#EXTINF:5.008,
https://other.example/seg/1002.ts?sig=a,b
";

    fn media(text: &str) -> MediaPlaylist {
        match parse_playlist(text, &base()).unwrap() {
            Playlist::Media(m) => m,
            other => panic!("{other:?}"),
        }
    }

    fn master(text: &str) -> Vec<Variant> {
        match parse_playlist(text, &base()).unwrap() {
            Playlist::Master(v) => v,
            other => panic!("{other:?}"),
        }
    }

    /// A media playlist of `seqs` with 5 s segments.
    fn window(seqs: std::ops::RangeInclusive<u64>) -> MediaPlaylist {
        MediaPlaylist {
            target_ms: 5000,
            media_seq: *seqs.start(),
            segments: seqs
                .map(|seq| Segment {
                    seq,
                    dur_ms: 5000,
                    url: format!("https://x/{seq}.ts"),
                })
                .collect(),
            ended: false,
        }
    }

    fn seqs(f: &Fetch) -> Vec<u64> {
        match f {
            Fetch::Segments(s) | Fetch::Behind(s) => s.iter().map(|s| s.seq).collect(),
            Fetch::Nothing => vec![],
        }
    }

    #[test]
    fn master_with_audio_renditions_picks_itag_234() {
        let v = master(MASTER_AUDIO);
        assert_eq!(v.len(), 4);
        let audio: Vec<_> = v.iter().filter(|v| v.audio_only).map(|v| v.itag).collect();
        assert_eq!(audio, [Some(233), Some(234)]);
        let best = pick_variant(&v).unwrap();
        assert_eq!(best.itag, Some(234));
        assert_eq!(
            best.url,
            "https://cdn.example/api/manifest/hls_playlist/itag/234/index.m3u8"
        );
    }

    #[test]
    fn master_prefers_233_over_unknown_audio_and_the_biggest_unknown() {
        let v = vec![
            variant_with(None, 128, true),
            variant_with(Some(233), 48, true),
            variant_with(None, 256, true),
        ];
        assert_eq!(pick_variant(&v).unwrap().itag, Some(233));
        let v = vec![variant_with(None, 128, true), variant_with(None, 256, true)];
        assert_eq!(
            pick_variant(&v).unwrap().bandwidth,
            256,
            "no known itag: the best audio"
        );
    }

    fn variant_with(itag: Option<u32>, bandwidth: u64, audio_only: bool) -> Variant {
        Variant {
            url: format!("https://x/{bandwidth}"),
            bandwidth,
            itag,
            audio_only,
            he_aac: false,
        }
    }

    #[test]
    fn muxed_he_aac_gives_way_to_the_lightest_full_band_stream() {
        // What Android Reel answered on 2026-12-22: no audio renditions, HE-AAC in the lightest.
        let text = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=269034,CODECS=\"mp4a.40.5,avc1.42C00B\",RESOLUTION=256x144
rel/itag/91/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=507418,CODECS=\"mp4a.40.5,avc1.4D4015\",RESOLUTION=426x240
rel/itag/92/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1282517,CODECS=\"mp4a.40.2,avc1.4D401F\",RESOLUTION=854x480
rel/itag/94/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=962461,CODECS=\"mp4a.40.2,avc1.4D401E\",RESOLUTION=640x360
rel/itag/93/index.m3u8
";
        assert_eq!(pick_variant(&master(text)).unwrap().itag, Some(93));
        // Nothing but HE-AAC: still better than silence, the lightest one.
        let only_he: String = text.lines().take(5).map(|l| format!("{l}\n")).collect();
        assert_eq!(pick_variant(&master(&only_he)).unwrap().itag, Some(91));
    }

    #[test]
    fn master_without_audio_takes_the_lowest_bandwidth() {
        let v = master(MASTER_MUXED);
        assert!(v.iter().all(|v| !v.audio_only));
        let best = pick_variant(&v).unwrap();
        assert_eq!(best.bandwidth, 300_000);
        assert_eq!(best.itag, Some(91));
        assert_eq!(
            best.url,
            "https://manifest.example/api/manifest/hls_variant/id/abc/rel/itag/91/index.m3u8",
            "relative URIs resolve against the playlist"
        );
    }

    #[test]
    fn an_audio_only_stream_inf_counts_as_audio() {
        let v = master(
            "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=130000,CODECS=\"mp4a.40.2\"
https://cdn.example/itag/234/a.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=50000,CODECS=\"avc1.4d400c,mp4a.40.2\",RESOLUTION=256x144
https://cdn.example/itag/91/a.m3u8
",
        );
        assert!(v[0].audio_only && !v[1].audio_only);
        assert_eq!(pick_variant(&v).unwrap().itag, Some(234));
    }

    #[test]
    fn media_playlist_parses_sequence_durations_and_urls() {
        let m = media(MEDIA);
        assert_eq!((m.target_ms, m.media_seq, m.ended), (5000, 1000, false));
        let got: Vec<_> = m
            .segments
            .iter()
            .map(|s| (s.seq, s.dur_ms, s.url.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    1000,
                    5000,
                    "https://manifest.example/api/manifest/hls_variant/id/abc/seg/1000.ts"
                ),
                (
                    1001,
                    4992,
                    "https://manifest.example/api/manifest/hls_variant/id/abc/seg/1001.ts"
                ),
                (1002, 5008, "https://other.example/seg/1002.ts?sig=a,b"),
            ]
        );
    }

    #[test]
    fn endlist_unknown_tags_and_crlf() {
        let m = media(
            "\u{feff}#EXTM3U\r\n#EXT-X-TARGETDURATION:6\r\n#EXT-X-MEDIA-SEQUENCE:7\r\n#EXTINF:5.5,title\r\na.ts\r\n#EXT-X-DISCONTINUITY\r\n#EXT-X-ENDLIST\r\n",
        );
        assert!(m.ended);
        assert_eq!((m.target_ms, m.media_seq, m.segments.len()), (6000, 7, 1));
        assert_eq!(m.segments[0].dur_ms, 5500);
    }

    #[test]
    fn missing_sequence_starts_at_zero_and_missing_target_comes_from_segments() {
        let m = media("#EXTM3U\n#EXTINF:3,\na.ts\n#EXTINF:7,\nb.ts\n");
        assert_eq!((m.media_seq, m.target_ms), (0, 7000));
        assert_eq!(m.segments[1].seq, 1);
    }

    #[test]
    fn an_empty_live_window_is_a_playlist_with_no_segments() {
        let m = media("#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:50\n");
        assert!(m.segments.is_empty() && !m.ended);
        assert_eq!(plan_fetch(Some(49), &m), Fetch::Nothing);
    }

    #[test]
    fn malformed_playlists_are_errors() {
        let b = base();
        let err = |t: &str| parse_playlist(t, &b).unwrap_err();
        assert_eq!(err("<html>forbidden</html>"), HlsError::NotPlaylist);
        assert_eq!(err(""), HlsError::NotPlaylist);
        for text in [
            "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:abc,\na.ts\n",
            "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5,\n",
            "#EXTM3U\n#EXT-X-TARGETDURATION:5\na.ts\n",
            "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:x\n",
            "#EXTM3U\n#EXT-X-TARGETDURATION:-5\n",
            "#EXTM3U\n#EXTINF:-1,\na.ts\n",
            "#EXTM3U\n",
            "#EXTM3U\n#EXT-X-VERSION:3\n",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n",
        ] {
            assert!(
                matches!(err(text), HlsError::Malformed(_)),
                "{text:?} -> {:?}",
                err(text)
            );
        }
    }

    #[test]
    fn attributes_with_quoted_commas() {
        let l = "BANDWIDTH=1,CODECS=\"mp4a.40.2,avc1.4d\",URI=\"a,b\",LAST=x";
        assert_eq!(attr(l, "BANDWIDTH").as_deref(), Some("1"));
        assert_eq!(attr(l, "CODECS").as_deref(), Some("mp4a.40.2,avc1.4d"));
        assert_eq!(attr(l, "URI").as_deref(), Some("a,b"));
        assert_eq!(attr(l, "LAST").as_deref(), Some("x"));
        assert_eq!(attr(l, "MISSING"), None);
        assert_eq!(attr("", "X"), None);
    }

    #[test]
    fn itag_comes_from_the_path() {
        assert_eq!(itag_of("https://c/api/itag/234/index.m3u8"), Some(234));
        assert_eq!(itag_of("https://c/itag/91?x=1"), Some(91));
        assert_eq!(itag_of("https://c/seg.ts"), None);
        assert_eq!(itag_of("https://c/itag/abc/x"), None);
    }

    #[test]
    fn first_join_takes_the_newest_three() {
        assert_eq!(seqs(&plan_fetch(None, &window(10..=17))), [15, 16, 17]);
        assert!(matches!(
            plan_fetch(None, &window(10..=17)),
            Fetch::Segments(_)
        ));
        assert_eq!(
            seqs(&plan_fetch(None, &window(10..=11))),
            [10, 11],
            "fewer than three"
        );
    }

    #[test]
    fn continuation_takes_only_newer_segments() {
        let f = plan_fetch(Some(14), &window(10..=17));
        assert!(matches!(f, Fetch::Segments(_)));
        assert_eq!(seqs(&f), [15, 16, 17]);
        // The next one is the window's first: still a continuation.
        let f = plan_fetch(Some(9), &window(10..=17));
        assert!(matches!(f, Fetch::Segments(_)));
        assert_eq!(seqs(&f), (10..=17).collect::<Vec<_>>());
        assert_eq!(seqs(&plan_fetch(Some(16), &window(10..=17))), [17]);
    }

    #[test]
    fn a_reload_without_news_is_nothing() {
        assert_eq!(plan_fetch(Some(17), &window(10..=17)), Fetch::Nothing);
        let mut empty = window(1..=1);
        empty.segments.clear();
        assert_eq!(plan_fetch(None, &empty), Fetch::Nothing);
    }

    #[test]
    fn falling_behind_the_window_rejoins_at_the_newest_three() {
        let f = plan_fetch(Some(5), &window(10..=17));
        assert!(matches!(f, Fetch::Behind(_)));
        assert_eq!(seqs(&f), [15, 16, 17]);
        // One segment missing is already too many.
        assert!(matches!(
            plan_fetch(Some(8), &window(10..=17)),
            Fetch::Behind(_)
        ));
    }

    #[test]
    fn a_sequence_reset_rejoins_at_the_newest_three() {
        let f = plan_fetch(Some(5000), &window(3..=9));
        assert!(matches!(f, Fetch::Behind(_)));
        assert_eq!(seqs(&f), [7, 8, 9]);
    }

    #[test]
    fn reload_delay_follows_the_target() {
        let s = Duration::from_secs;
        assert_eq!(reload_delay(5000, true), s(5));
        assert_eq!(reload_delay(5000, false), Duration::from_millis(2500));
        assert_eq!(reload_delay(1200, false), s(1), "never under a second");
        assert_eq!(reload_delay(0, true), s(1));
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn the_real_master_offers_audio_renditions_and_picks_itag_234() {
        let v = master(&fixture("live_master.m3u8"));
        let audio: Vec<_> = v.iter().filter(|v| v.audio_only).map(|v| v.itag).collect();
        assert_eq!(audio, [Some(233), Some(234)]);
        // Every video stream carries audio too, so none of them counts as audio only.
        assert!(v.iter().filter(|v| !v.audio_only).all(|v| v.itag.is_some_and(|i| i >= 229)));
        let best = pick_variant(&v).unwrap();
        assert_eq!(best.itag, Some(234));
        assert!(best.url.starts_with("https://manifest.googlevideo.com/"));
        assert!(best.url.ends_with("/playlist/index.m3u8"));
    }

    #[test]
    fn the_real_media_playlist_parses() {
        let m = media(&fixture("live_media_234.m3u8"));
        assert_eq!((m.target_ms, m.media_seq, m.ended), (5000, 1_961_982, false));
        assert_eq!(m.segments.len(), 8);
        assert!(m.segments.iter().all(|s| s.dur_ms == 5000 && s.url.contains("/itag/234/")));
        assert_eq!(m.segments[7].seq, 1_961_989);
        // A reload showing the same window has nothing new; one further on continues.
        assert_eq!(plan_fetch(Some(1_961_989), &m), Fetch::Nothing);
        assert_eq!(seqs(&plan_fetch(Some(1_961_986), &m)), [1_961_987, 1_961_988, 1_961_989]);
    }
}
