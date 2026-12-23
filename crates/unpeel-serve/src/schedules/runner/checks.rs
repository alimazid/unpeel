//! The sweep's side of a task's check command (#96, `super::super::check`):
//! a Run that checks is recorded `running` in phase `checking`, its check
//! runs on an `unpeel-schedules` helper thread, and the outcome comes back
//! over the helper channel for the next step to settle.

use unpeel_core::schedule_store::TaskWrite;
use unpeel_core::schedules::{Schedule, ScheduleRun};

use super::{HelperEvent, Scheduler, SweepEvent};
use crate::schedules::check::CheckOutcome;
use crate::schedules::step::{LaunchPlan, RunObservation, TaskState};

/// Everything a Run's check needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRequest {
    pub schedule_id: String,
    pub run_id: String,
    pub command: String,
    pub cwd: String,
}

impl Scheduler {
    /// Record the checking Run, then run its check on a helper thread. A
    /// task deleted since the sweep read it records and checks nothing.
    pub(super) fn check(
        &mut self,
        schedule: &Schedule,
        run: ScheduleRun,
        plan: LaunchPlan,
        events: &mut Vec<SweepEvent>,
    ) -> Result<TaskWrite, String> {
        let recorded = self
            .store(&schedule.id)?
            .append_run_if_defined(&run, || self.effects.is_defined(&schedule.id))?;
        if recorded == TaskWrite::TaskDeleted {
            return Ok(recorded);
        }
        let request = CheckRequest {
            schedule_id: schedule.id.clone(),
            run_id: run.run_id.clone(),
            command: plan.check_command.unwrap_or_default(),
            cwd: plan.cwd,
        };
        self.checking.insert(run.run_id.clone());
        if let Err(error) = self.check_helper(request) {
            self.checking.remove(&run.run_id);
            self.check_outcomes.insert(
                run.run_id.clone(),
                CheckOutcome::Failed {
                    exit_code: None,
                    reason: format!("the check failed: no helper thread: {error}"),
                },
            );
        }
        events.push(SweepEvent::Checking {
            schedule_id: schedule.id.clone(),
            run_id: run.run_id,
        });
        Ok(TaskWrite::Written)
    }

    fn check_helper(&self, request: CheckRequest) -> std::io::Result<()> {
        let effects = std::sync::Arc::clone(&self.effects);
        let outcomes = self.outcomes_tx.clone();
        std::thread::Builder::new()
            .name("unpeel-schedules".into())
            .spawn(move || {
                let run_id = request.run_id.clone();
                let outcome = effects.check(request);
                let _ = outcomes.send(HelperEvent::Checked { run_id, outcome });
            })
            .map(|_| ())
    }

    /// What the step sees of a checking Run: its check still running, how
    /// it came out, or (no helper of this Host checking for it) that the
    /// Host that ran it stopped.
    pub(super) fn check_observation(&self, run: &ScheduleRun) -> RunObservation {
        match self.check_outcomes.get(&run.run_id) {
            Some(outcome) => RunObservation::Checked(outcome.clone()),
            None if self.checking.contains(&run.run_id) => RunObservation::Checking,
            None => RunObservation::Checked(CheckOutcome::interrupted()),
        }
    }

    /// A check's outcome is kept until its Run's line has moved past
    /// `checking`, so a sweep that could not record it sees it again; what
    /// a checked Run typed, while it is its task's latest Run (a Host that
    /// restarts reads its reply below the task's instructions alone).
    pub(super) fn forget_settled_checks(&mut self, tasks: &[TaskState]) {
        let latest = |run_id: &str, checking: bool| {
            tasks.iter().any(|task| {
                task.latest_run
                    .as_ref()
                    .is_some_and(|run| run.run_id == run_id && (!checking || run.is_checking()))
            })
        };
        self.check_outcomes.retain(|run_id, _| latest(run_id, true));
        self.typed_after_check
            .retain(|run_id, _| latest(run_id, false));
    }
}
