//! Retries (ADR 0017). An agent Run whose program reports `error` for the
//! turn after its instructions ends `failed`, and its occurrence gets
//! another attempt: a new Run of the same occurrence in a new Session,
//! whose line names the Run it retries and its attempt number.
//!
//! A pending Retry is derived from the Run log alone (the failed line's
//! `retry_pending`), so it survives a Host restart. It starts once the
//! failed attempt has been over for [`RETRY_SPACING_MS`] and the wake gate
//! is open (ADR 0016), while that attempt is still the task's latest Run
//! and the task is on: the next occurrence, or a Run now, goes ahead
//! instead, never both. A Once task switches itself off when it fires, so
//! it uses its attempts anyway. A clock restarted since the attempt failed
//! (Resume, a new Trigger) drops the Retry: an occurrence before the
//! restart never fires, so neither does its Retry. Error messages are never parsed: any
//! program-reported error is retried, at most [`MAX_ATTEMPTS`] attempts.
//! A Run now that fails this way gets no Retry.

use unpeel_core::schedules::{RunStatus, ScheduleRun};

use super::step::{TaskState, Timing};
use super::trigger::Trigger;
use super::wake;

/// How long after a failed attempt ended its Retry may start.
pub const RETRY_SPACING_MS: u64 = 5 * 60_000;
/// An occurrence's most attempts: the first and 2 Retries.
pub const MAX_ATTEMPTS: u32 = 3;
/// Test Hosts (`UNPEEL_TEST=1`) may shorten the spacing.
const SPACING_OVERRIDE_ENV: &str = "UNPEEL_SCHEDULE_RETRY_SPACING_MS";

/// The Retry spacing this Host uses.
pub fn retry_spacing_ms() -> u64 {
    wake::test_host_ms(SPACING_OVERRIDE_ENV, RETRY_SPACING_MS)
}

/// `failed`, an agent Run's final line on its program's error report with
/// `message`, saying whether its occurrence gets a Retry. Readers of the
/// Run history see that in its snippet; a Run now's line is left as is.
pub fn on_error_report(failed: ScheduleRun, message: &str) -> ScheduleRun {
    if failed.scheduled_for.is_none() {
        return failed;
    }
    let attempt = failed.attempt.unwrap_or(1);
    let pending = attempt < MAX_ATTEMPTS;
    let outlook = if pending {
        "Retry pending"
    } else {
        "No retry left"
    };
    ScheduleRun {
        retry_pending: pending,
        snippet: Some(format!(
            "{outlook} (attempt {attempt} of {MAX_ATTEMPTS} failed): {message}"
        )),
        ..failed
    }
}

/// A Retry about to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retry {
    pub retry_of: String,
    pub attempt: u32,
    pub scheduled_for: String,
}

/// The Retry `latest` is owed now, if any. `latest` is the task's latest
/// Run as this step leaves it, so a newer Run this step started or
/// recorded has already taken its place.
pub fn due(task: &TaskState, latest: &ScheduleRun, timing: &Timing, now_ms: u64) -> Option<Retry> {
    if latest.status != RunStatus::Failed || !latest.retry_pending {
        return None;
    }
    let scheduled_for = latest.scheduled_for.clone()?;
    let ended = latest.ended_at_ms?;
    let restarted = task
        .schedule
        .clock_reset_at_ms
        .is_some_and(|reset| reset >= ended);
    let once = Trigger::parse(&task.schedule.trigger).is_some_and(Trigger::is_once);
    let on = task.schedule.enabled || once;
    let spaced = now_ms >= ended.saturating_add(timing.retry_spacing_ms);
    (spaced && on && !restarted && timing.gate_open(now_ms)).then(|| Retry {
        retry_of: latest.run_id.clone(),
        attempt: latest.attempt.unwrap_or(1) + 1,
        scheduled_for,
    })
}

#[cfg(test)]
mod tests;
