//! A Scheduled Task's check command (#96, ADR 0021). A task on an Agent
//! Preset may name one; each scheduled Run (an occurrence or a Retry, never
//! Run now) runs it once, after the wake gate and before any Session, and
//! the step decides from how it exited:
//!
//! - `0`, work found: the agent starts, and the check's stdout follows its
//!   instructions under a "Check output:" heading ([`with_output`]).
//! - `1`, nothing new: the Run is `no_work`, with no Session.
//! - anything else, a signal, the timeout or a failure to start it: the Run
//!   is `failed` ("the check failed …") and gets the usual Retry (ADR
//!   0017), which runs the check again.
//!
//! While its check runs the Run is in progress (`running`, phase
//! `checking`), so an occurrence that comes due meanwhile is skipped. The
//! check itself runs on a helper thread (`runner`), through
//! `unpeel_core::schedules::check_run`.

use unpeel_core::schedules::check_run::CheckExit;
use unpeel_core::schedules::{RunPhase, RunStatus, ScheduleRun};

use super::retry;
use super::step::{Action, LaunchPlan, RunKind, RunObservation, TaskState};
use super::wake;

/// How long a check may run before it is killed and its Run fails.
pub const TIMEOUT_MS: u64 = 5 * 60_000;
/// Test Hosts (`UNPEEL_TEST=1`) may shorten it.
const TIMEOUT_OVERRIDE_ENV: &str = "UNPEEL_SCHEDULE_CHECK_TIMEOUT_MS";
/// Most characters of the check's last stderr line a failed Run's reason
/// keeps.
const STDERR_LINE_MAX_CHARS: usize = 200;

/// Most characters of a check's stdout a Run's instructions take.
pub const OUTPUT_MAX_CHARS: usize = 8_000;
/// The line the check's stdout follows in the instructions.
const HEADING: &str = "Check output:";
/// The line that ends an output cut at [`OUTPUT_MAX_CHARS`].
const CUT_MARK: &str = "[check output cut at 8,000 characters]";
/// The line that ends an output cut sooner, to keep the instructions within
/// what one prompt may type.
const CUT_TO_FIT_MARK: &str = "[check output cut to fit the instructions]";
/// The line breaks the block adds: two before [`HEADING`], one after it,
/// one before a mark.
const BLOCK_BREAKS: usize = 4;
/// The reason on a `no_work` Run's line.
pub const NOTHING_NEW: &str = "the check found nothing new";

/// How a Run's check came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// It exited 0: there is work, and this is what it printed.
    WorkFound { stdout: String },
    /// It exited 1.
    NothingNew,
    /// Anything else; `reason` starts "the check failed".
    Failed {
        exit_code: Option<i32>,
        reason: String,
    },
}

/// The check timeout this Host uses.
pub fn timeout_ms() -> u64 {
    wake::test_host_ms(TIMEOUT_OVERRIDE_ENV, TIMEOUT_MS)
}

impl CheckOutcome {
    /// What `exit` means, for a check given `timeout_ms`.
    pub fn from_exit(exit: CheckExit, timeout_ms: u64) -> Self {
        let failed = |exit_code, what: String, stderr: &str| Self::Failed {
            exit_code,
            reason: format!("the check failed: {what}{}", stderr_line(stderr)),
        };
        match exit {
            CheckExit::Exited {
                code: 0, stdout, ..
            } => Self::WorkFound { stdout },
            CheckExit::Exited { code: 1, .. } => Self::NothingNew,
            CheckExit::Exited { code, stderr, .. } => {
                failed(Some(code), format!("it exited with status {code}"), &stderr)
            }
            CheckExit::Signaled { signal, stderr } => {
                failed(None, format!("it was killed by signal {signal}"), &stderr)
            }
            CheckExit::TimedOut { stderr } => failed(
                None,
                format!("it was still running after {}", duration(timeout_ms)),
                &stderr,
            ),
            CheckExit::Error(error) => failed(None, error, ""),
        }
    }

    /// A checking Run no helper of this Host is checking for: the Host that
    /// ran its check stopped first.
    pub fn interrupted() -> Self {
        Self::Failed {
            exit_code: None,
            reason: "the check failed: the Host stopped while it ran".into(),
        }
    }
}

/// `; stderr: <its last non-blank line>`, cut at
/// [`STDERR_LINE_MAX_CHARS`]; nothing when it wrote none.
fn stderr_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| {
            let line: String = line.chars().take(STDERR_LINE_MAX_CHARS).collect();
            format!("; stderr: {line}")
        })
        .unwrap_or_default()
}

/// `5 minutes`, or seconds for a shortened test timeout.
fn duration(ms: u64) -> String {
    match ms {
        60_000 => "1 minute".into(),
        ms if ms % 60_000 == 0 => format!("{} minutes", ms / 60_000),
        ms => format!("{} s", ms.div_ceil(1_000)),
    }
}

/// `instructions` with the check's `stdout` after them under
/// [`HEADING`]: its trailing blank lines dropped, cut at
/// [`OUTPUT_MAX_CHARS`] with a mark when longer, and nothing at all when it
/// printed nothing. The whole stays within what one prompt may type: an
/// output cut sooner for that says so in its own mark.
pub fn with_output(instructions: &str, stdout: &str) -> String {
    let output = stdout.trim_end();
    if output.trim().is_empty() {
        return instructions.to_owned();
    }
    let longest_mark = CUT_MARK.len().max(CUT_TO_FIT_MARK.len());
    let room = unpeel_core::initial_text::MAX_INITIAL_TEXT_BYTES
        .saturating_sub(instructions.len() + HEADING.len() + longest_mark + BLOCK_BREAKS);
    let mut kept = String::new();
    let mut mark = None;
    for (index, character) in output.chars().enumerate() {
        if index == OUTPUT_MAX_CHARS {
            mark = Some(CUT_MARK);
            break;
        }
        if kept.len() + character.len_utf8() > room {
            mark = Some(CUT_TO_FIT_MARK);
            break;
        }
        kept.push(character);
    }
    let mark = mark.map(|mark| format!("\n{mark}")).unwrap_or_default();
    format!("{instructions}\n\n{HEADING}\n{kept}{mark}")
}

/// The checking Run's next action, once its check has come out: its agent
/// starting (work found), or its finished line. `None` while it runs.
pub(super) fn settle(task: &TaskState, run: &ScheduleRun, now_ms: u64) -> Option<Action> {
    let RunObservation::Checked(outcome) = &task.observation else {
        return None;
    };
    let schedule_id = task.schedule.id.clone();
    let ended = |status, check_exit_code, reason: &str| ScheduleRun {
        status,
        ended_at_ms: Some(now_ms),
        reason: Some(reason.to_owned()),
        check_exit_code,
        ..run.clone()
    };
    let line = match outcome {
        CheckOutcome::WorkFound { stdout } => match &task.launch {
            Ok(plan) => {
                return Some(Action::Start {
                    schedule_id,
                    run: ScheduleRun {
                        phase: plan.kind.is_agent().then_some(RunPhase::Launching),
                        check_exit_code: Some(0),
                        ..run.clone()
                    },
                    plan: with_check_output(plan, stdout),
                })
            }
            Err(reason) => ended(RunStatus::Failed, Some(0), reason),
        },
        CheckOutcome::NothingNew => ended(RunStatus::NoWork, Some(1), NOTHING_NEW),
        CheckOutcome::Failed { exit_code, reason } => {
            retry::on_error_report(ended(RunStatus::Failed, *exit_code, reason), reason)
        }
    };
    Some(Action::Record {
        schedule_id,
        run: line,
    })
}

/// `plan` typing the check's output after its instructions.
fn with_check_output(plan: &LaunchPlan, stdout: &str) -> LaunchPlan {
    let kind = match &plan.kind {
        RunKind::Agent {
            instructions: Some(instructions),
        } => RunKind::Agent {
            instructions: Some(with_output(instructions, stdout)),
        },
        other => other.clone(),
    };
    LaunchPlan {
        kind,
        ..plan.clone()
    }
}

#[cfg(test)]
mod tests;
