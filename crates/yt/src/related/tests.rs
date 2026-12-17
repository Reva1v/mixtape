use super::*;
use crate::YtError;
use crate::api::VideoKind;
use mixtape_core::AlbumType;

fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn tid(s: &str) -> TrackId {
    TrackId::new(s)
}

fn ids(tracks: &[RelatedTrack]) -> Vec<&str> {
    tracks.iter().map(|t| t.track.id.as_str()).collect()
}

const NBSP: char = '\u{a0}';

// -- hand-made Android pages ------------------------------------------------------------------

/// A page of `elementRenderer` sections and loose description shelves.
fn page(sections: Vec<Value>) -> Value {
    json!({ "contents": { "sectionListRenderer": { "contents": sections } } })
}

fn model(m: Value) -> Value {
    json!({ "itemSectionRenderer": { "contents": [
        { "elementRenderer": { "newElement": { "type": { "componentType": { "model": m } } } } }
    ] } })
}

fn list(title: &str, items: Vec<Value>) -> Value {
    model(json!({ "musicListItemCarouselModel": { "header": { "title": title }, "items": items } }))
}

fn song(id: &str, subtitle: &str) -> Value {
    json!({
        "onTap": { "innertubeCommand": { "watchEndpoint": { "videoId": id } } },
        "nowPlayingItem": { "videoId": id },
        "title": format!("Title {id}"),
        "subtitle": subtitle,
        "thumbnail": { "image": { "sources": [
            { "url": "https://img/small", "width": 60 },
            { "url": "https://img/large", "width": 120 },
            { "url": "https://img/medium", "width": 90 },
        ] } }
    })
}

fn badged(id: &str, badge: &str) -> Value {
    let mut s = song(id, "Someone");
    s["subcategoryBadge"] = json!({ "textContent": badge });
    s
}

fn grid(header: Value, items: Vec<Value>) -> Value {
    model(
        json!({ "musicGridItemCarouselModel": { "shelf": { "header": header, "items": items } } }),
    )
}

fn link(id: &str, page_type: &str, title: &str, subtitle: &str) -> Value {
    json!({
        "onTap": { "innertubeCommand": { "browseEndpoint": {
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": page_type } },
            "browseId": id } } },
        "title": title,
        "subtitle": subtitle,
    })
}

fn playlist(subtitle: &str) -> Value {
    link("VLPL1", "MUSIC_PAGE_TYPE_PLAYLIST", "A playlist", subtitle)
}

fn details(data: Value) -> Value {
    model(json!({ "songDetailModel": { "data": data } }))
}

fn description(runs: Vec<Value>) -> Value {
    json!({ "musicDescriptionShelfRenderer": { "description": { "runs": runs } } })
}

fn run(text: &str) -> Value {
    json!({ "text": text })
}

fn linked(text: &str, url: &str) -> Value {
    json!({ "text": text, "navigationEndpoint": { "webviewEndpoint": { "url": url } } })
}

fn parse(sections: Vec<Value>) -> TrackRelated {
    parse_android(&page(sections), &tid("current"))
}

// -- related_browse_id (T005) -----------------------------------------------------------------

#[test]
fn the_related_tab_is_found_in_the_saved_answers_of_next() {
    assert_eq!(
        related_browse_id(&fixture("related_next_kish_ru.json")).as_deref(),
        Some("MPTRt_SfiqnH6ZikL-5")
    );
    assert_eq!(
        related_browse_id(&fixture("related_next_live_ru.json")).as_deref(),
        Some("MPTRt_3yzg95jWoxd")
    );
}

fn tab(id: &str) -> Value {
    json!({ "tabRenderer": { "endpoint": { "browseEndpoint": { "browseId": id } } } })
}

#[test]
fn a_next_answer_without_a_related_tab_has_no_browse_id() {
    let tabs =
        json!({ "tabs": [tab("MPLYt_lyrics"), json!({ "tabRenderer": {} }), tab("FEmusic_x")] });
    assert_eq!(related_browse_id(&tabs), None);
    assert_eq!(related_browse_id(&json!({ "tabs": [] })), None);
    assert_eq!(related_browse_id(&json!({ "tabs": "no" })), None);
    assert_eq!(related_browse_id(&json!({ "other": [] })), None);
    assert_eq!(related_browse_id(&json!({})), None);
    assert_eq!(related_browse_id(&Value::Null), None);
}

#[test]
fn the_related_tab_is_found_wherever_it_stands_among_the_tabs_and_deep_in_the_answer() {
    let next = json!({ "contents": { "x": { "tabs": [tab("MPLYt_a"), tab("MPTRt_zzz")] } } });
    assert_eq!(related_browse_id(&next).as_deref(), Some("MPTRt_zzz"));
}

// -- the three languages (T006) ---------------------------------------------------------------

#[test]
fn the_russian_page_has_every_section() {
    let r = parse_android(
        &fixture("related_android_kish_ru.json"),
        &tid("MwYV8KayfoQ"),
    );
    assert_eq!(r.source, RelatedSource::Android);

    assert_eq!(r.similar.len(), 20);
    let first = &r.similar[0];
    assert_eq!(first.track.id.as_str(), "HaWyS7l-TF0");
    assert_eq!(first.track.title, "Олений Пенис");
    assert_eq!(first.track.artists.len(), 1);
    assert_eq!(first.track.artists[0].name, "ЭЛЕКТРОСЛАБОСТЬ");
    assert_eq!(first.track.artists[0].id, None);
    assert_eq!(first.track.kind, VideoKind::Audio);
    assert_eq!(first.track.duration_ms, 0);
    assert_eq!(first.track.plays, None);
    assert!(first.badge.is_none() && !first.explicit);
    assert!(
        first
            .track
            .thumbnail
            .as_deref()
            .unwrap()
            .contains("w120-h120"),
        "the largest of the two sources: {:?}",
        first.track.thumbnail
    );
    // «Би-2 и Prague Metropolitan Symphonic Orchestra» is one artist, not two.
    let b2 = r
        .similar
        .iter()
        .find(|t| t.track.title == "Компромисс")
        .unwrap();
    assert_eq!(b2.track.artists.len(), 1);
    assert_eq!(
        b2.track.artists[0].name,
        "Би-2 и Prague Metropolitan Symphonic Orchestra"
    );
    // The explicit marker is read, the «downloaded» one is not.
    let explicit: Vec<&str> = r
        .similar
        .iter()
        .filter(|t| t.explicit)
        .map(|t| t.track.title.as_str())
        .collect();
    assert_eq!(explicit, ["Stop Narcotics"]);

    assert_eq!(r.playlists.len(), 10);
    let p = &r.playlists[0];
    assert_eq!(p.card.id.as_str(), "VLPLJosBj2327-MZVgFZL5wBGXCpYJDsXvuh");
    assert_eq!(p.card.title, "Просто музыка");
    assert_eq!(p.card.author.as_deref(), Some("Артем Алексеев"));
    assert_eq!(p.views, Some(775));
    assert_eq!(p.card.track_count, None, "775 views are not 775 tracks");
    assert_eq!(p.subtitle, "Плейлист • Артем Алексеев • 775 просмотров");
    assert!(p.card.thumbnail.is_some());
    assert_eq!(r.playlists[2].views, Some(591), "«591 просмотр»");

    assert_eq!(r.versions.len(), 7);
    let badges: Vec<Option<(VersionKind, &str)>> = r
        .versions
        .iter()
        .map(|v| v.badge.as_ref().map(|b| (b.kind, b.text.as_str())))
        .collect();
    assert_eq!(
        badges,
        [
            None,
            None,
            Some((VersionKind::Live, "ВЫСТУПЛЕНИЕ")),
            Some((VersionKind::Cover, "КАВЕР-ВЕРСИЯ")),
            Some((VersionKind::Remix, "РЕМИКС")),
            Some((VersionKind::Live, "ВЫСТУПЛЕНИЕ")),
            None,
        ]
    );
    assert!(r.versions.iter().all(|v| !v.explicit));
    assert_eq!(r.versions[0].track.id.as_str(), "TVW2KZlxvWI");
    assert_eq!(r.versions[0].track.kind, VideoKind::Video);
    assert_eq!(r.versions[0].track.plays, Some(10_000_000));
    assert_eq!(r.versions[0].track.artists[0].name, "Король и Шут");
    assert_eq!(
        r.versions[0].subtitle,
        format!("Король и Шут • 10{NBSP}млн просмотров")
    );
    assert_eq!(r.versions[2].track.plays, Some(2_400_000));
    assert_eq!(r.versions[2].track.artists[0].name, "MedvezhuT");
    assert_eq!(r.versions[3].track.plays, None);
    assert_eq!(r.versions[3].track.artists[0].name, "ShadowRealmRocks");

    assert_eq!(r.artists.len(), 10);
    assert_eq!(r.artists[0].card.name, "КняZz");
    assert_eq!(r.artists[0].card.id.as_str(), "UCPMZ_PFf_z3xpcJh-2S-mmQ");
    assert_eq!(r.artists[0].subscribers, Some(39_100));
    assert_eq!(r.artists[1].subscribers, Some(154_000));
    assert!(r.artists[0].card.thumbnail.is_some());

    let more = r.more_from.as_ref().unwrap();
    assert_eq!(more.artist.id.as_str(), "UCGGItzfUQlHDyQGiglHVahQ");
    assert_eq!(more.artist.name, "Король и Шут");
    assert!(
        more.artist
            .thumbnail
            .as_deref()
            .unwrap()
            .contains("yt3.googleusercontent.com")
    );
    assert_eq!(more.albums.len(), 17);
    assert_eq!(more.albums[0].card.id.as_str(), "MPREb_5gM5clIdm4L");
    assert_eq!(more.albums[0].card.year, Some(2023));
    assert!(
        more.albums
            .iter()
            .all(|a| a.card.album_type == Some(AlbumType::Album))
    );
    assert_eq!(more.albums[0].subtitle, "Альбом • 2023");
    assert_eq!(more.albums[0].card.artists[0].name, "Король и Шут");
    assert_eq!(
        more.albums[0].card.artists[0].id,
        Some(more.artist.id.clone())
    );
    assert!(!more.albums[0].explicit);
    assert!(
        more.albums.iter().any(|a| a.explicit),
        "«Live 2000 (Live)» is explicit"
    );

    let d = r.details.as_ref().unwrap();
    let album = d.album.as_ref().unwrap();
    assert_eq!(album.id.as_str(), "MPREb_SfiqnH6ZikL");
    assert_eq!(album.title, "Театръ демона");
    assert_eq!(d.line, format!("Король и Шут{NBSP}– Танец злобного гения"));
    assert_eq!(d.plays, Some(10_000_000));
    assert_eq!(d.year, Some(2010));
    assert_eq!(d.likes, Some(7_700));
    assert_eq!(d.subtitle, format!("10{NBSP}млн прослушиваний • 2010"));
    assert_eq!(
        d.footer,
        format!("Отметок \"Нравится\":{NBSP}7,7{NBSP}тыс.")
    );
    assert!(d.thumbnail.is_some());

    let about = r.about.as_ref().unwrap();
    assert!(
        about.text.starts_with("«Король и Шут» — советская"),
        "{}",
        about.text
    );
    assert!(
        !about.text.contains("Источник"),
        "the source line is not the text"
    );
    assert!(!about.text.ends_with('\n'));
    let links: Vec<&str> = about
        .source
        .iter()
        .filter_map(|s| s.url.as_deref())
        .collect();
    assert_eq!(
        links,
        [
            "https://ru.wikipedia.org/wiki/Король_и_Шут",
            "http://creativecommons.org/licenses/by-sa/3.0/legalcode"
        ],
        "YouTube's trailing brackets are cut off the URLs"
    );
    assert_eq!(about.source[0].text, "Источник: Wikipedia (");
    assert!(about.source.iter().all(|s| !s.text.contains('\u{200b}')));
    assert!(
        about
            .source
            .iter()
            .any(|s| s.text.contains("Creative Commons"))
    );
}

#[test]
fn the_ukrainian_page_reads_the_same_in_ukrainian() {
    let r = parse_android(
        &fixture("related_android_kish_uk.json"),
        &tid("MwYV8KayfoQ"),
    );
    assert_eq!(r.similar.len(), 20);
    assert_eq!(r.playlists.len(), 10);
    assert_eq!(r.playlists[0].views, Some(775));
    assert_eq!(
        r.playlists[0].card.author.as_deref(),
        Some("Артем Алексеев")
    );
    assert_eq!(r.playlists[0].card.track_count, None);
    assert_eq!(
        r.playlists[0].subtitle,
        "Список відтворення • Артем Алексеев • 775 переглядів"
    );
    assert_eq!(r.playlists[2].views, Some(591), "«591 перегляд»");
    assert_eq!(r.playlists[9].views, Some(394), "«394 перегляди»");
    assert_eq!(r.versions.len(), 7);
    let kinds: Vec<_> = r
        .versions
        .iter()
        .map(|v| v.badge.as_ref().map(|b| (b.kind, b.text.as_str())))
        .collect();
    assert_eq!(
        kinds,
        [
            None,
            None,
            Some((VersionKind::Live, "НАЖИВО")),
            Some((VersionKind::Cover, "КАВЕР-ВЕРСІЯ")),
            Some((VersionKind::Remix, "РЕМІКС")),
            Some((VersionKind::Live, "НАЖИВО")),
            None,
        ]
    );
    assert_eq!(
        r.versions[0].track.plays,
        Some(10_000_000),
        "«10 млн переглядів»"
    );
    assert_eq!(
        r.versions[2].track.plays,
        Some(2_400_000),
        "«2,4 млн переглядів»"
    );
    assert_eq!(
        r.versions[5].track.plays,
        Some(13_000),
        "«13 тис. переглядів»"
    );
    assert_eq!(r.artists.len(), 10);
    assert_eq!(
        r.artists[0].subscribers,
        Some(39_100),
        "«39,1 тис. підписників»"
    );
    let explicit: Vec<&str> = r
        .similar
        .iter()
        .filter(|t| t.explicit)
        .map(|t| t.track.title.as_str())
        .collect();
    assert_eq!(explicit, ["Stop Narcotics"]);
    let more = r.more_from.as_ref().unwrap();
    assert_eq!(more.albums.len(), 17);
    let d = r.details.as_ref().unwrap();
    assert_eq!(d.plays, Some(10_000_000), "«10 млн відтворень»");
    assert_eq!(d.year, Some(2010));
    assert_eq!(d.likes, Some(7_700), "«Сподобалося 7,7 тис. користувачам»");
    assert_eq!(d.album.as_ref().unwrap().id.as_str(), "MPREb_SfiqnH6ZikL");
    let about = r.about.as_ref().unwrap();
    assert!(
        about.text.starts_with("«Король и Шут» — радянський"),
        "{}",
        about.text
    );
    assert!(!about.text.contains("Джерело"));
    let links: Vec<&str> = about
        .source
        .iter()
        .filter_map(|s| s.url.as_deref())
        .collect();
    assert_eq!(
        links,
        [
            "https://uk.wikipedia.org/wiki/Король_и_Шут",
            "http://creativecommons.org/licenses/by-sa/3.0/legalcode"
        ],
        "the second URL has no stray bracket, the first one does"
    );
    assert_eq!(
        about.source.last().unwrap().text,
        ")",
        "the closing bracket run is kept"
    );
}

#[test]
fn the_english_page_has_counts_with_letters_and_explicit_albums() {
    let r = parse_android(
        &fixture("related_android_levitating_en.json"),
        &tid("OsfAnsMY21M"),
    );
    let d = r.details.as_ref().unwrap();
    assert_eq!(d.plays, Some(2_700_000_000), "«2.7B plays»");
    assert_eq!(d.year, Some(2020));
    assert_eq!(d.likes, Some(3_100_000), "«3.1M likes»");
    let album = d.album.as_ref().unwrap();
    assert_eq!(album.title, "Future Nostalgia");
    assert_eq!(album.id.as_str(), "MPREb_iWdtzQKst5b");

    assert_eq!(r.versions.len(), 8);
    let kinds: Vec<_> = r
        .versions
        .iter()
        .map(|v| v.badge.as_ref().map(|b| b.kind))
        .collect();
    assert!(kinds.contains(&Some(VersionKind::Live)));
    assert!(kinds.contains(&Some(VersionKind::Remix)));
    assert_eq!(r.versions[0].badge.as_ref().unwrap().text, "LIVE");
    assert_eq!(
        r.versions[1].badge.as_ref().unwrap().kind,
        VersionKind::Remix
    );
    assert_eq!(r.versions[1].track.plays, Some(18_000_000), "«18M views»");
    assert_eq!(r.versions[1].track.artists[0].name, "Dj Smooth");
    assert_eq!(r.versions[2].track.plays, Some(473_000), "«473K views»");
    assert_eq!(r.versions[3].track.plays, Some(4_400_000), "«4.4M views»");

    assert_eq!(r.artists[0].card.name, "Miley Cyrus");
    assert_eq!(
        r.artists[0].subscribers,
        Some(20_200_000),
        "«20.2M subscribers»"
    );
    assert_eq!(r.artists[1].subscribers, Some(1_740_000));

    assert_eq!(
        r.playlists[0].views,
        Some(716),
        "«Playlist • ootd ootd • 716 views»"
    );
    assert_eq!(r.playlists[0].card.author.as_deref(), Some("ootd ootd"));

    let more = r.more_from.as_ref().unwrap();
    assert_eq!(more.artist.name, "Dua Lipa");
    assert_eq!(more.albums.len(), 14);
    assert_eq!(more.albums[0].card.title, "Training Season's Over");
    assert_eq!(more.albums[0].card.album_type, Some(AlbumType::Ep));
    assert_eq!(more.albums[0].card.year, Some(2026));
    assert!(
        !more.albums[0].explicit,
        "«EP • 2026» has no explicit marker"
    );
    assert!(more.albums[1].explicit && more.albums[2].explicit);
    let acoustic = more
        .albums
        .iter()
        .find(|a| a.card.title == "Live Acoustic")
        .unwrap();
    assert_eq!(acoustic.card.album_type, Some(AlbumType::Ep));
    assert!(acoustic.explicit);
    assert_eq!(more.albums[1].card.album_type, Some(AlbumType::Album));

    let about = r.about.as_ref().unwrap();
    assert!(about.text.starts_with("Inspired by Dua’s self-discovery"));
    assert!(about.source.is_empty(), "no links, no source");
}

// -- edge cases (T007) ------------------------------------------------------------------------

#[test]
fn the_live_upload_page_has_only_versions_and_details() {
    let r = parse_android(
        &fixture("related_android_live_ru.json"),
        &tid("iUCo7n3L8xg"),
    );
    assert_eq!(r.versions.len(), 7);
    assert!(r.similar.is_empty() && r.playlists.is_empty() && r.artists.is_empty());
    assert!(r.more_from.is_none() && r.about.is_none());
    let d = r.details.as_ref().unwrap();
    assert_eq!(d.album, None, "an empty primaryTitle and no cover link");
    assert_eq!(d.year, None);
    assert_eq!(d.plays, Some(2_400_000));
    assert_eq!(d.likes, Some(15_000));
    assert_eq!(d.subtitle, format!("2,4{NBSP}млн просмотров"));
    assert!(!r.is_empty());
}

#[test]
fn a_page_with_nothing_known_is_empty_and_never_an_error() {
    for resp in [
        json!({}),
        Value::Null,
        json!({ "contents": {} }),
        page(vec![]),
    ] {
        let r = parse_android(&resp, &tid("current"));
        assert_eq!(r, TrackRelated::default());
        assert!(r.is_empty());
        assert_eq!(r.source, RelatedSource::Android);
    }
}

#[test]
fn an_unknown_model_between_sections_is_skipped() {
    let r = parse(vec![
        list("A", vec![song("a1", "X")]),
        model(json!({ "fooModel": { "items": [song("zzz", "X")] } })),
        json!({ "musicCarouselShelfRenderer": { "contents": [] } }),
        json!({ "somethingElse": {} }),
        grid(
            json!({}),
            vec![link(
                "UC1",
                "MUSIC_PAGE_TYPE_ARTIST",
                "Artist",
                "1 subscriber",
            )],
        ),
    ]);
    assert_eq!(ids(&r.similar), ["a1"]);
    assert_eq!(r.artists.len(), 1);
    assert_eq!(r.artists[0].subscribers, Some(1));
}

#[test]
fn rows_without_an_id_are_dropped_and_a_section_of_them_with_it() {
    let nameless = json!({ "title": "No id", "subtitle": "X" });
    let r = parse(vec![
        list("Другое", vec![nameless.clone()]),
        list(
            "Похожие",
            vec![
                nameless.clone(),
                song("a1", "X"),
                json!({ "onTap": {}, "title": "x" }),
            ],
        ),
        grid(
            json!({}),
            vec![json!({ "title": "no link", "subtitle": "Плейлист • A • 5 просмотров" })],
        ),
        grid(
            json!({}),
            vec![link("", "MUSIC_PAGE_TYPE_ARTIST", "Empty id", "")],
        ),
    ]);
    assert!(
        r.versions.is_empty(),
        "the list of nameless rows is no list"
    );
    assert_eq!(ids(&r.similar), ["a1"]);
    assert!(r.playlists.is_empty() && r.artists.is_empty());
}

#[test]
fn a_list_with_only_the_current_track_is_dropped() {
    let r = parse(vec![
        list("Другое", vec![song("current", "X")]),
        list("Похожие", vec![song("a1", "X")]),
    ]);
    assert!(r.versions.is_empty());
    assert_eq!(ids(&r.similar), ["a1"]);
    let alone = parse(vec![list(
        "Другое",
        vec![song("current", "X"), song("current", "Y")],
    )]);
    assert!(alone.is_empty());
}

#[test]
fn the_current_track_is_removed_from_similar_and_versions_and_duplicates_stay_once() {
    let r = parse(vec![
        list(
            "Похожие",
            vec![
                song("a1", "X"),
                song("current", "X"),
                song("a2", "X"),
                song("a1", "Y"),
            ],
        ),
        list(
            "Другое",
            vec![
                song("v1", "X"),
                song("v1", "X"),
                badged("current", "LIVE"),
                badged("v2", "LIVE"),
            ],
        ),
    ]);
    assert_eq!(ids(&r.similar), ["a1", "a2"]);
    assert_eq!(ids(&r.versions), ["v1", "v2"]);
    assert_eq!(
        r.similar[0].subtitle, "X",
        "the first of two rows with the same id is kept"
    );
}

#[test]
fn the_versions_list_is_known_by_its_title_in_every_language() {
    for title in [
        "Другое",
        "Другие исполнения",
        "Інші виступи",
        "Інші версії",
        "Other performances",
        "Other versions",
        "  OTHER PERFORMANCES ",
    ] {
        let r = parse(vec![
            list("Похожие треки", vec![song("s1", "X")]),
            list(title, vec![song("v1", "X")]),
        ]);
        assert_eq!(ids(&r.similar), ["s1"], "{title:?}");
        assert_eq!(ids(&r.versions), ["v1"], "{title:?}");
        // In either order.
        let r = parse(vec![
            list(title, vec![song("v1", "X")]),
            list("Похожие треки", vec![song("s1", "X")]),
        ]);
        assert_eq!(ids(&r.similar), ["s1"], "{title:?} first");
        assert_eq!(ids(&r.versions), ["v1"], "{title:?} first");
    }
}

#[test]
fn a_list_with_a_badged_row_is_the_versions_when_its_title_is_new() {
    let r = parse(vec![
        list("Новый заголовок", vec![song("s1", "X")]),
        list(
            "Ещё один заголовок",
            vec![song("v1", "X"), badged("v2", "КАВЕР-ВЕРСИЯ")],
        ),
    ]);
    assert_eq!(ids(&r.similar), ["s1"]);
    assert_eq!(ids(&r.versions), ["v1", "v2"]);
    // The badge wins over the order too.
    let r = parse(vec![
        list("Новый заголовок", vec![badged("v1", "LIVE")]),
        list("Ещё один заголовок", vec![song("s1", "X")]),
    ]);
    assert_eq!(ids(&r.versions), ["v1"]);
    assert_eq!(ids(&r.similar), ["s1"]);
}

#[test]
fn one_unknown_list_is_similar_and_two_are_similar_then_versions() {
    let one = parse(vec![list("Что-то новое", vec![song("s1", "X")])]);
    assert_eq!(ids(&one.similar), ["s1"]);
    assert!(one.versions.is_empty());
    let two = parse(vec![
        list("Что-то новое", vec![song("s1", "X")]),
        list("Что-то другое", vec![song("v1", "X")]),
    ]);
    assert_eq!(ids(&two.similar), ["s1"]);
    assert_eq!(ids(&two.versions), ["v1"]);
    let three = parse(vec![
        list("А", vec![song("s1", "X")]),
        list("Б", vec![song("v1", "X")]),
        list("В", vec![song("z1", "X")]),
    ]);
    assert_eq!(ids(&three.similar), ["s1"]);
    assert_eq!(
        ids(&three.versions),
        ["v1"],
        "a third unknown list is not shown"
    );
}

#[test]
fn badge_texts_map_to_kinds() {
    let cases = [
        ("LIVE", VersionKind::Live),
        ("НАЖИВО", VersionKind::Live),
        ("ВЫСТУПЛЕНИЕ", VersionKind::Live),
        ("ЖИВОЕ ИСПОЛНЕНИЕ", VersionKind::Live),
        ("ВИСТУП", VersionKind::Live),
        ("Live", VersionKind::Live),
        ("COVER", VersionKind::Cover),
        ("КАВЕР-ВЕРСИЯ", VersionKind::Cover),
        ("КАВЕР-ВЕРСІЯ", VersionKind::Cover),
        ("КАВЕР", VersionKind::Cover),
        ("REMIX", VersionKind::Remix),
        ("РЕМИКС", VersionKind::Remix),
        ("РЕМІКС", VersionKind::Remix),
        ("ACOUSTIC", VersionKind::Other),
        ("ДЕМО", VersionKind::Other),
        ("DELIVERY", VersionKind::Other),
    ];
    for (text, kind) in cases {
        let r = parse(vec![list("Другое", vec![badged("v1", text)])]);
        let badge = r.versions[0].badge.as_ref().unwrap();
        assert_eq!(badge.kind, kind, "{text:?}");
        assert_eq!(badge.text, text, "the text is kept as sent");
    }
    // An empty badge is no badge.
    let mut empty = song("v1", "X");
    empty["subcategoryBadge"] = json!({ "textContent": "  " });
    let r = parse(vec![list("Другое", vec![empty])]);
    assert!(r.versions[0].badge.is_none());
}

#[test]
fn explicit_is_read_from_the_icon_and_the_download_badge_is_not_explicit() {
    let mut s = song("a1", "X");
    s["musicInlineBadges"] = json!([{ "iconName": "yt_fill_downloaded_vd_theme_24" }]);
    let mut e = song("a2", "X");
    e["musicInlineBadges"] = json!([
        { "iconName": "yt_fill_downloaded_vd_theme_24" },
        { "iconName": "yt_fill_explicit_vd_theme_24" }
    ]);
    let r = parse(vec![list("Похожие", vec![s, e, song("a3", "X")])]);
    let explicit: Vec<bool> = r.similar.iter().map(|t| t.explicit).collect();
    assert_eq!(explicit, [false, true, false]);
}

#[test]
fn a_subtitle_is_a_count_and_an_artist_or_just_an_artist() {
    let r = parse(vec![list(
        "Похожие",
        vec![
            song("a1", &format!("Король и Шут • 10{NBSP}млн просмотров")),
            song("a2", "Би-2 и Prague Metropolitan Symphonic Orchestra"),
            song("a3", "Artist, Other • Album"),
            song("a4", ""),
            song("a5", "12M plays"),
            song("a6", "Artist • 1,2 тыс. просмотров • Extra"),
        ],
    )]);
    let t = &r.similar;
    assert_eq!(
        (t[0].track.plays, t[0].track.artists[0].name.as_str()),
        (Some(10_000_000), "Король и Шут")
    );
    assert_eq!((t[1].track.plays, t[1].track.artists.len()), (None, 1));
    assert_eq!(
        t[1].track.artists[0].name,
        "Би-2 и Prague Metropolitan Symphonic Orchestra"
    );
    assert_eq!(
        t[2].track.artists[0].name, "Artist, Other • Album",
        "no count: the whole subtitle"
    );
    assert_eq!(t[2].track.plays, None);
    assert!(t[3].track.artists.is_empty() && t[3].track.plays.is_none());
    assert_eq!(t[4].track.plays, Some(12_000_000));
    assert!(
        t[4].track.artists.is_empty(),
        "a bare count names no artist"
    );
    assert_eq!(
        (t[5].track.plays, t[5].track.artists[0].name.as_str()),
        (Some(1_200), "Artist • Extra")
    );
    assert!(t.iter().all(|x| x.track.album.is_none()
        && x.track.duration_ms == 0
        && x.track.track_no.is_none()));
}

#[test]
fn a_video_kind_comes_from_the_music_video_type() {
    let typed = |id: &str, ty: Option<&str>| {
        let mut s = song(id, "X");
        if let Some(ty) = ty {
            s["onTap"]["innertubeCommand"]["watchEndpoint"]["watchEndpointMusicSupportedConfigs"] =
                json!({ "watchEndpointMusicConfig": { "musicVideoType": ty } });
        }
        s
    };
    let r = parse(vec![list(
        "Похожие",
        vec![
            typed("b1", Some("MUSIC_VIDEO_TYPE_ATV")),
            typed("b2", Some("MUSIC_VIDEO_TYPE_UGC")),
            typed("b3", Some("MUSIC_VIDEO_TYPE_OMV")),
            typed("b4", Some("MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC")),
            typed("b5", None),
        ],
    )]);
    let kinds: Vec<VideoKind> = r.similar.iter().map(|t| t.track.kind).collect();
    assert_eq!(
        kinds,
        [
            VideoKind::Audio,
            VideoKind::Video,
            VideoKind::Video,
            VideoKind::Video,
            VideoKind::Unknown
        ]
    );
}

#[test]
fn a_track_id_falls_back_to_the_now_playing_item() {
    let mut s = song("a1", "X");
    s["onTap"] = json!({});
    let r = parse(vec![list("Похожие", vec![s])]);
    assert_eq!(ids(&r.similar), ["a1"]);
}

#[test]
fn thumbnails_are_the_largest_source_or_none() {
    let mut bare = song("a2", "X");
    bare.as_object_mut().unwrap().remove("thumbnail");
    let mut empty = song("a3", "X");
    empty["thumbnail"] = json!({ "image": { "sources": [] } });
    let mut proto = song("a4", "X");
    proto["thumbnail"] = json!({ "image": { "sources": [{ "url": "//img/x", "width": 5 }] } });
    let r = parse(vec![list(
        "Похожие",
        vec![song("a1", "X"), bare, empty, proto],
    )]);
    let thumbs: Vec<Option<&str>> = r
        .similar
        .iter()
        .map(|t| t.track.thumbnail.as_deref())
        .collect();
    assert_eq!(
        thumbs,
        [Some("https://img/large"), None, None, Some("https://img/x")]
    );
}

#[test]
fn playlist_subtitles_give_views_a_track_count_or_neither() {
    // Subtitle, author, views, track count.
    type Case = (&'static str, Option<&'static str>, Option<u64>, Option<u32>);
    let cases: [Case; 9] = [
        (
            "Плейлист • Автор • 629 треков",
            Some("Автор"),
            None,
            Some(629),
        ),
        (
            "Плейлист • Автор • 775 просмотров",
            Some("Автор"),
            Some(775),
            None,
        ),
        ("Плейлист • Автор", Some("Автор"), None, None),
        (
            "Playlist • Dj • 1.2M views",
            Some("Dj"),
            Some(1_200_000),
            None,
        ),
        ("Playlist • 2Pac", Some("2Pac"), None, None),
        (
            "Playlist • Автор • 1 234 трека",
            Some("Автор"),
            None,
            Some(1_234),
        ),
        ("Плейлист", None, None, None),
        ("", None, None, None),
        ("Плейлист • 775 просмотров", None, Some(775), None),
    ];
    for (subtitle, author, views, tracks) in cases {
        let r = parse(vec![grid(json!({}), vec![playlist(subtitle)])]);
        let p = &r.playlists[0];
        assert_eq!(p.card.author.as_deref(), author, "{subtitle:?}");
        assert_eq!(p.views, views, "{subtitle:?}");
        assert_eq!(p.card.track_count, tracks, "{subtitle:?}");
        assert_eq!(p.subtitle, subtitle);
    }
    // A playlist link without «VL» gets it.
    let r = parse(vec![grid(
        json!({}),
        vec![link("PLabc", "MUSIC_PAGE_TYPE_PLAYLIST", "P", "")],
    )]);
    assert_eq!(r.playlists[0].card.id.as_str(), "VLPLabc");
}

#[test]
fn grid_items_are_told_apart_by_where_they_lead() {
    let artist = |id: &str| link(id, "MUSIC_PAGE_TYPE_ARTIST", "Name", "5 тыс. подписчиков");
    let r = parse(vec![grid(
        json!({ "title": "Mixed" }),
        vec![
            artist("UC1"),
            playlist("Плейлист • A • 3 просмотра"),
            link("UCchan", "MUSIC_PAGE_TYPE_USER_CHANNEL", "A channel", "x"),
            link("VLRDx", "MUSIC_PAGE_TYPE_PLAYLIST", "Mix", ""),
            artist("UC1"),
            link(
                "MPREb_1",
                "MUSIC_PAGE_TYPE_ALBUM",
                "An album",
                "Альбом • 2020",
            ),
            link("X", "SOMETHING_ELSE", "?", ""),
        ],
    )]);
    assert_eq!(r.artists.len(), 1, "the same artist twice is one");
    assert_eq!(r.artists[0].subscribers, Some(5_000));
    assert_eq!(r.playlists.len(), 2);
    assert!(
        r.more_from.is_none(),
        "albums with no artist header are not «more from»"
    );
}

#[test]
fn more_from_needs_an_artist_header_and_albums() {
    let header = |id: &str| {
        json!({
            "title": "Король и Шут",
            "strapline": "ДРУГИЕ КОМПОЗИЦИИ ИСПОЛНИТЕЛЯ",
            "onTap": { "innertubeCommand": { "browseEndpoint": { "browseId": id } } },
            "thumbnail": { "image": { "sources": [{ "url": "https://img/avatar", "width": 60 }] } }
        })
    };
    let album = |id: &str, subtitle: &str| link(id, "MUSIC_PAGE_TYPE_ALBUM", "An album", subtitle);
    let r = parse(vec![grid(
        header("UCart"),
        vec![
            album("MPREb_1", "Альбом • 2023"),
            album("MPREb_2", "Сингл • 2020"),
            album("MPREb_3", "EP • 2019"),
            album("MPREb_1", "Альбом • 2023"),
            album("MPREb_4", "Album"),
        ],
    )]);
    let more = r.more_from.unwrap();
    assert_eq!(more.artist.id.as_str(), "UCart");
    assert_eq!(more.artist.thumbnail.as_deref(), Some("https://img/avatar"));
    let kinds: Vec<_> = more
        .albums
        .iter()
        .map(|a| (a.card.id.as_str(), a.card.album_type, a.card.year))
        .collect();
    assert_eq!(
        kinds,
        [
            ("MPREb_1", Some(AlbumType::Album), Some(2023)),
            ("MPREb_2", Some(AlbumType::Single), Some(2020)),
            ("MPREb_3", Some(AlbumType::Ep), Some(2019)),
            ("MPREb_4", Some(AlbumType::Album), None),
        ]
    );
    // The header does not lead to an artist: no section.
    let r = parse(vec![grid(
        header("MPREb_notartist"),
        vec![album("MPREb_1", "Альбом • 2023")],
    )]);
    assert!(r.more_from.is_none());
    let r = parse(vec![grid(
        json!({ "title": "x" }),
        vec![album("MPREb_1", "Альбом • 2023")],
    )]);
    assert!(r.more_from.is_none());
    // An artist header with no album: no section.
    let r = parse(vec![grid(header("UCart"), vec![])]);
    assert!(r.is_empty());
}

fn details_data(overrides: Value) -> Value {
    let mut data = json!({
        "header": "Информация о композиции",
        "primaryTitle": "Альбом",
        "secondaryTitle": "Артист – Название",
        "subtitle": "10 млн прослушиваний • 2010",
        "footer": "Отметок \"Нравится\": 7,7 тыс.",
        "thumbnail": {
            "image": { "sources": [{ "url": "https://img/cover", "width": 60 }] },
            "onTap": { "innertubeCommand": { "browseEndpoint": { "browseId": "MPREb_x" } } }
        }
    });
    for (k, v) in overrides.as_object().unwrap() {
        data[k] = v.clone();
    }
    data
}

#[test]
fn song_details_keep_the_raw_strings_and_parse_what_they_can() {
    let ok = parse(vec![details(details_data(json!({})))]);
    let d = ok.details.unwrap();
    assert_eq!(
        (d.plays, d.year, d.likes, d.line.as_str()),
        (
            Some(10_000_000),
            Some(2010),
            Some(7_700),
            "Артист – Название"
        )
    );
    assert_eq!(
        d.album,
        Some(AlbumRef {
            id: AlbumId::new("MPREb_x"),
            title: "Альбом".into()
        })
    );
    assert_eq!(d.thumbnail.as_deref(), Some("https://img/cover"));

    let odd = parse(vec![details(details_data(
        json!({ "footer": "Нравится всем", "subtitle": "когда-то" }),
    ))]);
    let d = odd.details.unwrap();
    assert_eq!((d.likes, d.plays, d.year), (None, None, None));
    assert_eq!(d.footer, "Нравится всем");
    assert_eq!(d.subtitle, "когда-то");

    let no_year = parse(vec![details(details_data(
        json!({ "subtitle": "10 млн прослушиваний" }),
    ))]);
    assert_eq!(no_year.details.as_ref().unwrap().year, None);
    assert_eq!(no_year.details.unwrap().plays, Some(10_000_000));

    let only_year = parse(vec![details(details_data(json!({ "subtitle": "2010" })))]);
    assert_eq!(only_year.details.as_ref().unwrap().year, Some(2010));
    assert_eq!(only_year.details.unwrap().plays, None);

    let no_title = parse(vec![details(details_data(json!({ "primaryTitle": "" })))]);
    assert_eq!(no_title.details.unwrap().album, None);

    let mut data = details_data(json!({}));
    data["thumbnail"].as_object_mut().unwrap().remove("onTap");
    let no_link = parse(vec![details(data)]);
    assert_eq!(no_link.details.as_ref().unwrap().album, None);
    assert!(no_link.details.unwrap().thumbnail.is_some());

    // Nothing in it: no section.
    let blank = parse(vec![details(
        json!({ "header": "Информация о композиции" }),
    )]);
    assert!(blank.details.is_none());
    let none = parse(vec![model(json!({ "songDetailModel": {} }))]);
    assert!(none.details.is_none());
}

#[test]
fn about_without_details_and_details_without_about_both_parse() {
    let only_about = parse(vec![description(vec![run("Just text.")])]);
    assert_eq!(only_about.about.as_ref().unwrap().text, "Just text.");
    assert!(only_about.details.is_none() && !only_about.is_empty());
    let only_details = parse(vec![details(details_data(json!({})))]);
    assert!(only_details.about.is_none() && only_details.details.is_some());
}

#[test]
fn a_description_without_links_is_all_text() {
    let r = parse(vec![description(vec![
        run("One.\n\n"),
        run("Two\n\nThree.\n"),
    ])]);
    let about = r.about.unwrap();
    assert_eq!(about.text, "One.\n\nTwo\n\nThree.");
    assert!(about.source.is_empty());
    // An empty description is no section.
    assert!(parse(vec![description(vec![run("  \n")])]).about.is_none());
    assert!(parse(vec![description(vec![])]).about.is_none());
    assert!(
        parse(vec![json!({ "musicDescriptionShelfRenderer": {} })])
            .about
            .is_none()
    );
}

#[test]
fn a_description_is_cut_at_the_last_blank_line_before_the_first_link() {
    let r = parse(vec![description(vec![
        run("Para one.\n\nPara two.\n\nSource: Wikipedia ("),
        linked(
            "https://en.wikipedia.org/wiki/Foo_(band)",
            "https://en.wikipedia.org/wiki/Foo_(band)",
        ),
        run("\u{200b}"),
        run(", license ("),
        linked("https://x/y", "https://x/y)"),
        run("\u{200b}"),
        run(")."),
    ])]);
    let about = r.about.unwrap();
    assert_eq!(about.text, "Para one.\n\nPara two.");
    let source: Vec<(&str, Option<&str>)> = about
        .source
        .iter()
        .map(|s| (s.text.as_str(), s.url.as_deref()))
        .collect();
    assert_eq!(
        source,
        [
            ("Source: Wikipedia (", None),
            (
                "https://en.wikipedia.org/wiki/Foo_(band)",
                Some("https://en.wikipedia.org/wiki/Foo_(band)")
            ),
            (", license (", None),
            ("https://x/y", Some("https://x/y")),
            (").", None),
        ],
        "balanced brackets stay, a stray closing one goes, zero-width runs go"
    );
}

#[test]
fn a_link_with_no_blank_line_before_it_keeps_the_text_and_the_link() {
    let r = parse(vec![description(vec![
        run("Read more at "),
        linked("the site", "https://x/"),
    ])]);
    let about = r.about.unwrap();
    assert_eq!(about.text, "Read more at");
    assert_eq!(
        about.source,
        [TextRun {
            text: "the site".into(),
            url: Some("https://x/".into())
        }]
    );
}

#[test]
fn urls_lose_only_unbalanced_closing_brackets() {
    assert_eq!(trim_url("https://x/Foo_(band)"), "https://x/Foo_(band)");
    assert_eq!(trim_url("https://x/Foo_(band))"), "https://x/Foo_(band)");
    assert_eq!(trim_url("https://x/Foo)"), "https://x/Foo");
    assert_eq!(trim_url("https://x/Foo))"), "https://x/Foo");
    assert_eq!(trim_url("https://x/Foo"), "https://x/Foo");
    assert_eq!(trim_url("  https://x/Foo) "), "https://x/Foo");
    assert_eq!(trim_url(""), "");
}

// -- the web fallback (T008) ------------------------------------------------------------------

#[test]
fn the_web_russian_page_has_the_lists_without_badges_or_details() {
    let r = parse_web(&fixture("related_web_kish_ru.json"), &tid("MwYV8KayfoQ"));
    assert_eq!(r.source, RelatedSource::Web);
    assert_eq!(r.similar.len(), 20);
    let first = &r.similar[0];
    assert_eq!(first.track.id.as_str(), "HaWyS7l-TF0");
    assert_eq!(first.track.title, "Олений Пенис");
    assert!(
        first.track.artists[0].id.is_some(),
        "web rows know their artists"
    );
    assert_eq!(
        first.track.album.as_ref().unwrap().title,
        "Зловонный Маскарад"
    );
    assert_eq!(first.subtitle, "ЭЛЕКТРОСЛАБОСТЬ");
    assert!(r.similar.iter().all(|t| t.badge.is_none()));
    let explicit: Vec<&str> = r
        .similar
        .iter()
        .filter(|t| t.explicit)
        .map(|t| t.track.title.as_str())
        .collect();
    assert_eq!(explicit, ["Stop Narcotics"]);

    assert_eq!(r.playlists.len(), 10);
    let p = &r.playlists[0];
    assert_eq!(p.card.id.as_str(), "VLPLJosBj2327-MZVgFZL5wBGXCpYJDsXvuh");
    assert_eq!(p.views, Some(775));
    assert_eq!(p.card.track_count, None, "775 views are not 775 tracks");
    assert_eq!(p.card.author.as_deref(), Some("Артем Алексеев"));

    assert_eq!(r.versions.len(), 7);
    assert!(r.versions.iter().all(|v| v.badge.is_none()));
    assert_eq!(r.versions[0].track.plays, Some(10_000_000));
    assert_eq!(
        r.versions[0].subtitle,
        format!("Король и Шут • 10{NBSP}млн просмотров")
    );

    assert_eq!(r.artists.len(), 10);
    assert_eq!(r.artists[0].card.name, "КняZz");
    assert_eq!(r.artists[0].subscribers, Some(39_100));
    assert_eq!(r.artists[1].subscribers, Some(154_000));

    let more = r.more_from.as_ref().unwrap();
    assert_eq!(more.artist.id.as_str(), "UCGGItzfUQlHDyQGiglHVahQ");
    assert_eq!(more.artist.name, "Король и Шут");
    assert!(more.artist.thumbnail.is_some());
    assert_eq!(more.albums.len(), 17);
    assert_eq!(more.albums[0].card.year, Some(2023));
    assert_eq!(more.albums[0].card.album_type, Some(AlbumType::Album));
    assert_eq!(more.albums[0].subtitle, "Альбом • 2023");

    assert!(r.details.is_none());
    let about = r.about.as_ref().unwrap();
    assert!(about.text.starts_with("«Король и Шут» — советская"));
    assert!(!about.text.contains("Источник"));
    let links: Vec<&str> = about
        .source
        .iter()
        .filter_map(|s| s.url.as_deref())
        .collect();
    assert_eq!(
        links,
        [
            "https://ru.wikipedia.org/wiki/Король_и_Шут",
            "http://creativecommons.org/licenses/by-sa/3.0/legalcode"
        ]
    );
}

#[test]
fn the_web_page_about_matches_the_android_one() {
    let web = parse_web(&fixture("related_web_kish_ru.json"), &tid("MwYV8KayfoQ"));
    let android = parse_android(
        &fixture("related_android_kish_ru.json"),
        &tid("MwYV8KayfoQ"),
    );
    let (w, a) = (web.about.unwrap(), android.about.unwrap());
    assert_eq!(w.text, a.text);
    let urls = |x: &AboutArtist| {
        x.source
            .iter()
            .filter_map(|s| s.url.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(urls(&w), urls(&a));
}

#[test]
fn the_web_english_page_has_the_english_counts() {
    let r = parse_web(
        &fixture("related_web_levitating_en.json"),
        &tid("OsfAnsMY21M"),
    );
    assert_eq!(r.source, RelatedSource::Web);
    assert!(!r.similar.is_empty() && !r.versions.is_empty());
    assert!(
        r.versions.iter().any(|v| v.track.plays == Some(18_000_000)),
        "«18M views»"
    );
    assert_eq!(r.artists[0].card.name, "Miley Cyrus");
    assert_eq!(r.artists[0].subscribers, Some(20_200_000));
    assert_eq!(r.playlists[0].views, Some(716));
    assert_eq!(r.playlists[0].card.track_count, None);
    let more = r.more_from.as_ref().unwrap();
    assert_eq!(more.artist.name, "Dua Lipa");
    assert_eq!(more.albums.len(), 14);
    assert!(
        more.albums.iter().any(|a| a.explicit),
        "explicit albums are marked"
    );
    assert!(
        more.albums
            .iter()
            .any(|a| a.card.album_type == Some(AlbumType::Ep))
    );
    assert!(r.details.is_none());
    assert!(r.about.is_some());
}

#[test]
fn the_web_page_of_a_live_upload_has_only_versions() {
    let r = parse_web(&fixture("related_web_live_ru.json"), &tid("iUCo7n3L8xg"));
    assert_eq!(r.source, RelatedSource::Web);
    assert_eq!(r.versions.len(), 7);
    assert!(r.similar.is_empty() && r.playlists.is_empty() && r.artists.is_empty());
    assert!(r.more_from.is_none() && r.details.is_none() && r.about.is_none());
    assert_eq!(r.versions[1].track.plays, Some(10_000_000));
    assert_eq!(r.versions[5].track.plays, Some(13_000));
}

#[test]
fn the_web_page_drops_the_current_track_and_an_empty_page_is_empty() {
    let r = parse_web(&fixture("related_web_live_ru.json"), &tid("TVW2KZlxvWI"));
    assert_eq!(r.versions.len(), 6);
    assert!(
        r.versions
            .iter()
            .all(|v| v.track.id.as_str() != "TVW2KZlxvWI")
    );
    let empty = parse_web(&json!({}), &tid("x"));
    assert!(empty.is_empty());
    assert_eq!(empty.source, RelatedSource::Web);
}

// -- choosing the client (T009) ---------------------------------------------------------------

fn with_a_section(source: RelatedSource) -> TrackRelated {
    let mut r = parse(vec![list("Похожие", vec![song("a1", "X")])]);
    r.source = source;
    r
}

fn empty(source: RelatedSource) -> TrackRelated {
    TrackRelated {
        source,
        ..TrackRelated::default()
    }
}

#[test]
fn android_with_a_section_wins_and_the_web_page_is_never_asked_for() {
    let called = std::cell::Cell::new(false);
    let got = choose(Ok(with_a_section(RelatedSource::Android)), || {
        called.set(true);
        Some(Ok(with_a_section(RelatedSource::Web)))
    })
    .unwrap();
    assert_eq!(got.source, RelatedSource::Android);
    assert!(!called.get());
}

#[test]
fn an_android_page_with_only_details_still_counts() {
    let mut android = empty(RelatedSource::Android);
    android.details = parse(vec![details(details_data(json!({})))]).details;
    let called = std::cell::Cell::new(false);
    let got = choose(Ok(android), || {
        called.set(true);
        None
    })
    .unwrap();
    assert!(got.details.is_some());
    assert!(!called.get());
}

#[test]
fn an_empty_android_page_gives_way_to_a_web_page_with_sections() {
    let got = choose(Ok(empty(RelatedSource::Android)), || {
        Some(Ok(with_a_section(RelatedSource::Web)))
    })
    .unwrap();
    assert_eq!(got.source, RelatedSource::Web);
    assert_eq!(ids(&got.similar), ["a1"]);
}

#[test]
fn an_android_failure_gives_way_to_a_web_page() {
    for err in [
        YtError::Network("down".into()),
        YtError::Parse("bad".into()),
        YtError::Auth,
        YtError::RateLimited,
    ] {
        let got = choose(Err(err), || Some(Ok(with_a_section(RelatedSource::Web)))).unwrap();
        assert_eq!(got.source, RelatedSource::Web);
    }
}

#[test]
fn when_both_fail_the_android_error_is_the_answer() {
    let got = choose(Err(YtError::Network("android".into())), || {
        Some(Err(YtError::RateLimited))
    });
    assert!(matches!(got, Err(YtError::Network(m)) if m == "android"));
    let got = choose(Err(YtError::Parse("android".into())), || None);
    assert!(matches!(got, Err(YtError::Parse(m)) if m == "android"));
}

#[test]
fn when_both_are_empty_the_answer_is_an_empty_page_from_android() {
    let got = choose(Ok(empty(RelatedSource::Android)), || {
        Some(Ok(empty(RelatedSource::Web)))
    })
    .unwrap();
    assert!(got.is_empty());
    assert_eq!(got.source, RelatedSource::Android);
    let got = choose(Ok(empty(RelatedSource::Android)), || None).unwrap();
    assert_eq!(got.source, RelatedSource::Android);
}

#[test]
fn a_failing_web_page_does_not_turn_an_empty_android_page_into_an_error() {
    let got = choose(Ok(empty(RelatedSource::Android)), || {
        Some(Err(YtError::Network("web".into())))
    })
    .unwrap();
    assert!(got.is_empty());
    assert_eq!(got.source, RelatedSource::Android);
}

#[test]
fn an_android_failure_and_an_empty_web_page_is_an_empty_page() {
    let got = choose(Err(YtError::Network("android".into())), || {
        Some(Ok(empty(RelatedSource::Web)))
    })
    .unwrap();
    assert!(got.is_empty());
    assert_eq!(got.source, RelatedSource::Web);
}

// -- gaps found by mutation checking ------------------------------------------------------------

#[test]
fn an_empty_first_list_does_not_hide_the_next_one_and_empty_segments_are_ignored() {
    let r = parse(vec![
        list("First", vec![song("current", "A")]),
        list("Second", vec![song("s1", "A")]),
    ]);
    assert_eq!(ids(&r.similar), ["s1"]);
    let r = parse(vec![list(
        "x",
        vec![song("a", "Artist •  • 12 млн прослушиваний")],
    )]);
    assert_eq!(r.similar[0].track.artists[0].name, "Artist");
    assert_eq!(r.similar[0].track.plays, Some(12_000_000));
}

#[test]
fn a_third_list_is_dropped_when_the_versions_are_known_by_title() {
    let r = parse(vec![
        list("One", vec![song("a", "A")]),
        list("Two", vec![song("b", "A")]),
        list("Other versions", vec![song("c", "A")]),
    ]);
    assert_eq!(ids(&r.similar), ["a"]);
    assert_eq!(ids(&r.versions), ["c"]);
}

#[test]
fn the_first_details_and_the_first_about_win() {
    let r = parse(vec![
        details(details_data(json!({ "title": "First" }))),
        details(details_data(json!({ "title": "Second" }))),
        description(vec![run("First text")]),
        description(vec![run("Second text")]),
    ]);
    assert_eq!(r.about.unwrap().text, "First text");
    let first = parse(vec![details(details_data(json!({})))]).details;
    let both = parse(vec![
        details(details_data(json!({}))),
        details(details_data(
            json!({ "secondaryTitle": "other", "subtitle": "other" }),
        )),
    ])
    .details;
    assert_eq!(both, first);
}

#[test]
fn only_channel_ids_make_an_artist_and_the_first_more_from_wins() {
    let r = parse(vec![grid(
        json!({}),
        vec![link(
            "MPLA1",
            "MUSIC_PAGE_TYPE_ARTIST",
            "Not a channel",
            "1 подписчик",
        )],
    )]);
    assert!(r.artists.is_empty());
    let header = |id: &str| json!({ "title": id, "onTap": { "innertubeCommand": { "browseEndpoint": { "browseId": id } } } });
    let album = |id: &str| link(id, "MUSIC_PAGE_TYPE_ALBUM", "An album", "Альбом • 2023");
    let r = parse(vec![
        grid(header("UCfirst"), vec![album("MPREb_1")]),
        grid(header("UCsecond"), vec![album("MPREb_2")]),
    ]);
    assert_eq!(r.more_from.unwrap().artist.id.as_str(), "UCfirst");
}

#[test]
fn playlist_authors_come_before_the_count_and_the_first_name_is_the_author() {
    type Case = (&'static str, Option<&'static str>, Option<u32>);
    let cases: [Case; 3] = [
        ("Плейлист • 629 треков", Some("629 треков"), None),
        ("Playlist • A • 2Pac", Some("A"), None),
        ("Playlist • A • B • 12 треков", Some("A"), Some(12)),
    ];
    for (subtitle, author, tracks) in cases {
        let r = parse(vec![grid(json!({}), vec![playlist(subtitle)])]);
        let p = &r.playlists[0];
        assert_eq!(p.card.author.as_deref(), author, "{subtitle:?}");
        assert_eq!(p.card.track_count, tracks, "{subtitle:?}");
    }
}

#[test]
fn zero_width_runs_are_skipped_but_linked_ones_stay() {
    let r = parse(vec![description(vec![
        run("Text.\n\nSource: "),
        linked("Wiki", "https://w/x"),
        run("\u{feff}"),
        run("\u{200b}"),
        linked("\u{200b}", "https://w/y"),
    ])]);
    let source = r.about.unwrap().source;
    let texts: Vec<_> = source.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["Source: ", "Wiki", "\u{200b}"]);
}
