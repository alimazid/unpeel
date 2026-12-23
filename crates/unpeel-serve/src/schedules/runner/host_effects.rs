//! The real Host's side effects of a sweep (`super::Effects`).

use std::time::{Duration, Instant};

use unpeel_core::schedules::RunReport;

use super::{CheckRequest, Effects, SessionSeen, SpawnRequest};
use crate::schedules::agent_run::Delivery;
use crate::schedules::check::{self, CheckOutcome};
use crate::schedules::clock;

/// How the helper thread waits for a new Session's manifest.
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a finished agent Run waits for its screen when it needs the
/// reply from there.
const SCREEN_READ_TIMEOUT: Duration = Duration::from_millis(200);
/// Run Sessions open at the size `session.create` uses.
const SESSION_COLUMNS: u16 = 120;
const SESSION_ROWS: u16 = 32;

/// The real Host: Sessions through the core spawn path, state from the
/// Session's manifest and `startup-exit`, definitions in `app-state.json`.
pub struct HostEffects;

impl Effects for HostEffects {
    fn spawn(&self, request: SpawnRequest) -> Result<(), String> {
        let plan = request.plan;
        let session = unpeel_core::state::SessionInfo {
            id: request.session_id.clone(),
            project_id: plan.project_id,
            label: unpeel_core::state::initial_session_label(&plan.command, &plan.cwd),
            custom_title: false,
            command: plan.command,
            created_at: clock::epoch_ms(&clock::now()),
            // The session Host binds a launch without an owner to the Host
            // owner before publishing its manifest, as for `unpeel new`.
            owner_principal_id: None,
            created_by_device_id: None,
            source_preset_id: Some(plan.preset_id),
            tag_id: None,
            worktree_path: plan.worktree_path,
            worktree_branch: plan.worktree_branch,
            parent_session_id: None,
            spawned_by: Some(request.spawned_by),
            role: None,
            task: None,
        };
        unpeel_core::session_ops::spawn_scheduled_session(
            session,
            &plan.cwd,
            request.hook_port,
            SESSION_COLUMNS,
            SESSION_ROWS,
            unpeel_core::session_host::ScheduleRunLaunch {
                schedule_id: request.schedule_id,
                run_id: request.run_id,
            },
        )?;
        wait_for_manifest(&request.session_id, MANIFEST_TIMEOUT)
    }

    /// The `agentReady` wait of `initial_text`: the agent's first readiness signal
    /// (program status, a hook, or its idle prompt; never the default
    /// idle), within its 120 s budget. Then the instructions go in as one
    /// bracketed paste and Enter, like every prompt typed into an agent.
    fn deliver(&self, session_id: &str, instructions: Option<&str>) -> Delivery {
        use unpeel_core::agent_readiness::ReadinessWait;
        use unpeel_core::initial_text::InitialTextOutcome;
        let Some(instructions) = instructions else {
            return match unpeel_core::initial_text::wait_for_agent(session_id) {
                ReadinessWait::Ready(_) => Delivery::Ready {
                    at_ms: clock::epoch_ms(&clock::now()),
                },
                ReadinessWait::TimedOut => Delivery::NotReady,
                ReadinessWait::Exited => Delivery::SessionEnded,
            };
        };
        match unpeel_core::initial_text::prompt_when_ready(session_id, instructions) {
            (InitialTextOutcome::Delivered { .. }, typed_at) => Delivery::Typed {
                at_ms: typed_at.unwrap_or_else(|| clock::epoch_ms(&clock::now())),
            },
            (InitialTextOutcome::ReadinessTimeout, _) => Delivery::NotReady,
            (InitialTextOutcome::Exited, _) => Delivery::SessionEnded,
            (InitialTextOutcome::HostNotReady(error), _) => {
                Delivery::Failed(format!("its Session never answered: {error}"))
            }
            (InitialTextOutcome::DeliveryFailed(error), _) => Delivery::Failed(error),
        }
    }

    /// The check in the user's login shell, in the task's Project folder
    /// (`unpeel_core::schedules::check_run`), within this Host's timeout.
    fn check(&self, request: CheckRequest) -> CheckOutcome {
        use unpeel_core::schedules::check_run::{self, CheckProcess};
        let timeout_ms = check::timeout_ms();
        let exit = check_run::run(&CheckProcess {
            command: &request.command,
            cwd: &request.cwd,
            schedule_id: &request.schedule_id,
            run_id: &request.run_id,
            timeout: Duration::from_millis(timeout_ms),
        });
        CheckOutcome::from_exit(exit, timeout_ms)
    }

    fn run_report(&self, session_id: &str) -> Option<RunReport> {
        unpeel_core::schedules::run_report::read(session_id)
    }

    fn screen_reply(&self, session_id: &str, instructions: &str) -> Option<String> {
        let manifest = unpeel_core::session_host::load_manifest(session_id)?;
        let prompts = unpeel_core::session_host::active_runtime_id(&manifest)
            .and_then(unpeel_core::screen_activity::rules_for_runtime)
            .map(|rules| rules.idle_prompt.clone())
            .unwrap_or_default();
        let viewport = unpeel_core::session_host::request_current_viewport_snapshot_with_timeout(
            session_id,
            0,
            None,
            SCREEN_READ_TIMEOUT,
        )
        .ok()?;
        let screen = viewport
            .viewport_rows
            .iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        crate::completion_snippet::screen_reply(&screen, &prompts, instructions)
    }

    fn session(&self, session_id: &str) -> (SessionSeen, Option<i32>) {
        let seen = match unpeel_core::session_host::load_manifest(session_id) {
            None => SessionSeen::Absent,
            Some(manifest) if unpeel_core::session_host::manifest_is_live(&manifest) => {
                SessionSeen::Live
            }
            Some(_) => SessionSeen::Stopped,
        };
        (
            seen,
            unpeel_core::session_host::read_startup_exit(session_id),
        )
    }

    fn disable(&self, schedule_id: &str) -> Result<(), String> {
        use unpeel_core::schedules::save;
        unpeel_core::app_state::edit(|state| {
            let list = save::schedules_list_mut(state)?;
            if let Some(entry) = save::entry_mut(list, schedule_id) {
                entry.insert("enabled".into(), serde_json::Value::Bool(false));
            }
            Ok(())
        })
    }

    fn is_defined(&self, schedule_id: &str) -> Result<bool, String> {
        Ok(unpeel_core::schedule_store::load_schedules()?
            .iter()
            .any(|schedule| schedule.id == schedule_id))
    }
}

/// A Session that exits at once (a preset that is a bare `exit 3`) still
/// publishes a manifest, so "it exists" is the whole wait.
fn wait_for_manifest(session_id: &str, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if unpeel_core::session_host::load_manifest(session_id).is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!(
        "the Session did not start within {} s",
        timeout.as_secs()
    ))
}
