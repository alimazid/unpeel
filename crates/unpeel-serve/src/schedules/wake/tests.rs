//! The sleep-gap rule, from two clocks read at consecutive ticks.

use super::*;

const SECOND_NS: u64 = 1_000_000_000;
/// 2026-11-19 17:06:29 UTC, give or take.
const WALL: u64 = 1_795_626_389_000;
const AWAKE: u64 = 5_000 * SECOND_NS;

fn at(wall_ms: u64, awake_ns: u64) -> ClockReading {
    ClockReading { wall_ms, awake_ns }
}

#[test]
fn a_normal_one_second_tick_is_awake() {
    assert!(!slept(at(WALL, AWAKE), at(WALL + 1_000, AWAKE + SECOND_NS)));
}

#[test]
fn a_late_tick_moves_both_clocks_and_is_no_sleep() {
    for late_s in [45, 10 * 60] {
        let later = at(WALL + late_s * 1_000, AWAKE + late_s * SECOND_NS);
        assert!(!slept(at(WALL, AWAKE), later), "{late_s} s late");
    }
}

#[test]
fn a_wall_clock_ahead_of_the_awake_clock_is_a_sleep() {
    let woke = at(WALL + 15 * 60_000, AWAKE + 2 * SECOND_NS);
    assert!(slept(at(WALL, AWAKE), woke));
}

#[test]
fn a_gap_within_the_tolerance_is_no_sleep() {
    let jitter = at(WALL + 1_000 + SLEEP_TOLERANCE_MS, AWAKE + SECOND_NS);
    assert!(!slept(at(WALL, AWAKE), jitter));
    let past = at(WALL + 1_001 + SLEEP_TOLERANCE_MS, AWAKE + SECOND_NS);
    assert!(slept(at(WALL, AWAKE), past));
}

#[test]
fn a_wall_clock_set_backwards_is_no_sleep() {
    let set_back = at(WALL - 3_600_000, AWAKE + SECOND_NS);
    assert!(!slept(at(WALL, AWAKE), set_back));
}

#[test]
fn the_first_tick_after_the_host_starts_is_awake() {
    let mut gate = WakeGate::default();
    gate.observe(at(WALL, AWAKE));
    assert_eq!(gate.awake_since_ms(), None, "a Host start is not a wake");
    gate.observe(at(WALL + 1_000, AWAKE + SECOND_NS));
    assert_eq!(gate.awake_since_ms(), None);
}

#[test]
fn a_sleep_resets_awake_since_to_the_tick_after_it_until_the_next() {
    let mut gate = WakeGate::default();
    gate.observe(at(WALL, AWAKE));
    let woke = WALL + 15 * 60_000;
    gate.observe(at(woke, AWAKE + 2 * SECOND_NS));
    assert_eq!(gate.awake_since_ms(), Some(woke));
    gate.observe(at(woke + 1_000, AWAKE + 3 * SECOND_NS));
    assert_eq!(gate.awake_since_ms(), Some(woke), "awake since the wake");
    let again = woke + 30 * 60_000;
    gate.observe(at(again, AWAKE + 4 * SECOND_NS));
    assert_eq!(gate.awake_since_ms(), Some(again));
}

#[test]
fn the_named_clock_reads_and_moves_forward() {
    let first = ClockReading::now().expect("the awake clock reads");
    let second = ClockReading::now().expect("the awake clock reads");
    assert!(second.awake_ns >= first.awake_ns);
    assert!(!slept(first, second));
}

#[test]
fn only_a_test_host_may_shorten_the_awake_minute() {
    assert_eq!(ms_override(None, Some("2000"), AWAKE_MS), AWAKE_MS);
    assert_eq!(ms_override(Some("1"), Some("2000"), AWAKE_MS), 2_000);
    assert_eq!(ms_override(Some("1"), Some("soon"), AWAKE_MS), AWAKE_MS);
}
