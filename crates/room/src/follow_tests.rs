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
fn the_first_check_waits_a_second_and_jumps_only_above_250() {
    for (diff, expected) in [
        (250, Nothing),
        (-250, Nothing),
        (251, JumpTo(11_000)),
        (-251, JumpTo(11_000)),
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
fn later_the_median_jumps_only_above_400() {
    for diff in [400, -400, 251, 0] {
        let mut f = settled(20_000);
        assert_eq!(feed(&mut f, 21_000, diff, 60), [], "{diff}");
    }
    for diff in [401, -401] {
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
    step(&mut f, 0, 600);
    assert_eq!(step(&mut f, 1_000, 600), JumpTo(1_000));
    // The jump helps: the check learns nothing bad.
    assert_eq!(step(&mut f, 1_100, 0), Nothing);
    assert_eq!(step(&mut f, 2_100, 0), Nothing);
    // Off again at once: the median is ready by 6100, the jump only 10 s after the first one.
    let first = feed(&mut f, 2_100, 700, 12).into_iter().next();
    assert_eq!(first, Some((11_100, JumpTo(11_100))));
}

#[test]
fn three_failed_corrections_mark_unsynced_and_stop() {
    let mut f = Follow::new();
    // Always 600 ms behind, whatever is done.
    let mut answers = Vec::new();
    for t in (0..600_000).step_by(1_000) {
        let c = step(&mut f, t, -600);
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
        step(&mut f, t, -600);
    }
    assert!(f.is_unsynced());
    assert_eq!(feed(&mut f, 100_000, -260, 10), [], "still not within 250");
    assert!(f.is_unsynced());
    assert_eq!(feed(&mut f, 110_000, -250, 5), []);
    assert!(!f.is_unsynced());
}

#[test]
fn reset_allows_corrections_again() {
    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -600);
    }
    f.reset();
    assert!(!f.is_unsynced());
    assert_eq!(step(&mut f, 101_000, -600), Nothing);
    assert!(matches!(step(&mut f, 102_000, -600), JumpTo(_)));
}

#[test]
fn an_unsynced_guest_still_follows_a_seek() {
    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -600);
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
        (251i64, true),
        (-251, true),
        (250, false),
        (-250, false),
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
fn what_is_left_above_80_is_fixed_at_the_track_border() {
    let next = Plan {
        item: 2,
        revision: 2,
        anchor_pos_ms: 0,
        anchor_at: 10_000,
        ..plan()
    };
    for (diff, jumps) in [
        (81, true),
        (-81, true),
        (80, false),
        (-80, false),
        (0, false),
    ] {
        // Heard when the plan arrives.
        let mut f = settled(0);
        let measured = 100u64.saturating_add_signed(diff);
        let c = f.step(10_100, Some(measured), &next, 0);
        assert_eq!(c, if jumps { JumpTo(100) } else { Nothing }, "{diff}");
        // Not heard yet: the last known difference counts.
        let mut f = settled(0);
        feed(&mut f, 1_000, diff, 5);
        let c = f.step(10_100, None, &next, 0);
        assert_eq!(
            c,
            if jumps { JumpTo(100) } else { Nothing },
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
    step(&mut f, 0, 600);
    assert!(matches!(step(&mut f, 1_000, 600), JumpTo(_)));
    assert!(matches!(f.step(2_100, Some(700), &next, 0), JumpTo(_)));

    let mut f = Follow::new();
    for t in (0..100_000).step_by(1_000) {
        step(&mut f, t, -600);
    }
    let next = Plan {
        item: 2,
        revision: 2,
        anchor_pos_ms: 0,
        anchor_at: 100_000,
        ..plan()
    };
    assert_eq!(f.step(100_600, Some(0), &next, 0), Nothing);
}

#[test]
fn a_stall_is_fixed_once_it_is_over() {
    let mut f = settled(0);
    for t in [2_000, 3_000, 30_000] {
        assert_eq!(f.step(t, None, &plan(), 0), Nothing);
    }
    assert_eq!(
        step(&mut f, 31_000, -900),
        Nothing,
        "playback must settle first"
    );
    assert_eq!(step(&mut f, 32_000, -900), JumpTo(32_000));
}

#[test]
fn a_stuttering_player_does_not_jump_more_than_every_ten_seconds() {
    let mut f = settled(0);
    let mut jumps = Vec::new();
    // Heard for 1.5 s, silent for 0.5 s, always late.
    for t in (2_000u64..62_000).step_by(100) {
        let heard = (t % 2_000 < 1_500).then(|| t - 900);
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
    assert_eq!(f.step(1_600, Some(1_000), &plan(), 0), JumpTo(1_600));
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
    step(&mut f, 0, -700);
    assert_eq!(step(&mut f, 1_000, -700), JumpTo(1_000));
    // The jump took 300 ms.
    step(&mut f, 1_300, -300);
    assert_eq!(
        step(&mut f, 2_300, -300),
        Nothing,
        "first failure, no second jump at once"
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
    step(&mut f, 0, 600);
    assert!(matches!(step(&mut f, 1_000, 600), JumpTo(_)));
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
        let diff = if now < good { 0 } else { -900 };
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
