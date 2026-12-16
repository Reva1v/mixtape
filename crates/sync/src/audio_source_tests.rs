use super::*;
use mixtape_core::ArtistRef;
use mixtape_library::repo::{FileLocation, MediaFile, TrackMeta};
use mixtape_yt::resolver::Container;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

fn id(s: &str) -> TrackId {
    TrackId::new(s)
}

// ---------- the resolver ----------

fn stream(url: &str) -> ResolvedStream {
    ResolvedStream {
        url: url.into(),
        itag: 251,
        container: Container::Webm,
        size: None,
        duration_ms: 1000,
        expires_at: u64::MAX,
    }
}

/// Answers `https://<id>` for every id it is asked about and records what it saw.
#[derive(Default)]
pub(crate) struct FakeResolve {
    pub(crate) ones: Mutex<Vec<TrackId>>,
    pub(crate) batches: Mutex<Vec<Vec<TrackId>>>,
    pub(crate) invalidated: Mutex<Vec<TrackId>>,
    pub(crate) cached: Mutex<Vec<TrackId>>,
}

impl Resolve for FakeResolve {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
        self.ones.lock().unwrap().push(id.clone());
        let url = format!("https://{id}");
        Box::pin(async move { Ok(stream(&url)) })
    }

    fn invalidate(&self, id: &TrackId) {
        self.invalidated.lock().unwrap().push(id.clone());
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        self.cached.lock().unwrap().push(id.clone());
        Some(stream(&format!("https://{id}")))
    }

    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        self.batches.lock().unwrap().push(ids.to_vec());
        Box::pin(async move {
            ids.iter()
                .map(|i| (i.clone(), Ok(stream(&format!("https://{i}")))))
                .collect()
        })
    }
}

fn mapped() -> (Arc<FakeResolve>, MappedResolver<FakeResolve>) {
    let inner = Arc::new(FakeResolve::default());
    let map = AudioMap::default();
    map.set(&id("clipAAAAAAA"), &id("audioBBBBBB"));
    (inner.clone(), MappedResolver::new(inner, map))
}

#[tokio::test]
async fn a_clip_resolves_as_its_audio_version() {
    let (inner, r) = mapped();
    let s = r.resolve_one(&id("clipAAAAAAA")).await.unwrap();
    assert_eq!(s.url, "https://audioBBBBBB");
    assert_eq!(*inner.ones.lock().unwrap(), [id("audioBBBBBB")]);
}

#[tokio::test]
async fn an_unmapped_id_passes_through() {
    let (inner, r) = mapped();
    let s = r.resolve_one(&id("plainCCCCCC")).await.unwrap();
    assert_eq!(s.url, "https://plainCCCCCC");
    assert_eq!(*inner.ones.lock().unwrap(), [id("plainCCCCCC")]);
}

#[tokio::test]
async fn a_clip_switched_back_passes_through() {
    let (inner, r) = mapped();
    // The user chose the clip: its source is itself, so the entry is gone.
    r.map().set(&id("clipAAAAAAA"), &id("clipAAAAAAA"));
    assert!(r.map().is_empty());
    r.resolve_one(&id("clipAAAAAAA")).await.unwrap();
    assert_eq!(*inner.ones.lock().unwrap(), [id("clipAAAAAAA")]);
}

#[tokio::test]
async fn a_batch_maps_the_clips_and_answers_with_the_original_ids() {
    let (inner, r) = mapped();
    let ids = [id("plainCCCCCC"), id("clipAAAAAAA")];
    let out = r.resolve_batch(&ids).await;
    assert_eq!(
        *inner.batches.lock().unwrap(),
        [vec![id("plainCCCCCC"), id("audioBBBBBB")]]
    );
    let got: Vec<(TrackId, String)> = out.into_iter().map(|(i, s)| (i, s.unwrap().url)).collect();
    assert_eq!(
        got,
        [
            (id("plainCCCCCC"), "https://plainCCCCCC".to_owned()),
            (id("clipAAAAAAA"), "https://audioBBBBBB".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_clip_and_its_audio_version_in_one_batch_are_resolved_once() {
    let (inner, r) = mapped();
    let ids = [id("clipAAAAAAA"), id("audioBBBBBB")];
    let out = r.resolve_batch(&ids).await;
    assert_eq!(*inner.batches.lock().unwrap(), [vec![id("audioBBBBBB")]]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, id("clipAAAAAAA"));
}

#[tokio::test]
async fn an_empty_batch_stays_empty() {
    let (_inner, r) = mapped();
    assert!(r.resolve_batch(&[]).await.is_empty());
}

#[test]
fn cached_and_invalidate_follow_the_map() {
    let (inner, r) = mapped();
    let s = r.cached(&id("clipAAAAAAA")).unwrap();
    assert_eq!(s.url, "https://audioBBBBBB");
    r.invalidate(&id("clipAAAAAAA"));
    r.invalidate(&id("plainCCCCCC"));
    assert_eq!(*inner.cached.lock().unwrap(), [id("audioBBBBBB")]);
    assert_eq!(
        *inner.invalidated.lock().unwrap(),
        [id("audioBBBBBB"), id("plainCCCCCC")]
    );
}

#[test]
fn a_change_of_the_map_is_seen_by_the_resolver_at_once() {
    let (inner, r) = mapped();
    let map = r.map().clone();
    map.set(&id("clipAAAAAAA"), &id("otherDDDDDD"));
    assert!(r.cached(&id("clipAAAAAAA")).is_some());
    assert_eq!(*inner.cached.lock().unwrap(), [id("otherDDDDDD")]);
}

// ---------- the rule ----------

fn yt(id_: &str, title: &str, artist: &str, secs: u64, kind: VideoKind) -> YtTrack {
    YtTrack {
        id: id(id_),
        title: title.into(),
        artists: vec![ArtistRef {
            id: None,
            name: artist.into(),
        }],
        album: None,
        duration_ms: secs * 1000,
        thumbnail: None,
        kind,
        track_no: None,
        plays: None,
    }
}

fn clip(title: &str, artist: &str, secs: u64) -> Candidate {
    Candidate {
        id: id("clipAAAAAAA"),
        title: title.into(),
        first_artist: artist.into(),
        duration_ms: secs * 1000,
    }
}

fn seed(kind: VideoKind, audio: Option<YtTrack>) -> SeedVersions {
    SeedVersions {
        seed_kind: kind,
        audio,
    }
}

fn found_id(d: &Decision) -> Option<&str> {
    match d {
        Decision::Found(t) => Some(t.id.as_str()),
        _ => None,
    }
}

#[test]
fn decide_takes_the_paired_audio_version() {
    let c = clip("Song (Official Video)", "Artist", 200);
    let a = yt("audioBBBBBB", "Song", "Artist", 195, VideoKind::Audio);
    let d = decide(&c, &seed(VideoKind::Video, Some(a)), None);
    assert_eq!(found_id(&d), Some("audioBBBBBB"));
}

#[test]
fn decide_pairing_tolerance_is_thirty_seconds() {
    let c = clip("Song", "Artist", 200);
    let near = yt("audioBBBBBB", "Song", "Artist", 230, VideoKind::Audio);
    let far = yt("audioBBBBBB", "Song", "Artist", 231, VideoKind::Audio);
    assert_eq!(
        found_id(&decide(&c, &seed(VideoKind::Video, Some(near)), None)),
        Some("audioBBBBBB")
    );
    // A rejected pairing falls back to the search, like no pairing.
    assert_eq!(
        decide(&c, &seed(VideoKind::Video, Some(far)), None),
        Decision::NeedSearch
    );
}

#[test]
fn decide_pairing_with_other_version_marks_is_rejected() {
    let c = clip("Song", "Artist", 200);
    let live = yt(
        "audioBBBBBB",
        "Song (Live)",
        "Artist",
        200,
        VideoKind::Audio,
    );
    assert_eq!(
        decide(&c, &seed(VideoKind::Video, Some(live)), None),
        Decision::NeedSearch
    );
    let remix = yt(
        "audioBBBBBB",
        "Song - Remix",
        "Artist",
        200,
        VideoKind::Audio,
    );
    assert_eq!(
        decide(&c, &seed(VideoKind::Video, Some(remix)), None),
        Decision::NeedSearch
    );
}

#[test]
fn decide_a_seed_that_is_a_song_is_audio() {
    let c = clip("Song", "Artist", 200);
    assert_eq!(
        decide(&c, &seed(VideoKind::Audio, None), None),
        Decision::IsAudio
    );
    // Whatever the search says.
    assert_eq!(
        decide(&c, &seed(VideoKind::Audio, None), Some(&[])),
        Decision::IsAudio
    );
}

#[test]
fn decide_unpaired_clip_needs_a_search_then_takes_a_hit_within_ten_seconds() {
    let c = clip("Song [Official Music Video]", "Artist", 200);
    let s = seed(VideoKind::Video, None);
    assert_eq!(decide(&c, &s, None), Decision::NeedSearch);
    let hit = yt("audioBBBBBB", "Song", "Artist", 210, VideoKind::Audio);
    assert_eq!(found_id(&decide(&c, &s, Some(&[hit]))), Some("audioBBBBBB"));
}

#[test]
fn decide_search_hit_outside_ten_seconds_is_not_found() {
    let c = clip("Song", "Artist", 200);
    let s = seed(VideoKind::Video, None);
    let late = yt("audioBBBBBB", "Song", "Artist", 211, VideoKind::Audio);
    assert_eq!(decide(&c, &s, Some(&[late])), Decision::NotFound);
    let early = yt("audioBBBBBB", "Song", "Artist", 189, VideoKind::Audio);
    assert_eq!(decide(&c, &s, Some(&[early])), Decision::NotFound);
}

#[test]
fn decide_search_lookalikes_do_not_match() {
    let c = clip("Song", "Artist", 200);
    let s = seed(VideoKind::Video, None);
    let live = yt(
        "liveBBBBBBB",
        "Song (Live)",
        "Artist",
        200,
        VideoKind::Audio,
    );
    let remix = yt(
        "remixCCCCCC",
        "Song (Remix)",
        "Artist",
        200,
        VideoKind::Audio,
    );
    let sped = yt(
        "spedDDDDDDD",
        "Song (Sped Up)",
        "Artist",
        200,
        VideoKind::Audio,
    );
    let other = yt("otherEEEEEE", "Song", "Someone Else", 200, VideoKind::Audio);
    assert_eq!(
        decide(&c, &s, Some(&[live, remix, sped, other])),
        Decision::NotFound
    );
}

#[test]
fn decide_search_hits_that_are_videos_are_ignored() {
    let c = clip("Song", "Artist", 200);
    let s = seed(VideoKind::Video, None);
    let video = yt("videoBBBBBB", "Song", "Artist", 200, VideoKind::Video);
    let unknown = yt("unknownCCCC", "Song", "Artist", 200, VideoKind::Unknown);
    assert_eq!(decide(&c, &s, Some(&[video, unknown])), Decision::NotFound);
}

#[test]
fn decide_closest_length_wins_among_hits() {
    let c = clip("Song", "Artist", 200);
    let s = seed(VideoKind::Video, None);
    let far = yt("farBBBBBBBB", "Song", "Artist", 207, VideoKind::Audio);
    let near = yt("nearCCCCCCC", "Song", "Artist", 201, VideoKind::Audio);
    assert_eq!(
        found_id(&decide(&c, &s, Some(&[far, near]))),
        Some("nearCCCCCCC")
    );
}

#[test]
fn decide_vevo_and_topic_names_are_the_same_artist() {
    let c = clip("Song", "ArtistVEVO", 200);
    let s = seed(VideoKind::Video, None);
    let hit = yt(
        "audioBBBBBB",
        "Song",
        "Artist - Topic",
        200,
        VideoKind::Audio,
    );
    assert_eq!(found_id(&decide(&c, &s, Some(&[hit]))), Some("audioBBBBBB"));
}

#[test]
fn decide_cyrillic_titles_and_artists() {
    let c = clip("Звезда (Official Video)", "Кино", 240);
    let s = seed(VideoKind::Video, None);
    let hit = yt("audioBBBBBB", "звезда", "Кино", 243, VideoKind::Audio);
    assert_eq!(found_id(&decide(&c, &s, Some(&[hit]))), Some("audioBBBBBB"));
}

#[test]
fn decide_a_clip_with_no_artist_never_matches() {
    let c = clip("Song", "", 200);
    let s = seed(VideoKind::Video, None);
    let hit = yt("audioBBBBBB", "Song", "", 200, VideoKind::Audio);
    assert_eq!(decide(&c, &s, Some(&[hit])), Decision::NotFound);
}

#[test]
fn decide_the_clips_own_id_among_songs_means_it_is_a_song() {
    let c = clip("Song", "Artist", 200);
    let s = seed(VideoKind::Unknown, None);
    let me = yt("clipAAAAAAA", "Song", "Artist", 200, VideoKind::Audio);
    assert_eq!(decide(&c, &s, Some(&[me])), Decision::IsAudio);
    // As a video it is just not an audio version of itself.
    let me_video = yt("clipAAAAAAA", "Song", "Artist", 200, VideoKind::Video);
    assert_eq!(decide(&c, &s, Some(&[me_video])), Decision::NotFound);
}

#[test]
fn decide_a_pairing_to_itself_is_ignored() {
    let c = clip("Song", "Artist", 200);
    let me = yt("clipAAAAAAA", "Song", "Artist", 200, VideoKind::Audio);
    assert_eq!(
        decide(&c, &seed(VideoKind::Video, Some(me)), None),
        Decision::NeedSearch
    );
}

#[test]
fn decide_a_missing_seed_with_no_hits_is_not_found() {
    let c = clip("Song", "Artist", 200);
    let s = seed(VideoKind::Unknown, None);
    assert_eq!(decide(&c, &s, None), Decision::NeedSearch);
    assert_eq!(decide(&c, &s, Some(&[])), Decision::NotFound);
}

#[test]
fn the_search_query_is_artist_and_clean_title() {
    assert_eq!(
        search_query(&clip("Song (Official Video)", "Artist", 1)),
        "Artist song"
    );
    assert_eq!(search_query(&clip("Song", "", 1)), "song");
}

// ---------- check and the checker on a database ----------

#[derive(Clone)]
enum Fail {
    Unavailable,
    RateLimited,
    Network,
}

impl Fail {
    fn err(&self) -> YtError {
        match self {
            Self::Unavailable => YtError::Unavailable("no queue".into()),
            Self::RateLimited => YtError::RateLimited,
            Self::Network => YtError::Network("down".into()),
        }
    }
}

/// Answers the lookups from tables and records every call.
pub(crate) struct Fake {
    seeds: Mutex<HashMap<TrackId, Result<SeedVersions, Fail>>>,
    songs: Mutex<Result<Vec<YtTrack>, Fail>>,
    calls: Mutex<Vec<String>>,
    seed_times: Mutex<Vec<tokio::time::Instant>>,
    inflight: AtomicUsize,
    max_inflight: AtomicUsize,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            seeds: Mutex::new(HashMap::new()),
            songs: Mutex::new(Ok(Vec::new())),
            calls: Mutex::new(Vec::new()),
            seed_times: Mutex::new(Vec::new()),
            inflight: AtomicUsize::new(0),
            max_inflight: AtomicUsize::new(0),
        })
    }

    fn seed(&self, clip: &str, answer: Result<SeedVersions, Fail>) {
        self.seeds.lock().unwrap().insert(id(clip), answer);
    }

    fn songs(&self, answer: Result<Vec<YtTrack>, Fail>) {
        *self.songs.lock().unwrap() = answer;
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn seed_calls(&self) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.starts_with("seed:"))
            .count()
    }
}

impl Lookup for Fake {
    async fn seed_versions(&self, id: &TrackId) -> Result<SeedVersions, YtError> {
        self.calls.lock().unwrap().push(format!("seed:{id}"));
        self.seed_times
            .lock()
            .unwrap()
            .push(tokio::time::Instant::now());
        let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_inflight.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.inflight.fetch_sub(1, Ordering::SeqCst);
        let answer = self.seeds.lock().unwrap().get(id).cloned();
        match answer {
            Some(Ok(v)) => Ok(v),
            Some(Err(f)) => Err(f.err()),
            None => Ok(seed(VideoKind::Unknown, None)),
        }
    }

    async fn search_songs(&self, query: &str) -> Result<Vec<YtTrack>, YtError> {
        self.calls.lock().unwrap().push(format!("search:{query}"));
        self.songs.lock().unwrap().clone().map_err(|f| f.err())
    }
}

struct Env {
    _dir: tempfile::TempDir,
    db: Db,
    covers: CoverStore,
    map: AudioMap,
    fake: Arc<Fake>,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    let covers = CoverStore::new(dir.path().join("covers"));
    Env {
        _dir: dir,
        db,
        covers,
        map: AudioMap::default(),
        fake: Fake::new(),
    }
}

impl Env {
    /// A liked clip (a YouTube video without an album).
    fn add_clip(&self, id_: &str, title: &str, artist: &str, secs: u64) {
        let meta = TrackMeta {
            id: id(id_),
            title: title.into(),
            artists: vec![ArtistRef {
                id: None,
                name: artist.into(),
            }],
            album: None,
            track_no: None,
            duration_ms: secs * 1000,
            cover_key: None,
        };
        let key = id_.to_owned();
        self.db
            .write(move |t| {
                repo::upsert_track(t, &meta)?;
                t.execute(
                    "UPDATE tracks SET liked = 1, liked_at = 1000 WHERE id = ?1",
                    [&key],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn checker(&self) -> Checker<Fake> {
        Checker::new(
            self.fake.clone(),
            self.db.clone(),
            self.covers.clone(),
            self.map.clone(),
        )
    }

    fn candidate(&self, id_: &str) -> Candidate {
        let now = repo::now_ms();
        self.db
            .read(move |c| lib::candidates(c, now, 1000))
            .unwrap()
            .into_iter()
            .find(|c| c.id.as_str() == id_)
            .expect("a candidate")
    }

    fn needs_check(&self, id_: &str) -> bool {
        let tid = id(id_);
        self.db
            .read(move |c| lib::needs_check(c, &tid, repo::now_ms()))
            .unwrap()
    }

    fn source(&self, id_: &str) -> TrackId {
        let tid = id(id_);
        self.db.read(move |c| lib::current_source(c, &tid)).unwrap()
    }

    fn checked_at(&self, id_: &str) -> Option<i64> {
        let key = id_.to_owned();
        self.db
            .read(move |c| {
                Ok(c.query_row(
                    "SELECT audio_checked_at FROM tracks WHERE id = ?1",
                    [&key],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    }

    fn kind(&self, id_: &str) -> Option<String> {
        let key = id_.to_owned();
        self.db
            .read(move |c| {
                Ok(
                    c.query_row("SELECT video_kind FROM tracks WHERE id = ?1", [&key], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap()
    }

    fn state(&self, id_: &str) -> Option<String> {
        let key = id_.to_owned();
        self.db
            .read(move |c| {
                Ok(
                    c.query_row("SELECT state FROM tracks WHERE id = ?1", [&key], |r| {
                        r.get(0)
                    })
                    .ok(),
                )
            })
            .unwrap()
    }
}

fn paired(audio: YtTrack) -> Result<SeedVersions, Fail> {
    Ok(seed(VideoKind::Video, Some(audio)))
}

#[tokio::test]
async fn a_paired_audio_version_is_stored_as_remote_and_used() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song (Official Video)", "Artist", 200);
    e.fake.seed(
        "clipAAAAAAA",
        paired(yt("audioBBBBBB", "Song", "Artist", 198, VideoKind::Audio)),
    );
    let c = e.candidate("clipAAAAAAA");

    let r = check(&*e.fake, &e.db, &e.covers, &e.map, &c).await.unwrap();

    let Checked::Found(applied) = r else {
        panic!("{r:?}")
    };
    assert_eq!(applied.clip, id("clipAAAAAAA"));
    assert_eq!(applied.change.from, id("clipAAAAAAA"));
    assert_eq!(applied.change.to, id("audioBBBBBB"));
    assert_eq!(e.source("clipAAAAAAA"), id("audioBBBBBB"));
    assert_eq!(e.map.get(&id("clipAAAAAAA")), Some(id("audioBBBBBB")));
    assert_eq!(
        e.state("audioBBBBBB").as_deref(),
        Some("remote"),
        "the audio version has a row of its own, not downloaded"
    );
    assert_eq!(e.kind("audioBBBBBB").as_deref(), Some("audio"));
    assert_eq!(e.kind("clipAAAAAAA").as_deref(), Some("video"));
    assert!(!e.needs_check("clipAAAAAAA"));
    assert_eq!(
        e.fake.calls(),
        ["seed:clipAAAAAAA"],
        "a pairing needs no search"
    );
}

#[tokio::test]
async fn a_search_hit_is_used_when_there_is_no_pairing() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song [Official Video]", "Artist", 200);
    e.fake.seed("clipAAAAAAA", Ok(seed(VideoKind::Video, None)));
    e.fake.songs(Ok(vec![
        yt(
            "liveBBBBBBB",
            "Song (Live)",
            "Artist",
            200,
            VideoKind::Audio,
        ),
        yt("audioCCCCCC", "Song", "Artist", 204, VideoKind::Audio),
    ]));
    let c = e.candidate("clipAAAAAAA");

    let r = check(&*e.fake, &e.db, &e.covers, &e.map, &c).await.unwrap();

    assert!(matches!(r, Checked::Found(_)));
    assert_eq!(e.source("clipAAAAAAA"), id("audioCCCCCC"));
    assert_eq!(e.fake.calls(), ["seed:clipAAAAAAA", "search:Artist song"]);
}

#[tokio::test]
async fn a_live_or_remix_lookalike_or_another_artist_is_not_taken() {
    for hit in [
        yt(
            "liveBBBBBBB",
            "Song (Live)",
            "Artist",
            200,
            VideoKind::Audio,
        ),
        yt(
            "remixBBBBBB",
            "Song (Remix)",
            "Artist",
            200,
            VideoKind::Audio,
        ),
        yt("otherBBBBBB", "Song", "Other Artist", 200, VideoKind::Audio),
    ] {
        let e = env();
        e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
        e.fake.songs(Ok(vec![hit]));
        let c = e.candidate("clipAAAAAAA");

        let r = check(&*e.fake, &e.db, &e.covers, &e.map, &c).await.unwrap();

        assert_eq!(r, Checked::NotFound);
        assert_eq!(e.source("clipAAAAAAA"), id("clipAAAAAAA"));
        assert!(e.map.is_empty());
        assert!(
            e.checked_at("clipAAAAAAA").is_some(),
            "an answer is written: not asked again for 30 days"
        );
        assert!(!e.needs_check("clipAAAAAAA"));
    }
}

#[tokio::test]
async fn a_song_is_marked_and_never_asked_again() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.fake.seed("clipAAAAAAA", Ok(seed(VideoKind::Audio, None)));
    let c = e.candidate("clipAAAAAAA");

    let r = check(&*e.fake, &e.db, &e.covers, &e.map, &c).await.unwrap();

    assert_eq!(r, Checked::IsAudio);
    assert_eq!(e.kind("clipAAAAAAA").as_deref(), Some("audio"));
    assert!(!e.needs_check("clipAAAAAAA"));
    assert_eq!(e.fake.calls(), ["seed:clipAAAAAAA"]);
}

#[tokio::test]
async fn errors_write_nothing() {
    for fail in [Fail::Unavailable, Fail::RateLimited, Fail::Network] {
        let e = env();
        e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
        e.fake.seed("clipAAAAAAA", Err(fail.clone()));
        let c = e.candidate("clipAAAAAAA");

        assert!(check(&*e.fake, &e.db, &e.covers, &e.map, &c).await.is_err());

        assert_eq!(e.checked_at("clipAAAAAAA"), None);
        assert!(e.needs_check("clipAAAAAAA"), "still a candidate");
        assert!(e.map.is_empty());
    }
}

#[tokio::test]
async fn a_failing_search_writes_nothing_either() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.fake.songs(Err(Fail::RateLimited));
    let c = e.candidate("clipAAAAAAA");

    assert!(matches!(
        check(&*e.fake, &e.db, &e.covers, &e.map, &c).await,
        Err(YtError::RateLimited)
    ));
    assert_eq!(e.checked_at("clipAAAAAAA"), None);
    assert!(e.needs_check("clipAAAAAAA"));
}

#[tokio::test]
async fn a_library_file_of_the_clip_gets_a_replacement_job() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.db.write(|t| {
        repo::put_media_file(
            t,
            &MediaFile {
                track_id: id("clipAAAAAAA"),
                path: "library/clipAAAAAAA.webm".into(),
                container: "webm".into(),
                itag: Some(251),
                size_bytes: 10,
                sample_rate: None,
                location: FileLocation::Library,
            },
        )
    })
    .unwrap();
    e.fake.seed(
        "clipAAAAAAA",
        paired(yt("audioBBBBBB", "Song", "Artist", 200, VideoKind::Audio)),
    );
    let c = e.candidate("clipAAAAAAA");

    let Checked::Found(a) = check(&*e.fake, &e.db, &e.covers, &e.map, &c).await.unwrap() else {
        panic!("not found")
    };

    assert!(
        a.followup.queued,
        "the clip's file is replaced in the background"
    );
    assert_eq!(a.followup.delete, None, "and stays until then");
    assert_eq!(e.state("clipAAAAAAA").as_deref(), Some("downloaded"));
}

#[tokio::test]
async fn a_clip_the_user_switched_back_to_keeps_its_choice() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    // The user's choice is made before any answer: the check is not even asked for it.
    e.db.write(|t| lib::set_pref(t, &id("clipAAAAAAA"), lib::AudioPref::Clip))
        .unwrap();
    e.fake.seed(
        "clipAAAAAAA",
        paired(yt("audioBBBBBB", "Song", "Artist", 200, VideoKind::Audio)),
    );
    let sweep = e.checker().sweep(100).await;
    assert_eq!(sweep.checked, 0);
    assert!(e.fake.calls().is_empty());
    assert_eq!(e.source("clipAAAAAAA"), id("clipAAAAAAA"));
}

// The checker

#[tokio::test(start_paused = true)]
async fn the_sweep_stops_at_one_hundred() {
    let e = env();
    for i in 0..150 {
        e.add_clip(&format!("clip{i:07}"), &format!("Song {i}"), "Artist", 200);
    }
    let checker = e.checker();

    let report = checker.sweep(SWEEP_LIMIT).await;

    assert_eq!(report.checked, 100);
    assert_eq!(e.fake.seed_calls(), 100);
    // The rest wait for the next trigger.
    let report = checker.sweep(SWEEP_LIMIT).await;
    assert_eq!(report.checked, 50);
}

#[tokio::test(start_paused = true)]
async fn checks_run_one_at_a_time_with_a_pause_between() {
    let e = env();
    for i in 0..4 {
        e.add_clip(&format!("clip{i:07}"), &format!("Song {i}"), "Artist", 200);
    }
    let checker = Arc::new(e.checker());

    // A second sweep while one runs does nothing.
    let (a, b) = tokio::join!(checker.sweep(100), checker.sweep(100));
    let (done, busy) = if a.busy { (b, a) } else { (a, b) };
    assert!(busy.busy);
    assert_eq!(done.checked, 4);
    assert_eq!(e.fake.max_inflight.load(Ordering::SeqCst), 1);
    let times = e.fake.seed_times.lock().unwrap().clone();
    for w in times.windows(2) {
        assert!(w[1] - w[0] >= Duration::from_secs(1), "paced: {w:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_stops_the_run_and_backs_the_pacer_off() {
    let e = env();
    for i in 0..3 {
        e.add_clip(&format!("clip{i:07}"), &format!("Song {i}"), "Artist", 200);
    }
    // The first candidate in order is the newest like; make the second one fail.
    let order: Vec<TrackId> = {
        let now = repo::now_ms();
        e.db.read(move |c| lib::candidates(c, now, 10))
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    e.fake.seed(order[1].as_str(), Err(Fail::RateLimited));
    let checker = e.checker();

    let report = checker.sweep(100).await;

    assert!(report.stopped);
    assert_eq!(report.checked, 1);
    assert_eq!(e.fake.seed_calls(), 2, "the third is not asked");
    assert!(checker.backoff_remaining().is_some());
    assert!(e.needs_check(order[1].as_str()), "nothing written for it");
    assert!(e.needs_check(order[2].as_str()));
}

#[tokio::test(start_paused = true)]
async fn a_network_error_stops_the_run_and_writes_nothing() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.add_clip("clipBBBBBBB", "Other", "Artist", 200);
    e.fake.seed("clipAAAAAAA", Err(Fail::Network));
    e.fake.seed("clipBBBBBBB", Err(Fail::Network));
    let checker = e.checker();

    let report = checker.sweep(100).await;

    assert!(report.stopped);
    assert_eq!(report.checked, 0);
    assert_eq!(e.fake.seed_calls(), 1, "offline: one try, not a hundred");
    assert!(e.needs_check("clipAAAAAAA") && e.needs_check("clipBBBBBBB"));
}

#[tokio::test(start_paused = true)]
async fn a_clip_without_a_queue_panel_is_skipped_until_the_next_start() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Gone", "Artist", 200);
    e.add_clip("clipBBBBBBB", "Fine", "Artist", 200);
    e.fake.seed("clipAAAAAAA", Err(Fail::Unavailable));
    e.fake.seed("clipBBBBBBB", Ok(seed(VideoKind::Audio, None)));
    let checker = e.checker();

    let first = checker.sweep(100).await;
    assert_eq!((first.checked, first.stopped), (1, false));
    assert!(e.needs_check("clipAAAAAAA"));
    let asked = e.fake.seed_calls();

    checker.sweep(100).await;

    assert_eq!(e.fake.seed_calls(), asked, "not asked again this session");
    assert_eq!(e.checked_at("clipAAAAAAA"), None);
}

#[tokio::test(start_paused = true)]
async fn the_sweep_tells_the_app_about_each_switch() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.fake.seed(
        "clipAAAAAAA",
        paired(yt("audioBBBBBB", "Song", "Artist", 200, VideoKind::Audio)),
    );
    let checker = e.checker();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    checker.set_on_change(move |a| sink.lock().unwrap().push(a.clone()));

    let report = checker.sweep(100).await;

    assert_eq!((report.checked, report.found), (1, 1));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].change.to, id("audioBBBBBB"));
}

#[tokio::test(start_paused = true)]
async fn the_sweep_skips_a_clip_settled_while_it_waited() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    let checker = e.checker();
    // The user switched to the clip after the list was read: nothing is asked for it.
    e.db.write(|t| lib::set_pref(t, &id("clipAAAAAAA"), lib::AudioPref::Clip))
        .unwrap();
    let report = checker.sweep(100).await;
    assert_eq!(report.checked, 0);
    assert_eq!(e.fake.seed_calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn check_now_answers_one_track_and_ignores_settled_ones() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.fake.seed(
        "clipAAAAAAA",
        paired(yt("audioBBBBBB", "Song", "Artist", 200, VideoKind::Audio)),
    );
    let checker = e.checker();

    assert!(matches!(
        checker.check_now(&id("clipAAAAAAA")).await,
        Some(Checked::Found(_))
    ));
    assert_eq!(e.source("clipAAAAAAA"), id("audioBBBBBB"));
    // Settled now, and a track that is not a candidate at all.
    assert_eq!(checker.check_now(&id("clipAAAAAAA")).await, None);
    assert_eq!(checker.check_now(&id("unknownAAAA")).await, None);
    assert_eq!(e.fake.seed_calls(), 1);
}

#[tokio::test(start_paused = true)]
async fn check_now_does_not_wait_out_a_backoff() {
    let e = env();
    e.add_clip("clipAAAAAAA", "Song", "Artist", 200);
    e.add_clip("clipBBBBBBB", "Other", "Artist", 200);
    e.fake.seed("clipAAAAAAA", Err(Fail::RateLimited));
    let checker = e.checker();
    checker.sweep(100).await;
    assert!(checker.backoff_remaining().is_some());
    let asked = e.fake.seed_calls();

    let before = tokio::time::Instant::now();
    assert_eq!(checker.check_now(&id("clipBBBBBBB")).await, None);

    assert_eq!(tokio::time::Instant::now(), before, "no waiting");
    assert_eq!(e.fake.seed_calls(), asked);
}
