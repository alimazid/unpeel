//! A task's check command through the scheduler's step, with injected time
//! and an injected check outcome (#96): what a Run does before, during and
//! after its check.

use super::*;
use crate::schedules::clock;
use crate::schedules::retry::MAX_ATTEMPTS;
use crate::schedules::step::{step, Action, LaunchPlan, RunKind, TaskState, Timing};
use jiff::civil::date;
use jiff::tz::{self, TimeZone};
use jiff::Zoned;
use unpeel_core::schedules::{RunPhase, RunStatus, Schedule, ScheduleClock, ScheduleTrigger};

const INSTRUCTIONS: &str = "triage the new issues";
const CHECK: &str = "./new-issues.sh";
const OCCURRENCE: &str = "2026-11-06T09:00";

fn now(day: i8, hour: i8, minute: i8, second: i8) -> Zoned {
    date(2026, 11, day)
        .at(hour, minute, second, 0)
        .to_zoned(TimeZone::fixed(tz::offset(-5)))
        .unwrap()
}

fn ms(day: i8, hour: i8, minute: i8, second: i8) -> u64 {
    clock::epoch_ms(&now(day, hour, minute, second))
}

fn plan(check_command: Option<&str>) -> LaunchPlan {
    LaunchPlan {
        project_id: "p".into(),
        preset_id: "claude".into(),
        command: "claude".into(),
        cwd: "/tmp/p".into(),
        worktree_path: None,
        worktree_branch: None,
        kind: RunKind::Agent {
            instructions: Some(INSTRUCTIONS.into()),
        },
        check_command: check_command.map(str::to_owned),
    }
}

/// A daily 09:00 task that last fired the day before.
fn task(check_command: Option<&str>) -> TaskState {
    TaskState {
        schedule: Schedule {
            id: "sch_triage".into(),
            name: "Triage".into(),
            project_id: "p".into(),
            preset_id: "claude".into(),
            instructions: Some(INSTRUCTIONS.into()),
            check_command: check_command.map(str::to_owned),
            trigger: ScheduleTrigger::Daily {
                time: "09:00".into(),
            },
            enabled: true,
            notify_when_done: true,
            created_at_ms: ms(1, 8, 0, 0),
            clock_reset_at_ms: None,
        },
        clock: ScheduleClock {
            last_occurrence: Some("2026-11-05T09:00".into()),
            ..ScheduleClock::default()
        },
        latest_run: None,
        observation: RunObservation::Idle,
        report: None,
        run_now: None,
        launch: Ok(plan(check_command)),
    }
}

/// The task with its 09:00 Run's check running since 09:00, and what the
/// Host sees of that check now.
fn checking(observation: RunObservation, attempt: Option<u32>) -> TaskState {
    TaskState {
        latest_run: Some(ScheduleRun {
            run_id: "run_check".into(),
            scheduled_for: Some(OCCURRENCE.into()),
            started_at_ms: Some(ms(6, 9, 0, 0)),
            ended_at_ms: None,
            status: RunStatus::Running,
            late: false,
            session_id: None,
            exit_code: None,
            reason: None,
            snippet: None,
            phase: Some(RunPhase::Checking),
            prompted_at_ms: None,
            report: None,
            session_ended: false,
            retry_of: attempt.filter(|n| *n > 1).map(|_| "run_before".into()),
            attempt,
            retry_pending: false,
            check_exit_code: None,
        }),
        observation,
        clock: ScheduleClock {
            last_occurrence: Some(OCCURRENCE.into()),
            ..ScheduleClock::default()
        },
        ..task(Some(CHECK))
    }
}

fn run_step(tasks: &[TaskState], now: &Zoned) -> Vec<Action> {
    let mut next = 0;
    step(tasks, now, &Timing::default(), &mut || {
        next += 1;
        format!("run_{next}")
    })
}

fn checks(actions: &[Action]) -> Vec<&ScheduleRun> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Check { run, .. } => Some(run),
            _ => None,
        })
        .collect()
}

fn starts(actions: &[Action]) -> Vec<(&ScheduleRun, &LaunchPlan)> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Start { run, plan, .. } => Some((run, plan)),
            _ => None,
        })
        .collect()
}

fn records(actions: &[Action]) -> Vec<&ScheduleRun> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Record { run, .. } => Some(run),
            _ => None,
        })
        .collect()
}

fn failed(exit_code: Option<i32>, reason: &str) -> RunObservation {
    RunObservation::Checked(CheckOutcome::Failed {
        exit_code,
        reason: reason.into(),
    })
}

#[test]
fn a_due_occurrence_of_a_task_with_a_check_runs_the_check_before_any_session() {
    let actions = run_step(&[task(Some(CHECK))], &now(6, 9, 0, 0));
    let checks = checks(&actions);
    assert_eq!(checks.len(), 1, "{actions:?}");
    let run = checks[0];
    assert_eq!(
        run.status,
        RunStatus::Running,
        "in progress while it checks"
    );
    assert_eq!(run.phase, Some(RunPhase::Checking));
    assert_eq!(run.scheduled_for.as_deref(), Some(OCCURRENCE));
    assert_eq!(run.started_at_ms, Some(ms(6, 9, 0, 0)));
    assert_eq!(run.session_id, None);
    assert!(starts(&actions).is_empty(), "no Session yet: {actions:?}");
    let Some(Action::Check { plan, .. }) = actions
        .iter()
        .find(|action| matches!(action, Action::Check { .. }))
    else {
        unreachable!()
    };
    assert_eq!(plan.check_command.as_deref(), Some(CHECK));
    assert_eq!(plan.cwd, "/tmp/p", "the check runs in the Project folder");
}

#[test]
fn a_task_without_a_check_starts_its_agent_as_before() {
    let actions = run_step(&[task(None)], &now(6, 9, 0, 0));
    assert!(checks(&actions).is_empty(), "{actions:?}");
    let starts = starts(&actions);
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].0.phase, Some(RunPhase::Launching));
    assert_eq!(starts[0].1.kind.instructions(), Some(INSTRUCTIONS));
}

#[test]
fn a_check_that_finds_nothing_new_records_no_work_and_starts_nothing() {
    let actions = run_step(
        &[checking(
            RunObservation::Checked(CheckOutcome::NothingNew),
            None,
        )],
        &now(6, 9, 0, 4),
    );
    assert!(starts(&actions).is_empty() && checks(&actions).is_empty());
    let lines = records(&actions);
    assert_eq!(lines.len(), 1, "{actions:?}");
    let line = lines[0];
    assert_eq!(line.status, RunStatus::NoWork);
    assert_eq!(line.reason.as_deref(), Some("the check found nothing new"));
    assert_eq!(line.started_at_ms, Some(ms(6, 9, 0, 0)));
    assert_eq!(line.ended_at_ms, Some(ms(6, 9, 0, 4)));
    assert_eq!(line.check_exit_code, Some(1));
    assert_eq!(line.session_id, None);
    assert!(!line.retry_pending);
    assert!(
        !line.status.is_in_progress(),
        "the next occurrence is never held back"
    );
}

#[test]
fn a_check_still_running_writes_nothing_and_holds_back_the_next_occurrence() {
    let quiet = run_step(
        &[checking(RunObservation::Checking, None)],
        &now(6, 9, 2, 0),
    );
    assert!(
        records(&quiet).is_empty() && starts(&quiet).is_empty(),
        "{quiet:?}"
    );

    // The next day's occurrence comes due while the check still runs.
    let next_day = run_step(
        &[checking(RunObservation::Checking, None)],
        &now(7, 9, 0, 0),
    );
    let lines = records(&next_day);
    assert_eq!(lines.len(), 1, "{next_day:?}");
    assert_eq!(lines[0].status, RunStatus::Skipped);
    assert_eq!(lines[0].scheduled_for.as_deref(), Some("2026-11-07T09:00"));
    assert!(checks(&next_day).is_empty() && starts(&next_day).is_empty());
}

#[test]
fn a_check_that_finds_work_starts_the_agent_with_its_output_appended() {
    let output = "#41 Crash on resume\n#42 Typo in help\n";
    let found = RunObservation::Checked(CheckOutcome::WorkFound {
        stdout: output.into(),
    });
    let actions = run_step(&[checking(found, None)], &now(6, 9, 0, 3));
    assert!(records(&actions).is_empty(), "{actions:?}");
    let starts = starts(&actions);
    assert_eq!(starts.len(), 1, "{actions:?}");
    let (run, plan) = starts[0];
    assert_eq!(run.run_id, "run_check", "the same Run goes on to its agent");
    assert_eq!(run.status, RunStatus::Running);
    assert_eq!(run.phase, Some(RunPhase::Launching));
    assert_eq!(run.started_at_ms, Some(ms(6, 9, 0, 0)));
    assert_eq!(run.check_exit_code, Some(0));
    assert_eq!(
        plan.kind.instructions(),
        Some("triage the new issues\n\nCheck output:\n#41 Crash on resume\n#42 Typo in help")
    );
}

#[test]
fn a_long_check_output_is_cut_at_8000_characters_with_a_mark() {
    let output = "é".repeat(8_100);
    let typed = with_output(INSTRUCTIONS, &output);
    let block = typed
        .strip_prefix("triage the new issues\n\nCheck output:\n")
        .expect("the block follows the instructions");
    let (kept, mark) = block.split_at(block.find('\n').expect("a mark line"));
    assert_eq!(kept.chars().count(), 8_000);
    assert!(kept.chars().all(|c| c == 'é'));
    assert_eq!(mark, "\n[check output cut at 8,000 characters]");

    assert_eq!(
        with_output(INSTRUCTIONS, "  \n\n"),
        INSTRUCTIONS,
        "an empty output adds no block"
    );
}

/// Instructions near what one prompt may type leave the output less room;
/// its mark then says why it was cut, never "at 8,000 characters".
#[test]
fn an_output_cut_to_fit_long_instructions_says_so() {
    let limit = unpeel_core::initial_text::MAX_INITIAL_TEXT_BYTES;
    let instructions = "i".repeat(limit - 200);
    let typed = with_output(&instructions, &"o".repeat(1_000));
    assert!(typed.len() <= limit, "{} bytes", typed.len());
    let block = typed
        .strip_prefix(&format!("{instructions}\n\nCheck output:\n"))
        .expect("the block follows the instructions");
    let (kept, mark) = block.split_at(block.find('\n').expect("a mark line"));
    assert!(!kept.is_empty() && kept.len() < 200 && kept.chars().all(|c| c == 'o'));
    assert_eq!(mark, "\n[check output cut to fit the instructions]");
}

#[test]
fn a_failed_check_fails_its_run_and_its_retry_runs_the_check_again() {
    let reason = "the check failed: it exited with status 2; stderr: gh: Not Found";
    let actions = run_step(&[checking(failed(Some(2), reason), None)], &now(6, 9, 0, 2));
    assert!(starts(&actions).is_empty() && checks(&actions).is_empty());
    let lines = records(&actions);
    assert_eq!(lines.len(), 1, "{actions:?}");
    let line = lines[0].clone();
    assert_eq!(line.status, RunStatus::Failed);
    assert_eq!(line.reason.as_deref(), Some(reason));
    assert_eq!(line.check_exit_code, Some(2));
    assert_eq!(line.ended_at_ms, Some(ms(6, 9, 0, 2)));
    assert!(
        line.retry_pending,
        "attempt 1 of {MAX_ATTEMPTS} gets a Retry"
    );
    assert_eq!(
        line.snippet.as_deref(),
        Some(format!("Retry pending (attempt 1 of 3 failed): {reason}").as_str())
    );

    let after = TaskState {
        latest_run: Some(line),
        observation: RunObservation::Idle,
        ..checking(RunObservation::Idle, None)
    };
    assert!(checks(&run_step(std::slice::from_ref(&after), &now(6, 9, 4, 0))).is_empty());
    let retried = run_step(&[after], &now(6, 9, 5, 2));
    let checks = checks(&retried);
    assert_eq!(checks.len(), 1, "the Retry checks again: {retried:?}");
    assert_eq!(checks[0].retry_of.as_deref(), Some("run_check"));
    assert_eq!(checks[0].attempt, Some(2));
    assert_eq!(checks[0].phase, Some(RunPhase::Checking));
    assert!(starts(&retried).is_empty());
}

#[test]
fn a_killed_check_fails_and_its_last_attempt_gets_no_retry() {
    let reason = "the check failed: it was killed by signal 9";
    let actions = run_step(
        &[checking(failed(None, reason), Some(MAX_ATTEMPTS))],
        &now(6, 9, 0, 2),
    );
    let lines = records(&actions);
    assert_eq!(lines.len(), 1, "{actions:?}");
    assert_eq!(lines[0].status, RunStatus::Failed);
    assert_eq!(lines[0].check_exit_code, None);
    assert!(!lines[0].retry_pending);
    assert!(lines[0]
        .snippet
        .as_deref()
        .is_some_and(|snippet| snippet.starts_with("No retry left (attempt 3 of 3 failed)")));
}

#[test]
fn run_now_skips_the_check() {
    let mut task = task(Some(CHECK));
    task.clock.last_occurrence = Some(OCCURRENCE.into());
    task.run_now = Some("run_now".into());
    let actions = run_step(&[task], &now(6, 11, 0, 0));
    assert!(checks(&actions).is_empty(), "{actions:?}");
    let starts = starts(&actions);
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].0.run_id, "run_now");
    assert_eq!(starts[0].0.phase, Some(RunPhase::Launching));
    assert_eq!(starts[0].0.check_exit_code, None);
    assert_eq!(
        starts[0].1.kind.instructions(),
        Some(INSTRUCTIONS),
        "no check output"
    );
}

#[test]
fn work_found_after_the_preset_went_away_fails_the_run_without_a_session() {
    let found = RunObservation::Checked(CheckOutcome::WorkFound {
        stdout: "#41".into(),
    });
    let gone = TaskState {
        launch: Err("the preset claude does not exist in that Project".into()),
        ..checking(found, None)
    };
    let actions = run_step(&[gone], &now(6, 9, 0, 3));
    assert!(starts(&actions).is_empty(), "{actions:?}");
    let lines = records(&actions);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].status, RunStatus::Failed);
    assert_eq!(
        lines[0].reason.as_deref(),
        Some("the preset claude does not exist in that Project")
    );
}
