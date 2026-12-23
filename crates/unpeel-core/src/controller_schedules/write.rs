//! Fork-only: Scheduled Tasks. The Controller write routes, the user's only
//! (PairedDevice / OwnerTransport principals; never an agent):
//!
//! - `POST /mobile/schedules` (`schedule.create`): a new task.
//! - `POST /mobile/schedules/edit` (`schedule.edit`): change any field;
//!   pausing and resuming are `enabled`.
//! - `POST /mobile/schedules/delete` (`schedule.delete`): the task and its
//!   history; its Run Sessions stay where they are.
//! - `POST /mobile/schedules/run` (`schedule.run`): Run now, refused (409)
//!   while a Run of the task is in progress, and for its own reason
//!   otherwise ([`RunNowRefusal`]).
//!
//! Bodies are camelCase (`scheduleID`, `projectID`, `presetID`,
//! `notifyWhenDone`, `instructions`, `checkCommand`); `trigger` is the stored shape the
//! list route answers with. Definitions are edited raw under the
//! `app-state.json` flock and announced, so fields this build does not
//! model pass through, like `unpeel schedules`. What only the running Host
//! service can do (check a Trigger on its wall clock, resolve the catalog
//! its Runs use, start a Run now) comes from the [`ScheduleHost`] the
//! workspace worker installs; a process without one answers 503 and writes
//! nothing.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use super::{codes, Failure};
use crate::controller_api::{ControllerPrincipal, ControllerRequest};
use crate::schedule_store::TaskStore;
use crate::schedules::save::{self, SaveHost, SaveRefusal};
use crate::schedules::{self, Schedule, ScheduleClock, ScheduleEdit, ScheduleTrigger};

pub(super) const CREATE_PATH: &str = "/mobile/schedules";
pub(super) const EDIT_PATH: &str = "/mobile/schedules/edit";
pub(super) const DELETE_PATH: &str = "/mobile/schedules/delete";
pub(super) const RUN_PATH: &str = "/mobile/schedules/run";

/// Why the worker did not start a Run now, typed from the scheduler to
/// every wire that answers it (this route and `unpeel schedules run`'s
/// control path), so no refusal reads as another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunNowRefusal {
    /// A Run of the task is still in progress, or a Run now of it is
    /// already queued (Runs never overlap): 409.
    InProgress(String),
    /// The task was gone by the time the worker answered: 404.
    UnknownTask(String),
    /// The task's Run log will not read, so the worker cannot tell whether
    /// a Run is in progress: 500.
    RunLogUnreadable(String),
    /// The worker could not read its own state: the Scheduled Task
    /// definitions, or the task's state directory: 500.
    Internal(String),
    /// The request never reached the worker: 503 (not applied).
    Unavailable(String),
    /// The worker did not answer in time; the Run may still start: 504
    /// (outcome unknown, so a Controller refreshes rather than retries).
    NoAnswer(String),
}

impl RunNowRefusal {
    /// The refusal as every Run now wire answers it.
    pub fn failure(self) -> Failure {
        match self {
            Self::InProgress(message) => Failure::new(409, codes::RUN_IN_PROGRESS, message),
            Self::UnknownTask(message) => Failure::new(404, codes::UNKNOWN_TASK, message),
            Self::RunLogUnreadable(message) => {
                Failure::new(500, codes::RUN_LOG_UNREADABLE, message)
            }
            Self::Internal(message) => Failure::new(500, codes::INTERNAL, message),
            Self::Unavailable(message) => Failure::new(503, codes::HOST_UNAVAILABLE, message),
            Self::NoAnswer(message) => Failure::new(504, codes::RUN_NO_ANSWER, message),
        }
    }
}

/// A task's next run as its row lists it: the local date-time and its
/// instant (`nextRun.at`, `nextRun.atMs`; null when the clock cannot place
/// it, as the worker publishes it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextRun {
    pub at: String,
    pub at_ms: Option<u64>,
}

/// What only the workspace worker can do for the write routes: the save
/// rules' Host half (its clock and catalog, [`SaveHost`]), Run now, and a
/// saved task's next run.
pub trait ScheduleHost: SaveHost + Send + Sync {
    /// Start a Run of the task now; its Run id.
    fn run_now(&self, schedule_id: &str) -> Result<String, RunNowRefusal>;
    /// The task's next run on the Host's clock from its definition and its
    /// stored `clock`, as the worker will publish it on its next sweep;
    /// `None` while it is paused or never fires.
    fn next_run(&self, schedule: &Schedule, clock: &ScheduleClock) -> Option<NextRun>;
}

/// A process slot, not a routed context: every transport (`/mobile`, the
/// local socket, Link, the disk-backed `host.sock` runtime) reaches these
/// routes through `controller_api::route_uncached` with no shared context
/// to carry the worker, and threading one through all of them is not worth it.
static HOST: Mutex<Option<Arc<dyn ScheduleHost>>> = Mutex::new(None);

/// The workspace worker installs itself when it starts; a later start
/// replaces it.
pub fn install_host(host: Arc<dyn ScheduleHost>) {
    let mut slot = HOST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = Some(host);
}

/// Whether this process can serve the write routes, so the disk-backed
/// runtime advertises them only where they work.
pub fn has_host() -> bool {
    current_host().is_some()
}

fn current_host() -> Option<Arc<dyn ScheduleHost>> {
    HOST.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The write routes, for `controller_schedules::route`. Every other request
/// passes through the router here, so it leaves before anything is read.
pub(super) fn route(request: &ControllerRequest) -> Option<(u16, Value)> {
    let is_write = request.method == "POST"
        && matches!(
            request.path.as_str(),
            CREATE_PATH | EDIT_PATH | DELETE_PATH | RUN_PATH
        );
    if !is_write {
        return None;
    }
    let host = current_host();
    answer(request, host.as_deref(), &Workspace::current(), now_ms())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

type Write =
    fn(&Map<String, Value>, Option<&dyn ScheduleHost>, &Workspace, u64) -> Result<Value, Failure>;

/// One write request against `workspace` at `now_ms`; `None` when it is not
/// a write route. Every refusal that needs no Host comes first, so a
/// process without one answers a malformed or unknown request the same way.
pub(super) fn answer(
    request: &ControllerRequest,
    host: Option<&dyn ScheduleHost>,
    workspace: &Workspace,
    now_ms: u64,
) -> Option<(u16, Value)> {
    if request.method != "POST" {
        return None;
    }
    let write: Write = match request.path.as_str() {
        CREATE_PATH => create,
        EDIT_PATH => edit,
        DELETE_PATH => delete,
        RUN_PATH => run_now,
        _ => return None,
    };
    let answer = if !principal_can_write_schedules(&request.principal) {
        Err(Failure::new(
            403,
            codes::FORBIDDEN,
            "only the user changes Scheduled Tasks",
        ))
    } else {
        request
            .body
            .as_object()
            .ok_or_else(|| invalid("a JSON object body is required"))
            .and_then(|body| write(body, host, workspace, now_ms))
    };
    Some(match answer {
        Ok(body) => (200, body),
        Err(failure) => (failure.status, failure.body()),
    })
}

/// Who may change Scheduled Tasks: the user's paired devices and owner
/// transports, never an agent. Exhaustive on purpose, like
/// `principal_can_read_schedules`.
pub fn principal_can_write_schedules(principal: &ControllerPrincipal) -> bool {
    match principal {
        ControllerPrincipal::PairedDevice { .. } | ControllerPrincipal::OwnerTransport { .. } => {
            true
        }
    }
}

fn require(host: Option<&dyn ScheduleHost>) -> Result<&dyn ScheduleHost, Failure> {
    host.ok_or_else(|| {
        Failure::new(
            503,
            codes::HOST_UNAVAILABLE,
            "Scheduled Tasks change only while the Host service runs",
        )
    })
}

// ── create ──

fn create(
    body: &Map<String, Value>,
    host: Option<&dyn ScheduleHost>,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Value, Failure> {
    let enabled = optional_bool(body, "enabled")?.unwrap_or(true);
    let notify = optional_bool(body, "notifyWhenDone")?.unwrap_or(true);
    let name = schedules::task_name(&optional_string(body, "name")?.unwrap_or_default())
        .map_err(invalid)?;
    let raw_trigger = match body.get("trigger") {
        None | Some(Value::Null) => return Err(invalid("a Scheduled Task needs a Trigger")),
        Some(raw) => raw,
    };
    let project_id = optional_string(body, "projectID")?.unwrap_or_default();
    let preset_id = optional_string(body, "presetID")?.unwrap_or_default();
    let instructions = instructions_field(body)?.flatten();
    let check_command = check_command_field(body)?.flatten();
    let host = require(host)?;
    let trigger = save::check_trigger(
        host,
        &save::read_trigger(trigger_object(raw_trigger)?),
        enabled,
    )
    .map_err(refused)?;
    save::check_task_runs(
        host,
        &project_id,
        &preset_id,
        instructions.as_deref(),
        check_command.as_deref(),
    )
    .map_err(refused)?;

    let entry = save::new_entry(
        &save::NewTask {
            name: &name,
            project_id: &project_id,
            preset_id: &preset_id,
            trigger: &trigger,
            instructions: instructions.as_deref(),
            check_command: check_command.as_deref(),
            enabled,
            notify_when_done: notify,
        },
        now_ms,
    );
    workspace.edit(|list| {
        list.push(entry.clone());
        Ok(())
    })?;
    saved_row(workspace, host, &entry)
}

// ── edit, pause, resume ──

/// Change the fields the body names. A new Trigger is checked (and must
/// come due while the task is enabled), the stored one sent back is not;
/// resuming checks the Trigger the task keeps; a new Project, preset,
/// instructions or check command must still make a task the Host would
/// run, and a task keeps its check command only beside instructions.
/// Resuming or a new Trigger restarts the clock (`schedules::apply_edit`).
fn edit(
    body: &Map<String, Value>,
    host: Option<&dyn ScheduleHost>,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Value, Failure> {
    let schedule_id = schedule_id(body)?;
    let stored = workspace.stored_entry(&schedule_id)?;
    let current = decode(&stored)?;
    let mut change = ScheduleEdit {
        name: optional_string(body, "name")?
            .map(|name| schedules::task_name(&name).map_err(invalid))
            .transpose()?,
        project_id: optional_string(body, "projectID")?,
        preset_id: optional_string(body, "presetID")?,
        trigger: None,
        enabled: optional_bool(body, "enabled")?,
        notify_when_done: optional_bool(body, "notifyWhenDone")?,
        instructions: instructions_field(body)?,
        check_command: check_command_field(body)?,
    };
    let host = require(host)?;
    change.trigger = edited_trigger(host, body, &stored, &current, change.enabled)?;
    let edited = decode(&schedules::apply_edit(&stored, &change, now_ms))?;
    let has_instructions = edited
        .instructions
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    if edited.check_command.is_some() && !has_instructions {
        return Err(refused(SaveRefusal::CheckNeedsInstructions));
    }
    if change.project_id.is_some()
        || change.preset_id.is_some()
        || matches!(change.instructions, Some(Some(_)))
        || matches!(change.check_command, Some(Some(_)))
    {
        save::check_task_runs(
            host,
            &edited.project_id,
            &edited.preset_id,
            edited.instructions.as_deref(),
            edited.check_command.as_deref(),
        )
        .map_err(refused)?;
    }
    let saved = workspace.edit(|list| {
        let entry = save::entry_mut(list, &schedule_id).ok_or_else(|| gone(&schedule_id))?;
        *entry = schedules::apply_edit(entry, &change, now_ms);
        Ok(Value::Object(entry.clone()))
    })?;
    saved_row(workspace, host, &saved)
}

/// An edit's new Trigger, by the save rules (`save::check_edited_trigger`:
/// the stored one sent back is no change; another must come due while the
/// task stays enabled); without one, resuming checks the Trigger the task
/// keeps (`save::check_resume`).
fn edited_trigger(
    host: &dyn ScheduleHost,
    body: &Map<String, Value>,
    stored: &Map<String, Value>,
    current: &Schedule,
    enabled: Option<bool>,
) -> Result<Option<ScheduleTrigger>, Failure> {
    let enabled = enabled.unwrap_or(current.enabled);
    let given = body
        .get("trigger")
        .filter(|raw| !raw.is_null())
        .map(trigger_object)
        .transpose()?;
    let trigger =
        save::check_edited_trigger(host, given, stored.get("trigger"), enabled).map_err(refused)?;
    if trigger.is_none() && enabled && !current.enabled {
        save::check_resume(host, &current.trigger).map_err(|refusal| {
            let failure = refused(refusal);
            Failure {
                message: format!("cannot resume: {}", failure.message),
                ..failure
            }
        })?;
    }
    Ok(trigger)
}

// ── delete ──

/// Remove the task and its history. Its Run Sessions stay where they are.
fn delete(
    body: &Map<String, Value>,
    _host: Option<&dyn ScheduleHost>,
    workspace: &Workspace,
    _now_ms: u64,
) -> Result<Value, Failure> {
    let schedule_id = schedule_id(body)?;
    workspace.stored_entry(&schedule_id)?;
    workspace.edit(|list| {
        let before = list.len();
        list.retain(|entry| entry_id(entry) != Some(schedule_id.as_str()));
        if list.len() == before {
            return Err(gone(&schedule_id));
        }
        Ok(())
    })?;
    TaskStore::open(&workspace.root, &schedule_id)
        .and_then(|store| store.remove())
        .map_err(|error| {
            Failure::new(
                500,
                codes::INTERNAL,
                format!("deleted the task but not its history: {error}"),
            )
        })?;
    Ok(json!({ "scheduleID": schedule_id, "deleted": true }))
}

// ── Run now ──

fn run_now(
    body: &Map<String, Value>,
    host: Option<&dyn ScheduleHost>,
    workspace: &Workspace,
    _now_ms: u64,
) -> Result<Value, Failure> {
    let schedule_id = schedule_id(body)?;
    workspace.stored_entry(&schedule_id)?;
    let run_id = require(host)?
        .run_now(&schedule_id)
        .map_err(RunNowRefusal::failure)?;
    Ok(json!({ "scheduleID": schedule_id, "runID": run_id }))
}

// ── shared rules ──

/// A save rule's refusal (`schedules::save`): 400, except a catalog the
/// Host has not published yet (503, try again).
fn refused(refusal: SaveRefusal) -> Failure {
    let status = match refusal {
        SaveRefusal::CatalogUnavailable => 503,
        _ => 400,
    };
    Failure::new(status, refusal.code(), refusal.to_string())
}

/// A Trigger from a body, in its stored JSON form: an object. A shape that
/// does not decode reads as `Unknown` (`save::read_trigger`), which no
/// Host accepts: the save check says so.
fn trigger_object(raw: &Value) -> Result<&Value, Failure> {
    if raw.is_object() {
        Ok(raw)
    } else {
        Err(invalid("a Trigger is an object with a kind"))
    }
}

/// `instructions`: absent → `None` (unchanged); `null` or blank →
/// `Some(None)` (none); text → `Some(Some(text))`.
fn instructions_field(body: &Map<String, Value>) -> Result<Option<Option<String>>, Failure> {
    match body.get("instructions") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(text)) => Ok(Some(Some(text.clone()))),
        Some(_) => Err(invalid("instructions must be text")),
    }
}

/// `checkCommand`, like `instructions`: absent → `None`; `null` or blank →
/// `Some(None)`; else the command as saved (`save::check_command`).
fn check_command_field(body: &Map<String, Value>) -> Result<Option<Option<String>>, Failure> {
    match body.get("checkCommand") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => save::check_command(text).map(Some).map_err(refused),
        Some(_) => Err(invalid("checkCommand must be text")),
    }
}

fn optional_string(body: &Map<String, Value>, key: &str) -> Result<Option<String>, Failure> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid(format!("{key} must be text"))),
    }
}

fn optional_bool(body: &Map<String, Value>, key: &str) -> Result<Option<bool>, Failure> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid(format!("{key} must be true or false"))),
    }
}

/// `scheduleID`, a valid task id.
fn schedule_id(body: &Map<String, Value>) -> Result<String, Failure> {
    body.get("scheduleID")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| schedules::is_valid_id(id))
        .map(str::to_owned)
        .ok_or_else(|| invalid("valid scheduleID required"))
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure::new(400, codes::INVALID_REQUEST, message)
}

fn gone(schedule_id: &str) -> Failure {
    Failure::new(404, codes::UNKNOWN_TASK, unknown_task_message(schedule_id))
}

/// A task that is not stored, as every schedules refusal words it: these
/// routes and the scheduler's Run now answer.
pub fn unknown_task_message(schedule_id: &str) -> String {
    format!("no Scheduled Task {schedule_id}; it may have been deleted")
}

fn entry_id(entry: &Value) -> Option<&str> {
    entry.get("id").and_then(Value::as_str)
}

/// A stored entry as every reader decodes it.
fn decode(entry: &Map<String, Value>) -> Result<Schedule, Failure> {
    schedules::schedules_from_value(Some(&Value::Array(vec![Value::Object(entry.clone())])))
        .pop()
        .ok_or_else(|| Failure::new(500, codes::INTERNAL, "the Scheduled Task does not read"))
}

/// `{"schedule": <row>}` for an entry as saved, as the list route lists it,
/// with the next run the Host will publish for it: until the worker's next
/// sweep the disk still holds none (a new task) or an older Trigger's.
fn saved_row(
    workspace: &Workspace,
    host: &dyn ScheduleHost,
    entry: &Value,
) -> Result<Value, Failure> {
    let entry = entry.as_object().ok_or_else(|| {
        Failure::new(
            500,
            codes::INTERNAL,
            "the saved Scheduled Task is not an object",
        )
    })?;
    let schedule = decode(entry)?;
    // A clock that will not read counts as none, as the scheduler restarts it.
    let clock = TaskStore::open(&workspace.root, &schedule.id)
        .and_then(|store| store.clock())
        .unwrap_or_default();
    let next_run = host.next_run(&schedule, &clock).map_or(
        Value::Null,
        |next| json!({ "at": next.at, "atMs": next.at_ms }),
    );
    let mut row = super::row_at(schedule, &workspace.root);
    row["nextRun"] = next_run;
    Ok(json!({ "schedule": row }))
}

/// Where the routes read and write: this workspace (`app-state.json`,
/// announced on the state bus) or a private pair of paths.
pub(super) struct Workspace {
    /// `None`: the workspace's own `app-state.json`.
    state: Option<PathBuf>,
    root: PathBuf,
}

impl Workspace {
    fn current() -> Self {
        Self {
            state: None,
            root: crate::schedule_store::schedules_root(),
        }
    }

    #[cfg(test)]
    pub(super) fn at(state: &std::path::Path, root: &std::path::Path) -> Self {
        Self {
            state: Some(state.to_path_buf()),
            root: root.to_path_buf(),
        }
    }

    fn load(&self) -> Result<Value, Failure> {
        match &self.state {
            None => crate::app_state::load(),
            Some(path) => crate::app_state::load_for_edit_at(path),
        }
        .map_err(|error| {
            Failure::new(
                500,
                codes::INTERNAL,
                format!("could not read Scheduled Tasks: {error}"),
            )
        })
    }

    /// The task's raw entry, read without the flock: a write route refuses
    /// an unknown task before it takes the lock or needs the Host.
    fn stored_entry(&self, schedule_id: &str) -> Result<Map<String, Value>, Failure> {
        let state = self.load()?;
        let list = state.get("schedules").and_then(Value::as_array);
        save::entry(list.map_or(&[], Vec::as_slice), schedule_id)
            .cloned()
            .ok_or_else(|| gone(schedule_id))
    }

    /// Load → change the `schedules` list → save, under the flock (and
    /// announced, for the workspace's own file). A refusal saves nothing.
    fn edit<T>(
        &self,
        change: impl FnOnce(&mut Vec<Value>) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut refused = None;
        let mutate = |state: &mut Map<String, Value>| {
            let list = save::schedules_list_mut(state)?;
            change(list).map_err(|failure| {
                let message = failure.message.clone();
                refused = Some(failure);
                message
            })
        };
        let saved = match &self.state {
            None => crate::app_state::edit(mutate),
            Some(path) => crate::app_state::edit_at(path, mutate),
        };
        saved.map_err(|error| {
            refused
                .take()
                .unwrap_or_else(|| Failure::new(500, codes::INTERNAL, error))
        })
    }
}

#[cfg(test)]
mod tests;
