use super::*;
use crate::import::{Report, build};

const SAMPLE: &str = include_str!("../tests/fixtures/opra_sample.jsonl");

fn sample() -> (String, Report) {
    build(SAMPLE, "2026-01-02", "abc").unwrap()
}

/// Ids of what `query` finds, in order.
fn ids(db: &Db, query: &str) -> Vec<String> {
    db.search(query, 50).into_iter().map(|m| m.id).collect()
}

fn line(id: &str, vendor: &str, name: &str) -> String {
    format!("{id}\t{vendor}\t{name}\tin_ear\t[[\"a\",\"AutoEQ\",\"d\",null,[[0,100,1,1]]]]\n")
}

/// Names chosen to cover each rule of the search.
fn shelf() -> String {
    [
        line("sen::hd600", "Sennheiser", "HD 600"),
        line("sen::hd6000", "Sennheiser", "HD 6000 Pro"),
        line("sen::hd580", "Sennheiser", "Sennheiser HD 580"),
        line("tru::red", "TRUTHEAR", "Zero Red"),
        line("tru::xred", "TRUTHEAR", "x Crinacle Zero Red"),
        line("tru::zeroed", "Acme", "Zeroed Redux Ultra Long"),
        line("acm::ru", "Маяк", "Звук 5"),
        line("bey::dt", "beyerdynamic", "DT 770 (80 Ω)"),
    ]
    .concat()
}

#[test]
fn search_finds_words_in_vendor_and_name() {
    let data = shelf();
    let db = Db::new(&data);
    assert_eq!(
        ids(&db, "zero red"),
        ["tru::red", "tru::xred", "tru::zeroed"]
    );
    assert_eq!(ids(&db, "ZERO  Red!"), ids(&db, "zero red"));
    // A vendor alone finds all of its models; shorter names first.
    assert_eq!(
        ids(&db, "sennheiser"),
        ["sen::hd580", "sen::hd600", "sen::hd6000"]
    );
    assert_eq!(ids(&db, "truthear"), ["tru::red", "tru::xred"]);
    // Every word has to be there.
    assert!(ids(&db, "zero blue").is_empty());
    assert!(ids(&db, "sennheiser red").is_empty());
}

#[test]
fn search_does_not_mind_the_spaces_in_a_model_number() {
    let data = shelf();
    let db = Db::new(&data);
    for query in [
        "HD600",
        "hd 600",
        "hd-600",
        "sennheiserhd600",
        "sennheiser hd600",
    ] {
        assert_eq!(ids(&db, query), ["sen::hd600", "sen::hd6000"], "{query}");
    }
    assert_eq!(ids(&db, "dt770"), ["bey::dt"]);
    // Only from the start of a word, not across the seam of two.
    assert!(ids(&db, "rhd6").is_empty());
}

#[test]
fn search_orders_name_start_then_word_start_then_the_rest() {
    let data = [
        line("a::inside", "V", "Ared"),
        line("a::word", "V", "Big Red One"),
        line("a::start", "V", "Red Something Very Long"),
        line("a::vendor", "Redco", "Q"),
    ]
    .concat();
    let db = Db::new(&data);
    // «vendor name» starting with the query counts as the start too.
    assert_eq!(
        ids(&db, "red"),
        ["a::vendor", "a::start", "a::word", "a::inside"]
    );
}

#[test]
fn search_of_nothing_is_nothing_and_odd_queries_are_harmless() {
    let data = shelf();
    let db = Db::new(&data);
    for query in ["", "   ", "-/()", "🎧"] {
        assert!(ids(&db, query).is_empty(), "{query:?}");
    }
    assert!(ids(&db, &"q".repeat(1_000)).is_empty());
    assert!(ids(&db, &"zero ".repeat(200)).len() == 3);
    // One letter is a query like any other.
    assert_eq!(ids(&db, "x"), ["tru::xred", "tru::zeroed"]);
    assert_eq!(ids(&db, "МАЯК звук"), ["acm::ru"]);
    assert!(ids(&db, "ω").contains(&"bey::dt".to_owned()));
}

#[test]
fn search_stops_at_the_limit_keeping_the_best() {
    let data = shelf();
    let db = Db::new(&data);
    assert_eq!(db.search("zero", 0), []);
    let got = db.search("zero", 2);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].id, "tru::red");
}

#[test]
fn a_model_shows_its_vendor_once_and_says_how_many_profiles_it_has() {
    let data = "x::y\tAcme\tACME One\tin_ear\t[[\"a\",\"AutoEQ\",\"d\",null,[[0,1,1,1]]],[\"b\",\"AutoEQ\",\"e\",null,[]]]\n";
    let db = Db::new(data);
    assert_eq!(
        db.search("one", 9),
        [Model {
            id: "x::y".into(),
            vendor: "Acme".into(),
            name: "One".into(),
            form: "in_ear".into(),
            profiles: 2,
        }]
    );
    assert_eq!(without_vendor("Acme", "Acme"), "Acme");
    assert_eq!(without_vendor("Acme ", "Acme"), "Acme ");
    assert_eq!(without_vendor("Acmeon", "Acme"), "Acmeon");
    assert_eq!(without_vendor("Маяк 5", "Acme"), "Маяк 5");
    assert_eq!(without_vendor("A", "Acme"), "A");
}

#[test]
fn an_unknown_model_has_no_profiles() {
    let data = shelf();
    assert_eq!(Db::new(&data).profiles("sen::hd60"), None);
    assert_eq!(profiles("no such model"), None);
}

#[test]
fn profiles_come_in_order_of_trust() {
    let rows = [
        ("AutoEQ", "Measured by Zed"),
        ("Rtings/AutoEQ", "Target_Harman_IEM"),
        ("AutoEQ", "Measured by crinacle (Bass+)"),
        ("AutoEQ", "Measured by Amir"),
        ("AutoEQ", "Measured by Rtings"),
        ("AutoEQ", "Measured by oratory1990"),
        ("oratory1990", "USound Target"),
        ("AutoEQ", "Measured by crinacle"),
        ("oratory1990", "Harman Target"),
    ];
    let json: Vec<String> = rows
        .iter()
        .enumerate()
        .map(|(i, (a, d))| format!("[\"{i}\",\"{a}\",\"{d}\",null,[[0,100,1,1]]]"))
        .collect();
    let data = format!("a::b\tA\tB\tin_ear\t[{}]\n", json.join(","));
    let got: Vec<String> = Db::new(&data)
        .profiles("a::b")
        .unwrap()
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(got, ["8", "6", "5", "7", "2", "4", "1", "3", "0"]);
}

#[test]
fn equal_labels_are_numbered() {
    let data = "a::b\tA\tB\tin_ear\t[\
        [\"1\",\"AutoEQ\",\"Measured by x\",null,[]],\
        [\"2\",\"AutoEQ\",\"Measured by x\",null,[]],\
        [\"3\",\"AutoEQ\",\"Measured by y\",null,[]],\
        [\"4\",\"AutoEQ\",\"Measured by x\",null,[]],\
        [\"5\",\"Other\",\"Measured by x\",null,[]]]\n";
    let got: Vec<String> = Db::new(data)
        .profiles("a::b")
        .unwrap()
        .into_iter()
        .map(|p| p.details)
        .collect();
    assert_eq!(
        got,
        [
            "Measured by x",
            "Measured by x (2)",
            "Measured by x (3)",
            "Measured by y",
            "Measured by x",
        ]
    );
}

#[test]
fn a_damaged_line_is_left_out_without_a_panic() {
    let data = format!(
        "# d, s, 9 models, 9 profiles\nshort\tline\n\n{}bad::json\tA\tBad\tin_ear\t[[\"a\",\n{}",
        line("g::one", "Good", "One"),
        line("g::two", "Good", "Two"),
    );
    let db = Db::new(&data);
    assert_eq!(ids(&db, "o"), ["g::one", "g::two"]);
    assert_eq!(db.profiles("bad::json"), None);
    assert!(ids(&db, "bad").is_empty());
    assert!(db.profiles("g::two").is_some());
}

#[test]
fn the_header_gives_the_snapshot() {
    assert_eq!(
        header("# 2026-12-22, 5c4cf9e2, 6229 models, 12444 profiles"),
        Snapshot {
            date: "2026-12-22".into(),
            models: 6229,
            profiles: 12444,
        }
    );
    assert_eq!(header("not a header"), Snapshot::default());
}

#[test]
fn the_import_keeps_what_the_equalizer_can_play_and_counts_the_rest() {
    let (text, report) = sample();
    assert_eq!(
        report,
        Report {
            models: 3,
            profiles: 4,
            low_pass: 1,
            unusable: 5,
            duplicates: 1,
            no_product: 1,
            no_vendor: 1,
            zero_bands: 1,
        }
    );
    assert_eq!(
        text,
        "# 2026-01-02, abc, 3 models, 4 profiles\n\
         acme::one\tAcme\tAcme One\tin_ear\t[[\"oratory1990_harman_target\",\"oratory1990\",\"Harman Target\",\"https://example.org/a.pdf\",[[1,105,-2,0.7],[0,100,1,1]]],[\"autoeq_zero\",\"AutoEQ\",\"Measured by crinacle\",null,[[0,8.5,2.5,0.5],[2,10000,-1.5,0.7]]]]\n\
         acme::two\tAcme\tTwo Pro\tover_the_ear\t[[\"oratory1990_usound_target\",\"oratory1990\",\"USound Target\",null,[[0,1000,3,1]]]]\n\
         zed::z1\tZed Audio\tZ1\tin_ear\t[[\"autoeq_crinacle\",\"AutoEQ\",\"Measured by crinacle\",null,[[0,3000,-4,2]]]]\n"
    );
    // The same source gives the same bytes.
    assert_eq!(sample().0, text);
    // And what is written reads back.
    let db = Db::new(&text);
    assert_eq!(db.snapshot.models, 3);
    assert_eq!(db.profiles("zed::z1").unwrap()[0].link, None);
    assert_eq!(db.profiles("acme::one").unwrap().len(), 2);
}

#[test]
fn the_import_refuses_a_cut_off_or_empty_source() {
    let cut = &SAMPLE[..SAMPLE.len() - 30];
    let error = build(cut, "d", "s").unwrap_err();
    assert!(error.starts_with("line 20:"), "{error}");
    assert!(build("", "d", "s").is_err());
    // Vendors and products without a single usable profile.
    let no_eq: String = SAMPLE.lines().take(6).map(|l| format!("{l}\n")).collect();
    assert!(build(&no_eq, "d", "s").is_err());
}

#[test]
fn a_profile_with_too_many_bands_or_a_number_missing_is_not_kept() {
    let base: String = SAMPLE.lines().take(6).map(|l| format!("{l}\n")).collect();
    let eq = |slug: &str, bands: &str| {
        format!(
            "{{\"type\":\"eq\",\"id\":\"acme:one::{slug}\",\"data\":{{\"author\":\"A\",\"details\":\"{slug}\",\
             \"parameters\":{{\"bands\":[{bands}]}},\"product_id\":\"acme::one\"}}}}\n"
        )
    };
    let band =
        |f: u32| format!("{{\"type\":\"peak_dip\",\"frequency\":{f},\"gain_db\":1,\"q\":1}}");
    let many = |n: u32| (1..=n).map(|i| band(i * 100)).collect::<Vec<_>>().join(",");
    let source = [
        base.clone(),
        eq("twenty", &many(20)),
        eq("twentyone", &many(21)),
        eq("nofreq", r#"{"type":"peak_dip","gain_db":1,"q":1}"#),
        eq(
            "textgain",
            r#"{"type":"peak_dip","frequency":100,"gain_db":"1","q":1}"#,
        ),
        eq("lowhz", &band(4)),
        eq("highhz", &band(22_001)),
    ]
    .concat();
    let (text, report) = build(&source, "d", "s").unwrap();
    assert_eq!((report.profiles, report.unusable), (1, 5));
    assert!(text.contains("\"twenty\""));
}

// The bundled file itself.

#[test]
fn every_line_of_the_bundled_data_parses_and_matches_the_header() {
    let mut lines = DATA.lines();
    let head = header(lines.next().unwrap());
    assert!(
        head.date.len() == 10 && head.models > 5_000 && head.profiles > 10_000,
        "{head:?}"
    );
    assert_eq!(snapshot(), head);
    let (mut models, mut count, mut last) = (0, 0, "");
    for line in lines {
        let e = Entry::new(line).unwrap_or_else(|| panic!("{line}"));
        assert!(e.id > last, "not sorted: {} after {last}", e.id);
        last = e.id;
        assert!(!e.vendor.is_empty() && !e.name.is_empty(), "{}", e.id);
        let list = parse_profiles(e.profiles).unwrap_or_else(|| panic!("{}", e.id));
        assert!(!list.is_empty(), "{}", e.id);
        for p in &list {
            assert!(!p.author.is_empty() && !p.id.is_empty(), "{}", e.id);
            assert!(
                p.link.as_deref().is_none_or(|l| l.starts_with("https://")),
                "{}",
                e.id
            );
            assert!((1..=20).contains(&p.bands.len()), "{}", e.id);
            for b in &p.bands {
                assert!(
                    b.kind <= 2
                        && (5.0..=22_000.0).contains(&b.hz)
                        && (-24.0..=24.0).contains(&b.gain_db)
                        && b.gain_db != 0.0
                        && (0.1..=20.0).contains(&b.q),
                    "{}: {b:?}",
                    e.id
                );
            }
        }
        models += 1;
        count += list.len() as u32;
    }
    assert_eq!((models, count), (head.models, head.profiles));
}

#[test]
fn the_bundled_data_stays_small() {
    assert!(DATA.len() < 4 * 1024 * 1024, "{}", DATA.len());
}

#[test]
fn the_owners_headphones_are_in_the_bundled_data() {
    let found = search("zero red", 50);
    let red = found.iter().find(|m| m.id == "truthear::zero_red").unwrap();
    assert_eq!(found[0].id, red.id);
    assert_eq!(profiles(&red.id).unwrap()[0].author, "oratory1990");
    assert!(!search("fiio ft1", 5).is_empty());
}

/// Release only: `cargo test --release -p mixtape-headphones -- --ignored`.
#[test]
#[ignore = "timing"]
fn search_answers_in_under_50_ms() {
    // The first one also reads the file.
    for query in [
        "zero red",
        "HD600",
        "a",
        "sennheiser",
        "e 1",
        &"q".repeat(1_000),
    ] {
        let start = std::time::Instant::now();
        let n = search(query, 50).len();
        let took = start.elapsed();
        println!("{query:.20}: {n} in {took:?}");
        assert!(took.as_millis() < 50, "{query:.20}: {took:?}");
    }
}
