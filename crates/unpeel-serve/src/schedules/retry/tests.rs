//! Retries through the scheduler's step, with injected time: the failed
//! attempt's line, when its Retry starts, and when a newer Run drops it.

use super::*;
use crate::schedules::agent_run::{AgentActivity, AgentObservation, AgentStatus};
use crate::schedules::clock;
use crate::schedules::step::{
    step, Action, LaunchPlan, RunKind, RunObservation, TaskState, Timing,
};
use jiff::civil::date;
use jiff::tz::{self, TimeZone};
use jiff::Zoned;
use unpeel_core::schedules::{RunPhase, RunStatus, Schedule, ScheduleClock, ScheduleTrigger};

const API_ERROR: &str = "API Error: Can't reach the API server (ENOTFOUND)";

fn now(day: i8, hour: i8, minute: i8, second: i8) -> Zoned {
    date(2026, 11, day)
        .at(hour, minute, second, 0)
        .to_zoned(TimeZone::fixed(tz::offset(-5)))
        .unwrap()
}

fn ms(day: i8, hour: i8, minute: i8, second: i8) -> u64 {
    clock::epoch_ms(&now(day, hour, minute, second))
}

fn task(trigger: ScheduleTrigger, fired: &str) -> TaskState {
    TaskState {
        schedule: Schedule {
            id: "sch_brief".into(),
            name: "Briefing".into(),
            project_id: "p".into(),
            preset_id: "claude".into(),
            instructions: Some("run the briefing".into()),
            trigger,
            enabled: true,
            notify_when_done: true,
            created_at_ms: ms(1, 8, 0, 0),
            clock_reset_at_ms: None,
            check_command: None,
        },
        clock: ScheduleClock {
            last_occurrence: Some(fired.into()),
            ..ScheduleClock::default()
        },
        latest_run: None,
        observation: RunObservation::Idle,
        report: None,
        run_now: None,
        launch: Ok(LaunchPlan {
            project_id: "p".into(),
            preset_id: "claude".into(),
            command: "claude".into(),
            cwd: "/tmp".into(),
            worktree_path: None,
            worktree_branch: None,
            check_command: None,
            kind: RunKind::Agent {
                instructions: Some("run the briefing".into()),
            },
        }),
    }
}

fn daily(time: &str, fired: &str) -> TaskState {
    task(ScheduleTrigger::Daily { time: time.into() }, fired)
}

/// An agent Run of `occurrence`, working since it started at `started`.
fn working(occurrence: &str, started: u64, attempt: Option<u32>) -> ScheduleRun {
    ScheduleRun {
        run_id: "run_1".into(),
        scheduled_for: Some(occurrence.into()),
        started_at_ms: Some(started),
        ended_at_ms: None,
        status: RunStatus::Running,
        late: false,
        session_id: Some("session-1".into()),
        exit_code: None,
        reason: None,
        snippet: None,
        phase: Some(RunPhase::Working),
        prompted_at_ms: Some(started + 1_000),
        report: None,
        session_ended: false,
        retry_of: None,
        attempt,
        retry_pending: false,
        check_exit_code: None,
    }
}

/// Attempt `attempt` of `occurrence`, failed on an error report at `ended`.
fn failed(occurrence: &str, ended: u64, attempt: Option<u32>) -> ScheduleRun {
    let started = ended - 60_000;
    let pending = attempt.unwrap_or(1) < MAX_ATTEMPTS;
    ScheduleRun {
        status: RunStatus::Failed,
        ended_at_ms: Some(ended),
        reason: Some(API_ERROR.into()),
        retry_pending: pending,
        ..working(occurrence, started, attempt)
    }
}

fn agent(activity: AgentActivity) -> RunObservation {
    RunObservation::Agent(AgentObservation {
        delivery: None,
        activity,
        working_timeout_ms: 60_000,
        seen_working: false,
    })
}

/// The program reported `error` at `at`; the Session shows idle.
fn errored(at: u64) -> RunObservation {
    agent(AgentActivity {
        status: AgentStatus::Idle,
        working_at_ms: Some(at - 500),
        finished_at_ms: Some(at),
        program_reply: Some((API_ERROR.into(), at)),
        error_report: Some((API_ERROR.into(), at)),
        ..AgentActivity::default()
    })
}

/// A frozen agent: its last report said working.
fn still_working(at: u64) -> RunObservation {
    agent(AgentActivity {
        status: AgentStatus::Working,
        working_at_ms: Some(at),
        ..AgentActivity::default()
    })
}

fn with_latest(mut task: TaskState, run: ScheduleRun, observation: RunObservation) -> TaskState {
    task.latest_run = Some(run);
    task.observation = observation;
    task
}

fn step_at(task: &TaskState, at: &Zoned, woke: Option<u64>) -> Vec<Action> {
    let timing = Timing {
        awake_since_ms: woke,
        ..Timing::default()
    };
    step(std::slice::from_ref(task), at, &timing, &mut || {
        "run_new".into()
    })
}

fn started(actions: &[Action]) -> Vec<&ScheduleRun> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Start { run, .. } => Some(run),
            _ => None,
        })
        .collect()
}

fn recorded(actions: &[Action]) -> Vec<&ScheduleRun> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Record { run, .. } => Some(run),
            _ => None,
        })
        .collect()
}

// ── The failed attempt's line ──

#[test]
fn a_failed_attempt_with_a_retry_left_says_a_retry_is_pending() {
    for (attempt, n) in [(None, 1), (Some(2), 2)] {
        let run = working("2026-11-06T09:00", ms(6, 9, 0, 5), attempt);
        let task = with_latest(
            daily("09:00", "2026-11-06T09:00"),
            run,
            errored(ms(6, 9, 1, 0)),
        );
        let actions = step_at(&task, &now(6, 9, 1, 1), None);
        let line = recorded(&actions)[0];
        assert_eq!(line.status, RunStatus::Failed);
        assert_eq!(line.reason.as_deref(), Some(API_ERROR));
        assert!(line.retry_pending, "attempt {n}");
        assert_eq!(
            line.snippet,
            Some(format!(
                "Retry pending (attempt {n} of 3 failed): {API_ERROR}"
            ))
        );
    }
}

#[test]
fn the_last_attempt_failing_says_no_retry_is_left() {
    let run = working("2026-11-06T09:00", ms(6, 9, 20, 0), Some(3));
    let task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        run,
        errored(ms(6, 9, 21, 0)),
    );
    let line = recorded(&step_at(&task, &now(6, 9, 21, 1), None))[0].clone();
    assert_eq!(line.status, RunStatus::Failed);
    assert!(!line.retry_pending);
    assert_eq!(
        line.snippet,
        Some(format!(
            "No retry left (attempt 3 of 3 failed): {API_ERROR}"
        ))
    );
}

#[test]
fn a_run_now_that_fails_on_an_error_report_gets_no_retry() {
    let run = ScheduleRun {
        scheduled_for: None,
        ..working("unused", ms(6, 7, 0, 0), None)
    };
    let task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        run,
        errored(ms(6, 7, 1, 0)),
    );
    let line = recorded(&step_at(&task, &now(6, 7, 1, 1), None))[0].clone();
    assert_eq!(line.status, RunStatus::Failed);
    assert_eq!(line.reason.as_deref(), Some(API_ERROR));
    assert!(!line.retry_pending);
    let later = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        line,
        RunObservation::Idle,
    );
    assert!(started(&step_at(&later, &now(6, 8, 0, 0), None)).is_empty());
}

// ── When the Retry starts ──

#[test]
fn a_retry_starts_five_minutes_after_the_failed_attempt_ended() {
    let task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), None),
        RunObservation::Idle,
    );
    assert!(started(&step_at(&task, &now(6, 9, 5, 59), None)).is_empty());

    let actions = step_at(&task, &now(6, 9, 6, 0), None);
    let runs = started(&actions);
    assert_eq!(runs.len(), 1, "{actions:?}");
    let retry = runs[0];
    assert_eq!(retry.run_id, "run_new");
    assert_eq!(retry.scheduled_for.as_deref(), Some("2026-11-06T09:00"));
    assert_eq!(retry.retry_of.as_deref(), Some("run_1"));
    assert_eq!(retry.attempt, Some(2));
    assert_eq!(retry.status, RunStatus::Running);
    assert_eq!(retry.phase, Some(RunPhase::Launching));
    assert_eq!(retry.session_id, None, "the worker starts a new Session");
    assert!(!retry.retry_pending);
    assert!(
        !retry.late,
        "lateness is the occurrence's first start; a Retry is never late"
    );
    assert!(
        recorded(&actions).is_empty(),
        "the failed line is never rewritten"
    );
    let clock = actions
        .iter()
        .find_map(|action| match action {
            Action::SaveClock { clock, .. } => Some(clock),
            _ => None,
        })
        .expect("the clock publishes the Retry");
    assert_eq!(clock.last_run_id.as_deref(), Some("run_new"));
    assert_eq!(clock.last_occurrence.as_deref(), Some("2026-11-06T09:00"));
}

#[test]
fn a_retry_waits_for_the_wake_gate() {
    let task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), Some(2)),
        RunObservation::Idle,
    );
    let woke = ms(6, 9, 30, 0);
    assert!(started(&step_at(&task, &now(6, 9, 30, 59), Some(woke))).is_empty());
    let runs = step_at(&task, &now(6, 9, 31, 0), Some(woke));
    assert_eq!(started(&runs)[0].attempt, Some(3));
}

#[test]
fn a_failed_last_attempt_starts_no_retry() {
    let task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), Some(3)),
        RunObservation::Idle,
    );
    assert!(started(&step_at(&task, &now(6, 10, 0, 0), None)).is_empty());
}

#[test]
fn a_paused_task_starts_no_retry_but_a_once_task_uses_its_attempts() {
    let mut paused = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), None),
        RunObservation::Idle,
    );
    paused.schedule.enabled = false;
    assert!(started(&step_at(&paused, &now(6, 9, 10, 0), None)).is_empty());

    // A Once task switches itself off when it fires.
    let mut once = with_latest(
        task(
            ScheduleTrigger::Once {
                at: "2026-11-06T09:00".into(),
            },
            "2026-11-06T09:00",
        ),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), None),
        RunObservation::Idle,
    );
    once.schedule.enabled = false;
    let actions = step_at(&once, &now(6, 9, 10, 0), None);
    assert_eq!(started(&actions)[0].attempt, Some(2), "{actions:?}");
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Disable { .. })),
        "{actions:?}"
    );
}

#[test]
fn a_clock_restarted_after_the_failure_drops_the_retry() {
    // Resume, or a new Trigger, restarts the clock: an occurrence before it
    // never fires, so neither does its Retry.
    let failed_at = ms(6, 9, 1, 0);
    let mut resumed = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", failed_at, None),
        RunObservation::Idle,
    );
    resumed.schedule.clock_reset_at_ms = Some(ms(6, 9, 3, 0));
    assert!(started(&step_at(&resumed, &now(6, 9, 10, 0), None)).is_empty());

    // A clock restarted before the attempt failed changes nothing.
    resumed.schedule.clock_reset_at_ms = Some(ms(6, 8, 30, 0));
    assert_eq!(
        started(&step_at(&resumed, &now(6, 9, 10, 0), None))[0].attempt,
        Some(2)
    );
}

#[test]
fn a_failed_attempts_line_is_final_whatever_its_session_does_next() {
    let line = failed("2026-11-06T09:00", ms(6, 9, 1, 0), None);
    let later = agent(AgentActivity {
        status: AgentStatus::Idle,
        working_at_ms: Some(ms(6, 9, 2, 0)),
        finished_at_ms: Some(ms(6, 9, 2, 30)),
        program_reply: Some(("Done after all.".into(), ms(6, 9, 2, 30))),
        ..AgentActivity::default()
    });
    let task = with_latest(daily("09:00", "2026-11-06T09:00"), line, later);
    let actions = step_at(&task, &now(6, 9, 3, 0), None);
    assert!(recorded(&actions).is_empty(), "{actions:?}");
}

// ── A newer Run drops the Retry ──

#[test]
fn the_next_occurrence_drops_a_pending_retry() {
    let task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), None),
        RunObservation::Idle,
    );
    let actions = step_at(&task, &now(7, 9, 0, 0), None);
    let runs = started(&actions);
    assert_eq!(runs.len(), 1, "one Start, not two: {actions:?}");
    assert_eq!(runs[0].scheduled_for.as_deref(), Some("2026-11-07T09:00"));
    assert_eq!((runs[0].retry_of.as_deref(), runs[0].attempt), (None, None));
    assert!(recorded(&actions).is_empty(), "{actions:?}");
}

#[test]
fn run_now_drops_a_pending_retry() {
    let mut task = with_latest(
        daily("09:00", "2026-11-06T09:00"),
        failed("2026-11-06T09:00", ms(6, 9, 1, 0), None),
        RunObservation::Idle,
    );
    task.run_now = Some("run_asked".into());
    let actions = step_at(&task, &now(6, 9, 10, 0), None);
    let runs = started(&actions);
    assert_eq!(runs.len(), 1, "{actions:?}");
    assert_eq!(runs[0].run_id, "run_asked");
    assert_eq!(runs[0].retry_of, None);
}

#[test]
fn a_retry_follows_only_while_its_failed_attempt_is_the_latest_run() {
    let newer = ScheduleRun {
        run_id: "run_2".into(),
        status: RunStatus::Done,
        retry_pending: false,
        ..failed("2026-11-07T09:00", ms(7, 9, 5, 0), None)
    };
    let task = with_latest(
        daily("09:00", "2026-11-07T09:00"),
        newer,
        RunObservation::Idle,
    );
    assert!(started(&step_at(&task, &now(7, 10, 0, 0), None)).is_empty());
}

// ── #90: an agent frozen across a sleep ──

#[test]
fn an_occurrence_held_across_a_sleep_starts_when_the_gate_opens_and_drops_the_retry() {
    let base = daily("14:00", "2026-11-19T14:00");
    let frozen = working("2026-11-19T14:00", ms(19, 14, 3, 0), None);
    let earlier = TaskState {
        schedule: Schedule {
            trigger: ScheduleTrigger::Cron {
                expr: "0 14,17 * * *".into(),
            },
            ..base.schedule.clone()
        },
        ..base
    };

    // 17:06:29, a 2 s dark wake: the 17:00 occurrence is held, not skipped.
    let dark = ms(19, 17, 6, 29);
    let held = with_latest(
        earlier.clone(),
        frozen.clone(),
        still_working(ms(19, 14, 4, 0)),
    );
    let actions = step_at(&held, &now(19, 17, 6, 30), Some(dark));
    assert!(started(&actions).is_empty(), "{actions:?}");
    assert!(
        recorded(&actions).is_empty(),
        "held, not skipped: {actions:?}"
    );

    // 17:12:14, the next wake: the error report fails the Run.
    let woke = ms(19, 17, 12, 14);
    let reported = with_latest(earlier.clone(), frozen, errored(woke));
    let actions = step_at(&reported, &now(19, 17, 12, 14), Some(woke));
    assert!(
        started(&actions).is_empty(),
        "the gate is still shut: {actions:?}"
    );
    let line = recorded(&actions)[0].clone();
    assert_eq!((line.status, line.retry_pending), (RunStatus::Failed, true));

    // A minute later the gate opens: the occurrence starts and the Retry,
    // due too at a one-minute spacing, is dropped.
    let open = with_latest(earlier, line, RunObservation::Idle);
    let timing = Timing {
        awake_since_ms: Some(woke),
        retry_spacing_ms: 60_000,
        ..Timing::default()
    };
    let actions = step(
        std::slice::from_ref(&open),
        &now(19, 17, 13, 14),
        &timing,
        &mut || "run_new".into(),
    );
    let runs = started(&actions);
    assert_eq!(runs.len(), 1, "{actions:?}");
    assert_eq!(runs[0].scheduled_for.as_deref(), Some("2026-11-19T17:00"));
    assert_eq!(runs[0].retry_of, None);
    assert!(runs[0].late);
}

#[test]
fn a_run_still_in_progress_when_the_gate_opens_skips_the_held_occurrence() {
    let base = daily("17:00", "2026-11-18T17:00");
    let frozen = working("2026-11-19T14:00", ms(19, 14, 3, 0), None);
    let task = with_latest(base, frozen, still_working(ms(19, 14, 4, 0)));
    let dark = ms(19, 17, 6, 29);
    assert!(recorded(&step_at(&task, &now(19, 17, 6, 30), Some(dark))).is_empty());
    let actions = step_at(&task, &now(19, 17, 7, 29), Some(dark));
    assert!(started(&actions).is_empty(), "{actions:?}");
    let skipped = recorded(&actions);
    assert_eq!(skipped.len(), 1, "{actions:?}");
    assert_eq!(skipped[0].status, RunStatus::Skipped);
    assert_eq!(
        skipped[0].scheduled_for.as_deref(),
        Some("2026-11-19T17:00")
    );
}
