use super::*;
use mixtape_core::ArtistRef;
use mixtape_library::repo::TrackMeta;
use mixtape_yt::api::VideoKind;
use mixtape_yt::radio::RadioChip;

// ---------- helpers ----------

/// A YouTube-shaped id (11 characters) made from a number.
fn yt(n: u32) -> TrackId {
    TrackId::new(format!("vid{n:08}"))
}

/// A local import id (`local…`, 16 characters).
fn local(n: u32) -> TrackId {
    TrackId::new(format!("local{n:011}"))
}

fn artist(name: &str) -> Vec<ArtistRef> {
    vec![ArtistRef {
        id: None,
        name: name.into(),
    }]
}

fn track(id: TrackId, title: &str, by: &str, secs: u64) -> YtTrack {
    YtTrack {
        id,
        title: title.into(),
        artists: artist(by),
        album: None,
        duration_ms: secs * 1000,
        thumbnail: None,
        kind: VideoKind::Unknown,
        track_no: None,
        plays: None,
    }
}

fn no_map(id: &TrackId) -> TrackId {
    id.clone()
}

/// `source_of` over a fixed clip → audio table.
fn mapped(pairs: &[(TrackId, TrackId)]) -> impl Fn(&TrackId) -> TrackId + use<> {
    let pairs = pairs.to_vec();
    move |id| {
        pairs
            .iter()
            .find(|(clip, _)| clip == id)
            .map_or_else(|| id.clone(), |(_, audio)| audio.clone())
    }
}

/// An avoid set holding one seed track.
fn avoiding(seed: &YtTrack, source_of: &dyn Fn(&TrackId) -> TrackId) -> Avoid {
    let mut a = Avoid::default();
    a.add_sourced(seed.id.clone(), Some(key_of_yt(seed)), source_of);
    a
}

fn ids(v: &[u32]) -> Vec<TrackId> {
    v.iter().map(|n| yt(*n)).collect()
}

// ---------- spread ----------

#[test]
fn spread_of_nothing_is_nothing() {
    assert!(spread::<u32>(&[], 5).is_empty());
    assert!(spread(&[1, 2, 3], 0).is_empty());
}

#[test]
fn spread_keeps_one_item_and_fewer_than_k_items() {
    assert_eq!(spread(&[7], 5), [7]);
    assert_eq!(spread(&[1, 2, 3], 5), [1, 2, 3]);
}

#[test]
fn spread_keeps_exactly_k_items() {
    assert_eq!(spread(&[1, 2, 3, 4, 5], 5), [1, 2, 3, 4, 5]);
}

#[test]
fn spread_of_seven_to_five_rounds_halves_up() {
    // Indices round(i * 6 / 4) for i in 0..5: 0, 1.5 -> 2, 3, 4.5 -> 5, 6.
    let items: Vec<u32> = (0..7).collect();
    assert_eq!(spread(&items, 5), [0, 2, 3, 5, 6]);
}

#[test]
fn spread_of_twelve_to_five() {
    // Indices round(i * 11 / 4): 0, 2.75 -> 3, 5.5 -> 6, 8.25 -> 8, 11.
    let items: Vec<u32> = (0..12).collect();
    assert_eq!(spread(&items, 5), [0, 3, 6, 8, 11]);
}

#[test]
fn spread_to_one_keeps_the_first() {
    assert_eq!(spread(&[4, 5, 6], 1), [4]);
}

#[test]
fn spread_to_two_keeps_both_ends() {
    assert_eq!(spread(&[4, 5, 6, 7], 2), [4, 7]);
}

#[test]
fn spread_keeps_first_last_order_and_never_repeats_an_index() {
    for n in 2..80u32 {
        for k in 2..=8usize {
            let items: Vec<u32> = (0..n).collect();
            let got = spread(&items, k);
            assert_eq!(got.len(), k.min(n as usize), "n={n} k={k}");
            assert_eq!(got.first(), Some(&0), "n={n} k={k}");
            if n as usize >= k {
                assert_eq!(got.last(), Some(&(n - 1)), "n={n} k={k}");
            }
            assert!(got.windows(2).all(|w| w[0] < w[1]), "n={n} k={k}: {got:?}");
        }
    }
}

// ---------- interleave ----------

#[test]
fn interleave_takes_turns_across_equal_feeds() {
    let feeds = vec![vec!["a1", "a2"], vec!["b1", "b2"], vec!["c1", "c2"]];
    assert_eq!(interleave(feeds), ["a1", "b1", "c1", "a2", "b2", "c2"]);
}

#[test]
fn interleave_lets_a_longer_feed_run_on_alone() {
    let feeds = vec![vec![1, 2, 3], vec![4], vec![5, 6]];
    assert_eq!(interleave(feeds), [1, 4, 5, 2, 6, 3]);
}

#[test]
fn interleave_skips_an_empty_feed() {
    assert_eq!(interleave(vec![vec![], vec![1, 2], vec![3]]), [1, 3, 2]);
}

#[test]
fn interleave_of_one_feed_is_that_feed() {
    assert_eq!(interleave(vec![vec![3, 1, 2]]), [3, 1, 2]);
}

#[test]
fn interleave_of_nothing_is_nothing() {
    assert!(interleave::<u32>(vec![]).is_empty());
    assert!(interleave::<u32>(vec![vec![], vec![]]).is_empty());
}

// ---------- Avoid ----------

#[test]
fn avoid_refuses_the_same_id_even_with_other_metadata() {
    let seed = track(yt(1), "Song", "Artist", 200);
    let mut a = avoiding(&seed, &no_map);
    assert!(!a.admit(&track(yt(1), "Another name", "Someone", 90), &no_map));
}

#[test]
fn avoid_lets_the_first_occurrence_in_and_refuses_the_next() {
    let mut a = Avoid::default();
    let t = track(yt(1), "Song", "Artist", 200);
    assert!(a.admit(&t, &no_map));
    assert!(!a.admit(&t, &no_map));
}

#[test]
fn avoid_refuses_a_twin_admitted_earlier_in_the_same_blend() {
    let mut a = Avoid::default();
    assert!(a.admit(&track(yt(1), "Song", "Artist", 200), &no_map));
    assert!(!a.admit(
        &track(yt(2), "Song (Official Video)", "Artist", 205),
        &no_map
    ));
}

#[test]
fn avoid_refuses_the_audio_version_the_map_gives_a_seed_clip() {
    // The audio upload has another title and length: only the map can tell it is the same.
    let seed = track(yt(1), "Clip title", "Artist", 200);
    let map = mapped(&[(yt(1), yt(2))]);
    let mut a = avoiding(&seed, &map);
    assert!(!a.admit(&track(yt(2), "Completely different", "Other", 90), &map));
}

#[test]
fn avoid_refuses_a_clip_whose_source_is_a_seed() {
    let seed = track(yt(2), "Song", "Artist", 200);
    let map = mapped(&[(yt(1), yt(2))]);
    let mut a = avoiding(&seed, &map);
    assert!(!a.admit(&track(yt(1), "Clip of it", "Other", 90), &map));
}

#[test]
fn avoid_refuses_an_unmapped_twin_within_tolerance_both_ways() {
    let clip = track(yt(1), "Song (Official Video)", "Artist", 220);
    let mut a = avoiding(&clip, &no_map);
    assert!(!a.admit(&track(yt(2), "Song", "Artist", 211), &no_map));

    let audio = track(yt(3), "Song", "Artist", 211);
    let mut b = avoiding(&audio, &no_map);
    assert!(!b.admit(
        &track(yt(4), "Song (Official Video)", "Artist", 220),
        &no_map
    ));
}

#[test]
fn avoid_keeps_a_live_version() {
    let seed = track(yt(1), "Song", "Artist", 200);
    let mut a = avoiding(&seed, &no_map);
    assert!(a.admit(&track(yt(2), "Song (Live)", "Artist", 205), &no_map));
}

#[test]
fn avoid_keeps_the_same_title_by_another_artist() {
    let seed = track(yt(1), "Song", "Artist", 200);
    let mut a = avoiding(&seed, &no_map);
    assert!(a.admit(&track(yt(2), "Song", "Somebody Else", 200), &no_map));
}

#[test]
fn avoid_keeps_a_song_outside_the_length_tolerance() {
    let seed = track(yt(1), "Song", "Artist", 200);
    let mut a = avoiding(&seed, &no_map);
    // Exactly the tolerance still counts as a twin; one second more does not.
    assert!(!a.admit(&track(yt(2), "Song", "Artist", 230), &no_map));
    assert!(a.admit(&track(yt(3), "Song", "Artist", 231), &no_map));
}

#[test]
fn avoid_never_pairs_songs_of_unknown_length() {
    let seed = track(yt(1), "Song", "Artist", 0);
    let mut a = avoiding(&seed, &no_map);
    assert!(a.admit(&track(yt(2), "Song", "Artist", 200), &no_map));
    assert!(a.admit(&track(yt(3), "Song", "Artist", 0), &no_map));
}

#[test]
fn avoid_reads_topic_and_vevo_channels_as_the_same_artist() {
    let seed = track(yt(1), "Song", "Artist - Topic", 200);
    let mut a = avoiding(&seed, &no_map);
    assert!(!a.admit(
        &track(yt(2), "Song (Official Video)", "ArtistVEVO", 203),
        &no_map
    ));
}

#[test]
fn avoid_with_no_key_matches_by_id_only() {
    // A local import is preloaded without a key: its YouTube namesake is a different file.
    let mut a = Avoid::default();
    a.add(local(1), None);
    assert!(a.admit(&track(yt(1), "Song", "Artist", 200), &no_map));
    assert!(a.contains(&local(1), None, &no_map));
}

#[test]
fn avoid_can_be_preloaded_with_ids_and_keys_by_a_caller() {
    // What `after_queue` (013) does with the queue: ids, clip -> audio pairs and twins.
    let mut a = Avoid::default();
    a.add(
        yt(1),
        Some(key_of_yt(&track(yt(1), "Queued", "Artist", 180))),
    );
    a.add(yt(9), None);
    assert!(!a.admit(&track(yt(1), "x", "y", 1), &no_map));
    assert!(!a.admit(&track(yt(9), "x", "y", 1), &no_map));
    assert!(!a.admit(
        &track(yt(2), "Queued - Official Video", "Artist", 181),
        &no_map
    ));
    assert!(a.admit(&track(yt(3), "Fresh", "Artist", 181), &no_map));
}

// ---------- prepare_seeds ----------

struct Env {
    _dir: tempfile::TempDir,
    db: Db,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    Env { _dir: dir, db }
}

impl Env {
    fn add(&self, id: &TrackId, title: &str, by: &str, secs: u64) {
        let meta = TrackMeta {
            id: id.clone(),
            title: title.into(),
            artists: artist(by),
            album: None,
            track_no: None,
            duration_ms: secs * 1000,
            cover_key: None,
        };
        self.db
            .write(move |t| repo::upsert_track(t, &meta))
            .unwrap();
    }

    /// `n` tracks `yt(1)..=yt(n)` with titles and artists that never pair up.
    fn add_distinct(&self, n: u32) {
        for i in 1..=n {
            self.add(
                &yt(i),
                &format!("Song number {i}"),
                &format!("Artist {i}"),
                200,
            );
        }
    }

    fn seeds(&self, input: &[TrackId], source_of: &dyn Fn(&TrackId) -> TrackId) -> Seeds {
        prepare_seeds(&self.db, input, source_of).unwrap()
    }
}

#[test]
fn one_seed_is_one_seed() {
    let e = env();
    e.add_distinct(1);
    let s = e.seeds(&ids(&[1]), &no_map);
    assert_eq!(s.picked, ids(&[1]));
    assert_eq!(s.queue_seeds, ids(&[1]));
    assert_eq!((s.selected, s.local, s.duplicates), (1, 0, 0));
}

#[test]
fn the_same_id_twice_collapses_to_the_first() {
    let e = env();
    e.add_distinct(2);
    let s = e.seeds(&ids(&[2, 1, 2]), &no_map);
    assert_eq!(s.picked, ids(&[2, 1]));
    assert_eq!((s.selected, s.duplicates), (3, 1));
}

#[test]
fn a_clip_and_its_mapped_audio_version_collapse_to_the_first() {
    let e = env();
    e.add(&yt(1), "Song (Official Video)", "Artist", 220);
    e.add(&yt(2), "Song", "Artist", 215);
    e.add(&yt(3), "Other", "Other Artist", 180);
    let map = mapped(&[(yt(1), yt(2))]);
    assert_eq!(e.seeds(&ids(&[1, 3, 2]), &map).picked, ids(&[1, 3]));
    assert_eq!(e.seeds(&ids(&[2, 3, 1]), &map).picked, ids(&[2, 3]));
}

#[test]
fn the_map_pairs_a_clip_with_its_audio_even_when_the_library_does_not_know_them() {
    let e = env();
    let map = mapped(&[(yt(1), yt(2))]);
    let s = e.seeds(&ids(&[1, 2]), &map);
    assert_eq!(s.picked, ids(&[1]));
    assert_eq!(s.duplicates, 1);
}

#[test]
fn a_clip_and_an_unmapped_audio_upload_of_the_same_song_collapse() {
    let e = env();
    e.add(&yt(1), "Song (Official Video)", "Artist", 220);
    e.add(&yt(2), "Song", "Artist", 215);
    let s = e.seeds(&ids(&[1, 2]), &no_map);
    assert_eq!(s.picked, ids(&[1]));
    assert_eq!(s.queue_seeds, ids(&[1]));
    assert_eq!(s.duplicates, 1);
}

#[test]
fn a_live_version_is_a_separate_seed() {
    let e = env();
    e.add(&yt(1), "Song", "Artist", 220);
    e.add(&yt(2), "Song (Live)", "Artist", 225);
    assert_eq!(e.seeds(&ids(&[1, 2]), &no_map).picked, ids(&[1, 2]));
}

#[test]
fn seven_distinct_seeds_are_spread_to_five_and_only_those_are_queued() {
    let e = env();
    e.add_distinct(7);
    let s = e.seeds(&ids(&[1, 2, 3, 4, 5, 6, 7]), &no_map);
    // Indices 0, 2, 3, 5, 6 of the list.
    assert_eq!(s.picked, ids(&[1, 3, 4, 6, 7]));
    assert_eq!(s.queue_seeds, s.picked);
    assert_eq!((s.selected, s.duplicates, s.local), (7, 0, 0));
}

#[test]
fn seven_with_three_duplicates_stay_four_and_are_not_spread() {
    let e = env();
    e.add_distinct(4);
    let s = e.seeds(&ids(&[1, 2, 1, 3, 2, 4, 3]), &no_map);
    assert_eq!(s.picked, ids(&[1, 2, 3, 4]));
    assert_eq!(s.queue_seeds, s.picked);
    assert_eq!((s.selected, s.duplicates), (7, 3));
}

#[test]
fn duplicates_are_removed_before_spreading() {
    let e = env();
    e.add_distinct(6);
    // Seven picks but only six distinct tracks: one over the limit, so five come out spread.
    let s = e.seeds(&ids(&[1, 2, 3, 3, 4, 5, 6]), &no_map);
    assert_eq!(s.duplicates, 1);
    assert_eq!(s.picked, ids(&[1, 2, 4, 5, 6]));
}

#[test]
fn only_local_ids_seed_no_radio_but_are_all_queued() {
    let e = env();
    e.add(&local(1), "Home recording", "Me", 100);
    let input = vec![local(1), local(2), local(3)];
    let s = e.seeds(&input, &no_map);
    assert!(s.picked.is_empty());
    assert_eq!(s.queue_seeds, input);
    assert_eq!((s.selected, s.local, s.duplicates), (3, 3, 0));
}

#[test]
fn local_ids_stay_in_the_queue_in_list_order_between_the_picked() {
    let e = env();
    e.add_distinct(2);
    let input = vec![local(1), yt(1), yt(2), local(2)];
    let s = e.seeds(&input, &no_map);
    assert_eq!(s.picked, ids(&[1, 2]));
    assert_eq!(s.queue_seeds, input);
    assert_eq!(s.local, 2);
}

#[test]
fn local_ids_do_not_count_against_the_limit_and_survive_the_spread() {
    let e = env();
    e.add_distinct(7);
    let input = vec![
        yt(1),
        local(1),
        yt(2),
        yt(3),
        yt(4),
        yt(5),
        yt(6),
        yt(7),
        local(2),
    ];
    let s = e.seeds(&input, &no_map);
    assert_eq!(s.picked, ids(&[1, 3, 4, 6, 7]));
    assert_eq!(
        s.queue_seeds,
        vec![yt(1), local(1), yt(3), yt(4), yt(6), yt(7), local(2)]
    );
}

#[test]
fn a_local_import_and_its_youtube_namesake_are_both_kept() {
    let e = env();
    e.add(&local(1), "Song", "Artist", 200);
    e.add(&yt(1), "Song", "Artist", 200);
    let s = e.seeds(&[local(1), yt(1)], &no_map);
    assert_eq!(s.queue_seeds, vec![local(1), yt(1)]);
    assert_eq!(s.picked, ids(&[1]));
}

#[test]
fn a_local_id_twice_collapses_by_id() {
    let e = env();
    let s = e.seeds(&[local(1), local(1)], &no_map);
    assert_eq!(s.queue_seeds, vec![local(1)]);
    assert_eq!(s.duplicates, 1);
}

#[test]
fn an_id_the_library_does_not_know_stays_and_dedupes_by_id_only() {
    let e = env();
    // Nothing is stored: no metadata, so no twin rule, only the id.
    let s = e.seeds(&ids(&[1, 2, 1]), &no_map);
    assert_eq!(s.picked, ids(&[1, 2]));
    assert_eq!(s.duplicates, 1);
}

#[test]
fn empty_input_gives_empty_seeds() {
    let e = env();
    assert_eq!(e.seeds(&[], &no_map), Seeds::default());
}

// ---------- page_of ----------

#[tokio::test]
async fn page_of_stores_the_tracks_and_keeps_chips_and_cursor() {
    let e = env();
    let covers = CoverStore::new(e._dir.path().join("covers"));
    let radio = RadioPage {
        tracks: vec![
            track(yt(1), "First", "Artist", 200),
            track(yt(2), "Second", "Artist", 190),
        ],
        chips: vec![
            RadioChip {
                id: "chip1".into(),
                title: "Familiar".into(),
                playlist_id: Some("RDfamiliar".into()),
                params: Some("p".into()),
                selected: true,
            },
            RadioChip {
                id: "chip2".into(),
                title: "Discover".into(),
                playlist_id: None,
                params: None,
                selected: false,
            },
        ],
        continuation: Some("cont".into()),
        playlist_id: Some("RDAMVMvid00000001".into()),
    };
    let page = page_of(&reqwest::Client::new(), &e.db, &covers, radio)
        .await
        .unwrap();
    assert_eq!(page.tracks, ids(&[1, 2]));
    assert_eq!(page.continuation.as_deref(), Some("cont"));
    assert_eq!(page.playlist_id.as_deref(), Some("RDAMVMvid00000001"));
    assert_eq!(
        page.chips,
        vec![
            MixChip {
                id: "chip1".into(),
                title: "Familiar".into(),
                playlist_id: Some("RDfamiliar".into()),
                params: Some("p".into()),
                selected: true,
            },
            MixChip {
                id: "chip2".into(),
                title: "Discover".into(),
                playlist_id: None,
                params: None,
                selected: false,
            },
        ]
    );
    let stored = e.db.read(|c| repo::track(c, &yt(2))).unwrap().unwrap();
    assert_eq!(stored.title, "Second");
}

#[tokio::test]
async fn page_of_an_empty_page_is_an_empty_mix_page() {
    let e = env();
    let covers = CoverStore::new(e._dir.path().join("covers"));
    let page = page_of(
        &reqwest::Client::new(),
        &e.db,
        &covers,
        RadioPage::default(),
    )
    .await
    .unwrap();
    assert!(page.tracks.is_empty() && page.chips.is_empty());
    assert!(page.continuation.is_none() && page.playlist_id.is_none());
}
