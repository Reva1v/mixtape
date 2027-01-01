use super::Correction::{JumpTo, MarkUnsynced, Nothing};
use super::*;
use mixtape_core::TrackId;

/// Guest time equals common time (offset 0) and the plan is position = time.
fn plan() -> Plan {
    Plan {
        epoch: 1,
        revision: 1,
        item: 1,
        track: TrackId::new("abc"),
        anchor_pos_ms: 0,
        anchor_at: 0,
        playing: true,
    }
}

/// A player that is `diff` ms off, stepped at `now`.
fn step(f: &mut Follow, now: u64, diff: i64) -> Correction {
    f.step(now, Some(now.saturating_add_signed(diff)), &plan(), 0)
}

/// Past the first check with no difference, at time `from + 1000`.
fn settled(from: u64) -> Follow {
    let mut f = Follow::new();
    assert_eq!(step(&mut f, from, 0), Nothing);
    assert_eq!(step(&mut f, from + SETTLE_MS, 0), Nothing);
    f
}

/// Feeds the same difference once a second, `n` times after `from`; returns what was answered
/// other than `Nothing`, with the times.
fn feed(f: &mut Follow, from: u64, diff: i64, n: u64) -> Vec<(u64, Correction)> {
    (1..=n)
        .map(|i| (from + i * 1_000, step(f, from + i * 1_000, diff)))
        .filter(|(_, c)| *c != Nothing)
        .collect()
}

#[test]
fn start_gives_the_current_position_plus_the_delay() {
    let mut f = Follow::new();
    assert_eq!(f.start(5_000, &plan(), 250), 5_250);
    assert_eq!(f.start(5_000, &plan(), -6_000), 0, "before the anchor");
    let paused = Plan {
        playing: false,
        anchor_pos_ms: 42,
        ..plan()
    };
    assert_eq!(f.start(5_000, &paused, 0), 42);
}

#[test]
fn the_first_check_waits_a_second_and_jumps_only_above_1500() {
    for (diff, expected) in [
        (1_500, Nothing),
        (-1_500, Nothing),
        (1_501, JumpTo(11_000)),
        (-1_501, JumpTo(11_000)),
        (0, Nothing),
    ] {
        let mut f = Follow::new();
        assert_eq!(step(&mut f, 10_000, diff), Nothing);
        assert_eq!(
            step(&mut f, 10_000 + SETTLE_MS - 1, diff),
            Nothing,
            "{diff}: too early"
        );
        assert_eq!(step(&mut f, 11_000, diff), expected, "{diff}");
    }
}

#[test]
fn a_guest_whose_offset_is_not_zero_is_compared_in_common_time() {
    let mut f = Follow::new();
    // Common time is 7 s ahead of the guest's: position 8000 at guest time 1000 is exact.
    assert_eq!(f.step(1_000, Some(8_000), &plan(), 7_000), Nothing);
    assert_eq!(f.step(2_000, Some(9_000), &plan(), 7_000), Nothing);
    assert_eq!(f.difference_ms(), Some(0));
}

#[test]
fn later_the_median_jumps_only_above_1500() {
    for diff in [1_500, -1_500, 251, 0] {
        let mut f = settled(20_000);
        assert_eq!(feed(&mut f, 21_000, diff, 60), [], "{diff}");
    }
    for diff in [1_501, -1_501] {
        let mut f = settled(20_000);
        let answers = feed(&mut f, 21_000, diff, 5);
        // The window needs five and holds the settle check too: the fourth later sample.
        assert_eq!(answers, [(25_000, JumpTo(25_000))], "{diff}");
    }
}

#[test]
fn two_bad_samples_of_five_do_not_move_the_median() {
    let mut f = settled(0);
    for (i, diff) in [900, 900, 0, 0, 0, 900, 900, 0, 0, 0, 900, 900]
        .into_iter()
        .enumerate()
    {
        assert_eq!(step(&mut f, 2_000 + i as u64 * 1_000, diff), Nothing, "{i}");
    }
}

#[test]
fn samples_are_taken_once_a_second() {
    let mut f = settled(0);
    for t in (1_100..2_000).step_by(100) {
        assert_eq!(step(&mut f, t, 900), Nothing);
    }
    assert_eq!(
        f.difference_ms(),
        Some(0),
        "nothing sampled inside the second"
    );
}

#[test]
fn a_correction_waits_ten_seconds_after_the_last_jump() {
    let mut f = Follow::new();
    step(&mut f, 0, 1_600);
    assert_eq!(step(&mut f, 1_000, 1_600), JumpTo(1_000));
    // The jump helps: the check learns nothing bad.
    assert_eq!(step(&mut f, 1_100, 0), Nothing);
    assert_eq!(step(&mut f, 2_100, 0), Nothing);
    // Off again at once: the median is ready by 6100, the jump only 10 s after the first one.
    let first = feed(&mut f, 2_100, 1_700, 12).into_iter().next();
    assert_eq!(first, Some((11_100, JumpTo(11_100))));
}

#[test]
fn three_failed_corrections_mark_unsynced_and_stop() {
    let mut f = Follow::new();
    // Always 1600 ms behind, whatever is done.
    let mut answers = Vec::new();
    for t in (0..600_000).step_by(1_000) {
        let c = step(&mut f, t, -1_600);
        if c != Nothing {
            answers.push(c);
        }
    }
    let jumps = answers.iter().filter(|c| matches!(c, JumpTo(_))).count();
    assert_eq!(jumps, usize::from(MAX_FAILED), "{answers:?}");
    assert_eq!(answers.last(), Some(&MarkUnsynced));
    assert_eq!(answers.len(), 4);
    assert!(f.is_unsynced());
}

#[test]
fn being_in_sync_again_clears_the_mark() {
    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -1_600);
    }
    assert!(f.is_unsynced());
    assert_eq!(feed(&mut f, 100_000, -1_501, 10), [], "still not near enough");
    assert!(f.is_unsynced());
    assert_eq!(feed(&mut f, 110_000, -1_500, 5), []);
    assert!(!f.is_unsynced());
}

#[test]
fn reset_allows_corrections_again() {
    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -1_600);
    }
    f.reset();
    assert!(!f.is_unsynced());
    assert_eq!(step(&mut f, 101_000, -1_600), Nothing);
    assert!(matches!(step(&mut f, 102_000, -1_600), JumpTo(_)));
}

#[test]
fn an_unsynced_guest_still_follows_a_seek() {
    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -1_600);
    }
    let seek = Plan {
        revision: 2,
        anchor_pos_ms: 500_000,
        anchor_at: 100_000,
        ..plan()
    };
    assert!(matches!(f.step(100_000, Some(99_400), &seek, 0), JumpTo(p) if p >= 500_000));
}

#[test]
fn a_seek_is_followed_at_once_and_a_small_move_is_not() {
    for (moved, jumps) in [
        (1_501i64, true),
        (-1_501, true),
        (1_500, false),
        (-1_500, false),
        (0, false),
    ] {
        let mut f = settled(100_000);
        let new = Plan {
            revision: 2,
            anchor_pos_ms: 102_000u64.saturating_add_signed(moved),
            anchor_at: 102_000,
            ..plan()
        };
        let c = f.step(102_000, Some(102_000), &new, 0);
        let expected = if jumps {
            JumpTo(102_000u64.saturating_add_signed(moved))
        } else {
            Nothing
        };
        assert_eq!(c, expected, "{moved}");
    }
}

#[test]
fn a_seek_moves_a_guest_who_is_silent_just_now() {
    let mut f = settled(100_000);
    let seek = Plan {
        revision: 2,
        anchor_pos_ms: 500_000,
        anchor_at: 102_000,
        ..plan()
    };
    assert_eq!(f.step(102_000, None, &seek, 0), JumpTo(500_000));
    // Also right after another jump.
    let back = Plan {
        revision: 3,
        anchor_pos_ms: 7_000,
        anchor_at: 102_500,
        ..plan()
    };
    assert_eq!(f.step(102_500, None, &back, 0), JumpTo(7_000));
}

#[test]
fn a_new_revision_that_does_not_move_anything_changes_nothing() {
    let mut f = settled(0);
    feed(&mut f, 1_000, 100, 5);
    let edited = Plan {
        revision: 9,
        anchor_pos_ms: 6_100,
        anchor_at: 6_100,
        ..plan()
    };
    assert_eq!(f.step(6_100, Some(6_200), &edited, 0), Nothing);
    assert_eq!(f.difference_ms(), Some(100), "the window was kept");
}

#[test]
fn pause_places_the_guest_once() {
    let paused = Plan {
        revision: 2,
        playing: false,
        anchor_pos_ms: 5_000,
        anchor_at: 5_000,
        ..plan()
    };
    let mut f = settled(0);
    assert_eq!(f.step(5_000, Some(5_600), &paused, 0), JumpTo(5_000));
    for t in [5_100, 9_000, 60_000] {
        assert_eq!(f.step(t, Some(5_600), &paused, 0), Nothing, "not again");
    }
    let mut f = settled(0);
    assert_eq!(
        f.step(5_000, Some(5_250), &paused, 0),
        Nothing,
        "close enough"
    );
    let mut f = settled(0);
    assert_eq!(f.step(5_000, None, &paused, 0), Nothing);
    assert_eq!(
        f.step(5_100, Some(100), &paused, 0),
        JumpTo(5_000),
        "once it can be measured"
    );
}

#[test]
fn resume_in_the_right_place_needs_no_jump() {
    let paused = Plan {
        revision: 2,
        playing: false,
        anchor_pos_ms: 5_000,
        anchor_at: 5_000,
        ..plan()
    };
    let resumed = Plan {
        revision: 3,
        anchor_pos_ms: 5_000,
        anchor_at: 20_000,
        ..plan()
    };
    let mut f = settled(0);
    f.step(5_000, Some(5_000), &paused, 0);
    assert_eq!(f.step(20_100, Some(5_000), &resumed, 0), Nothing);
    assert_eq!(f.step(21_100, Some(6_000), &resumed, 0), Nothing);
    assert_eq!(f.difference_ms(), Some(-100));
    // Resumed somewhere else: at once.
    let mut f = settled(0);
    f.step(5_000, Some(5_000), &paused, 0);
    assert_eq!(f.step(20_100, Some(9_000), &resumed, 0), JumpTo(5_100));
}

#[test]
fn only_what_a_nudge_cannot_take_back_is_a_jump_at_the_track_border() {
    let next = Plan {
        item: 2,
        revision: 2,
        anchor_pos_ms: 0,
        anchor_at: 10_000,
        ..plan()
    };
    for (diff, jumps) in [
        (1_501, true),
        (-1_501, true),
        (1_500, false),
        (-1_500, false),
        (0, false),
    ] {
        // Heard when the plan arrives.
        let mut f = settled(0);
        let measured = 2_000u64.saturating_add_signed(diff);
        let c = f.step(12_000, Some(measured), &next, 0);
        assert_eq!(c, if jumps { JumpTo(2_000) } else { Nothing }, "{diff}");
        // Not heard yet: the last known difference counts.
        let mut f = settled(0);
        feed(&mut f, 1_000, diff, 3);
        let c = f.step(12_000, None, &next, 0);
        assert_eq!(
            c,
            if jumps { JumpTo(2_000) } else { Nothing },
            "{diff} silent"
        );
    }
}

#[test]
fn a_border_does_not_wait_for_the_spacing_and_an_unsynced_guest_is_left_alone() {
    let next = Plan {
        item: 2,
        revision: 2,
        anchor_pos_ms: 0,
        anchor_at: 2_000,
        ..plan()
    };
    let mut f = Follow::new();
    step(&mut f, 0, 1_600);
    assert!(matches!(step(&mut f, 1_000, 1_600), JumpTo(_)));
    assert!(matches!(f.step(2_100, Some(1_700), &next, 0), JumpTo(_)));

    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -1_600);
    }
    let next = Plan {
        item: 2,
        revision: 2,
        anchor_pos_ms: 0,
        anchor_at: 100_000,
        ..plan()
    };
    assert_eq!(f.step(101_600, Some(0), &next, 0), Nothing);
}

#[test]
fn a_stall_is_fixed_once_it_is_over() {
    let mut f = settled(0);
    for t in [2_000, 3_000, 30_000] {
        assert_eq!(f.step(t, None, &plan(), 0), Nothing);
    }
    assert_eq!(
        step(&mut f, 31_000, -1_900),
        Nothing,
        "playback must settle first"
    );
    assert_eq!(step(&mut f, 32_000, -1_900), JumpTo(32_000));
}

#[test]
fn a_stuttering_player_does_not_jump_more_than_every_ten_seconds() {
    let mut f = settled(0);
    let mut jumps = Vec::new();
    // Heard for 1.5 s, silent for 0.5 s, always late.
    for t in (2_000u64..62_000).step_by(100) {
        let heard = (t % 2_000 < 1_500).then(|| t - 1_900);
        if matches!(f.step(t, heard, &plan(), 0), JumpTo(_)) {
            jumps.push(t);
        }
    }
    assert!(
        jumps.windows(2).all(|w| w[1] - w[0] >= JUMP_SPACING_MS),
        "{jumps:?}"
    );
    assert!(jumps.len() <= 6, "{jumps:?}");
}

#[test]
fn the_start_delay_is_learned() {
    let mut f = Follow::new();
    // The player takes 600 ms: asked for position p at time t, it plays p from t + 600.
    let target = f.start(0, &plan(), 0);
    assert_eq!(target, 0);
    assert_eq!(f.step(600, Some(0), &plan(), 0), Nothing);
    assert_eq!(f.step(1_600, Some(1_000), &plan(), 0), Nothing);
    assert_eq!(f.start_delay_ms(), 600);
    assert_eq!(
        f.start(10_000, &plan(), 0),
        10_600,
        "the next load allows for it"
    );
    // This time 200 ms: the usual delay moves half of the way.
    assert_eq!(f.step(10_200, Some(10_600), &plan(), 0), Nothing);
    f.step(11_200, Some(11_600), &plan(), 0);
    assert_eq!(f.start_delay_ms(), 400);
}

#[test]
fn the_jump_delay_is_learned_apart_from_the_load_delay() {
    let mut f = Follow::new();
    step(&mut f, 10_000, -1_700);
    assert_eq!(step(&mut f, 11_000, -1_700), JumpTo(11_000));
    // The jump took 300 ms.
    step(&mut f, 11_300, -300);
    assert_eq!(
        step(&mut f, 12_300, -300),
        Nothing,
        "near enough, the rest is a nudge"
    );
    assert_eq!((f.jump_delay_ms(), f.start_delay_ms()), (300, 0));
}

#[test]
fn absurd_delays_are_not_learned() {
    let mut f = Follow::new();
    f.start(100_000, &plan(), 0);
    f.step(100_000, Some(10), &plan(), 0);
    f.step(101_000, Some(1_010), &plan(), 0);
    assert_eq!(f.start_delay_ms(), 0);
    // A player ahead of the plan never makes the delay negative.
    f.start(200_000, &plan(), 0);
    f.step(200_000, Some(201_000), &plan(), 0);
    f.step(201_000, Some(202_000), &plan(), 0);
    assert_eq!(f.start_delay_ms(), 0);
}

#[test]
fn extreme_numbers_do_not_overflow() {
    let wild = Plan {
        anchor_pos_ms: u64::MAX,
        anchor_at: u64::MAX,
        ..plan()
    };
    let mut f = Follow::new();
    f.start(u64::MAX, &wild, i64::MAX);
    for (now, measured, offset) in [
        (0, 0, i64::MIN),
        (u64::MAX, u64::MAX, i64::MAX),
        (0, u64::MAX, 0),
        (u64::MAX, 0, i64::MIN),
    ] {
        for _ in 0..3 {
            f.step(now, Some(measured), &wild, offset);
            f.step(now, Some(measured), &plan(), offset);
            f.step(now, None, &wild, offset);
        }
    }
}

#[test]
fn the_spacing_ends_exactly_at_ten_seconds() {
    let mut f = Follow::new();
    step(&mut f, 0, 1_600);
    assert!(matches!(step(&mut f, 1_000, 1_600), JumpTo(_)));
    assert!(!f.may_jump(1_000 + JUMP_SPACING_MS - 1));
    assert!(f.may_jump(1_000 + JUMP_SPACING_MS));
}

#[test]
fn a_delay_of_five_seconds_is_learned_and_a_longer_one_is_not() {
    for (late, learned) in [(5_000, 5_000), (5_001, 0)] {
        let mut f = Follow::new();
        f.start(0, &plan(), 0);
        step(&mut f, 10_000, -late);
        step(&mut f, 11_000, -late);
        assert_eq!(f.start_delay_ms(), learned, "{late}");
    }
}

#[test]
fn a_jump_that_waited_for_the_network_teaches_nothing() {
    for (late, learned) in [(500, 500), (501, 0), (4_000, 0)] {
        let mut f = settled(0);
        let mut p = plan();
        p.anchor_pos_ms += 60_000;
        p.revision += 1;
        assert!(matches!(f.step(20_000, Some(1), &p, 0), Correction::JumpTo(_)));
        let at = |now: u64| Some(p.position(now) - late);
        f.step(25_000, at(25_000), &p, 0);
        f.step(26_000, at(26_000), &p, 0);
        assert_eq!(f.jump_delay_ms(), learned, "{late} ms late");
    }
}

#[test]
fn corrections_in_one_track_come_ever_less_often() {
    let mut f = settled(0);
    let mut jumps = Vec::new();
    // Every jump helps for a while, then he runs dry again.
    let mut good = 0;
    for now in (2_000..200_000).step_by(500) {
        let diff = if now < good { 0 } else { -1_900 };
        if matches!(step(&mut f, now, diff), Correction::JumpTo(_)) {
            jumps.push(now);
            good = now + 7_000;
        }
    }
    let spaces: Vec<u64> = jumps.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(spaces.len() >= 3, "{jumps:?}");
    for (i, s) in spaces.iter().enumerate() {
        assert!(*s >= JUMP_SPACING_MS << i.min(4), "{jumps:?}");
    }
}

#[test]
fn a_small_difference_changes_the_speed_and_a_hair_does_not() {
    for (diff, speed) in [
        (80, 1.0),
        (-80, 1.0),
        (90, 0.994),
        (-90, 1.006),
        (150, 0.99),
        (-1_500, 1.01),
        (1_500, 0.99),
        (0, 1.0),
    ] {
        let mut f = Follow::new();
        step(&mut f, 0, diff);
        assert_eq!(f.speed(), 1.0, "{diff}: not before it is measured");
        step(&mut f, SETTLE_MS, diff);
        assert!((f.speed() - speed).abs() < 1e-5, "{diff}: {}", f.speed());
    }
}

#[test]
fn a_nudge_ends_at_30_and_not_at_80() {
    let mut f = Follow::new();
    step(&mut f, 0, -300);
    step(&mut f, 1_000, -300);
    assert!(f.speed() > 1.0);
    feed(&mut f, 1_000, -60, 6);
    assert!(f.speed() > 1.0, "begun, it goes on below where it began");
    feed(&mut f, 7_000, -30, 6);
    assert_eq!(f.speed(), 1.0);
    feed(&mut f, 13_000, -70, 6);
    assert_eq!(f.speed(), 1.0, "and does not flutter");
}

#[test]
fn silence_a_pause_a_seek_and_a_new_load_end_the_nudge() {
    let nudged = || {
        let mut f = Follow::new();
        step(&mut f, 0, -900);
        step(&mut f, 1_000, -900);
        assert!(f.speed() > 1.0);
        f
    };
    let mut f = nudged();
    f.step(2_000, None, &plan(), 0);
    assert_eq!(f.speed(), 1.0);
    let paused = Plan { playing: false, revision: 2, anchor_pos_ms: 2_000, anchor_at: 2_000, ..plan() };
    let mut f = nudged();
    f.step(2_000, Some(1_100), &paused, 0);
    assert_eq!(f.speed(), 1.0);
    let seek = Plan { revision: 2, anchor_pos_ms: 90_000, anchor_at: 2_000, ..plan() };
    let mut f = nudged();
    assert!(matches!(f.step(2_000, Some(1_100), &seek, 0), JumpTo(_)));
    assert_eq!(f.speed(), 1.0);
    let mut f = nudged();
    f.start(2_000, &plan(), 0);
    assert_eq!(f.speed(), 1.0);
}

/// As a video bears it: no change of pitch is listened for, and a jump costs seconds of loading.
const LOOSE: Tuning = Tuning {
    nudge_up_to_ms: 3_000,
    max_nudge: 0.05,
    nudge_over_ms: 30_000.0,
    max_jump_delay_ms: 1_500,
};

#[test]
fn without_a_word_the_rules_are_those_of_music() {
    assert_eq!(Tuning::default(), Tuning::MUSIC);
    assert_eq!(Follow::new().tuning, Tuning::MUSIC);
    assert_eq!(Follow::with(LOOSE).tuning, LOOSE);
}

#[test]
fn looser_rules_take_back_more_by_speed_before_they_jump() {
    for (diff, jumps) in [(2_900, false), (-2_900, false), (3_100, true), (-3_100, true)] {
        let mut f = Follow::with(LOOSE);
        step(&mut f, 10_000, diff);
        let answer = step(&mut f, 11_000, diff);
        assert_eq!(answer, if jumps { JumpTo(11_000) } else { Nothing }, "{diff}");
        if !jumps {
            let by = if diff > 0 { 0.95 } else { 1.05 };
            assert!((f.speed() - by).abs() < 1e-4, "{diff}: {}", f.speed());
        }
    }
}

#[test]
fn a_slow_jump_is_learned_up_to_its_own_limit() {
    for (tuning, learned) in [(Tuning::MUSIC, 0), (LOOSE, 1_200)] {
        let mut f = Follow::with(tuning);
        f.resume(10_000, &plan(), 0);
        // Asked to play from the right place, heard 1.2 s later than that.
        step(&mut f, 12_000, -1_200);
        step(&mut f, 13_000, -1_200);
        assert_eq!(f.jump_delay_ms(), learned);
    }
}

#[test]
fn a_guest_with_loose_rules_comes_to_rest_without_swinging() {
    for start in [2_900.0, -2_900.0] {
        let mut f = Follow::with(LOOSE);
        let (mut ahead, mut crossed) = (start, 0.0f64);
        for t in (10_000..310_000u64).step_by(100) {
            let heard = (t as f64 + ahead).round() as u64;
            assert_eq!(f.step(t, Some(heard), &plan(), 0), Nothing, "{t}");
            ahead += 100.0 * (f64::from(f.speed()) - 1.0);
            crossed = crossed.max(-ahead * f64::signum(start));
        }
        assert!(ahead.abs() <= NUDGE_ON_MS as f64, "still {ahead} ms away");
        assert!(crossed <= NUDGE_ON_MS as f64, "swung {crossed} ms past");
        assert_eq!(f.speed(), 1.0);
    }
}
