//! The wake gate (ADR 0016): a scheduled Run starts only once the Host has
//! been awake for a minute in a row since its last sleep. On battery a
//! sleeping Mac dark-wakes for seconds at a time, and a Run started there
//! finds no network or freezes mid-turn when the Mac sleeps again.
//!
//! The Host notices a sleep from its own clocks: between two ticks, the
//! wall clock moving further than a clock that stops during sleep. A late
//! tick moves both by the same amount, so it is never a sleep, however
//! long the gap; nothing is measured against an expected tick interval.

use std::time::{SystemTime, UNIX_EPOCH};

/// How long the Host must have been awake before a scheduled Run starts.
pub const AWAKE_MS: u64 = 60_000;
/// How far the wall clock may get ahead of the awake clock between two
/// ticks before it counts as a sleep: clock jitter and a slow tick stay
/// well inside it.
pub const SLEEP_TOLERANCE_MS: u64 = 5_000;
/// Test Hosts (`UNPEEL_TEST=1`) may shorten the awake minute, like the
/// agent Run's `UNPEEL_AGENT_WORKING_TIMEOUT_MS`.
const AWAKE_OVERRIDE_ENV: &str = "UNPEEL_SCHEDULE_AWAKE_MS";

/// The awake minute this Host uses.
pub fn awake_ms() -> u64 {
    test_host_ms(AWAKE_OVERRIDE_ENV, AWAKE_MS)
}

/// `default`, or a test Host's override from `env`.
pub(super) fn test_host_ms(env: &str, default: u64) -> u64 {
    ms_override(
        std::env::var("UNPEEL_TEST").ok().as_deref(),
        std::env::var(env).ok().as_deref(),
        default,
    )
}

fn ms_override(test_host: Option<&str>, override_ms: Option<&str>, default: u64) -> u64 {
    override_ms
        .filter(|_| test_host == Some("1"))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

/// Both clocks, read at one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockReading {
    /// Wall-clock ms since the Unix epoch.
    pub wall_ms: u64,
    /// The awake clock, in ns: it stops while the machine sleeps.
    pub awake_ns: u64,
}

/// `CLOCK_UPTIME_RAW` on macOS and `CLOCK_MONOTONIC` on Linux: both stop
/// counting while the machine sleeps or suspends (`CLOCK_BOOTTIME` and
/// macOS's `CLOCK_MONOTONIC` would not). They are what `std::time::Instant`
/// reads today, but std promises nothing about `Instant` across a suspend,
/// so the gate names its clock instead of relying on `Instant`.
#[cfg(target_os = "macos")]
const AWAKE_CLOCK: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
#[cfg(not(target_os = "macos"))]
const AWAKE_CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;

impl ClockReading {
    /// Both clocks now; `None` when either will not read.
    pub fn now() -> Option<Self> {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `time` is a valid, writable timespec, and `AWAKE_CLOCK`
        // is a clock id this platform defines.
        if unsafe { libc::clock_gettime(AWAKE_CLOCK, &mut time) } != 0 {
            return None;
        }
        let seconds = u64::try_from(time.tv_sec).ok()?;
        let nanos = u64::try_from(time.tv_nsec).ok()?;
        let wall = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            wall_ms: u64::try_from(wall.as_millis()).ok()?,
            awake_ns: seconds.checked_mul(1_000_000_000)?.checked_add(nanos)?,
        })
    }
}

/// Whether the machine slept between two ticks' readings: the wall clock
/// got ahead of the awake clock by more than [`SLEEP_TOLERANCE_MS`]. A
/// wall clock set backwards is no sleep. One the user sets forwards reads
/// as one, which is harmless: the gate holds Runs for a minute.
pub fn slept(before: ClockReading, after: ClockReading) -> bool {
    let wall_ms = after.wall_ms.saturating_sub(before.wall_ms);
    let awake_ms = after.awake_ns.saturating_sub(before.awake_ns) / 1_000_000;
    wall_ms > awake_ms.saturating_add(SLEEP_TOLERANCE_MS)
}

/// What the worker keeps across ticks: the last reading, and when the Host
/// last woke. A Host start is not a wake.
#[derive(Debug, Clone, Default)]
pub struct WakeGate {
    last: Option<ClockReading>,
    awake_since_ms: Option<u64>,
    unreadable: bool,
}

impl WakeGate {
    /// This tick's reading: a sleep since the last one makes this tick the
    /// start of the Host's time awake.
    pub fn observe(&mut self, reading: ClockReading) {
        if self.last.is_some_and(|last| slept(last, reading)) {
            self.awake_since_ms = Some(reading.wall_ms);
        }
        self.last = Some(reading);
        self.unreadable = false;
    }

    /// A tick whose clocks would not read changes nothing: the next good
    /// reading is compared with the last one. True the first time in a
    /// row, so the worker traces it once.
    pub fn missed_reading(&mut self) -> bool {
        !std::mem::replace(&mut self.unreadable, true)
    }

    /// When the Host last woke from a sleep; `None` since it started.
    pub fn awake_since_ms(&self) -> Option<u64> {
        self.awake_since_ms
    }
}

#[cfg(test)]
mod tests;
