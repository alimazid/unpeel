//! What `unpeel schedules` prints: the task list and a Run's history line.

use serde_json::{json, Value};
use unpeel_core::schedule_store::TaskStore;
use unpeel_core::schedules::{Schedule, ScheduleRun};
use unpeel_serve::schedules::clock;
use unpeel_serve::schedules::trigger;

pub(super) fn list(json: bool) -> Result<(), String> {
    let schedules = unpeel_core::schedule_store::load_schedules()?;
    let rows: Vec<Value> = schedules.iter().map(schedule_json).collect();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        );
        return Ok(());
    }
    if schedules.is_empty() {
        println!("no Scheduled Tasks");
    }
    for (schedule, row) in schedules.iter().zip(&rows) {
        println!(
            "{}  {:24}  {:24}  {:8}  next {:19}  last {}",
            schedule.id,
            schedule.name.chars().take(24).collect::<String>(),
            trigger::describe(&schedule.trigger),
            if schedule.enabled {
                "enabled"
            } else {
                "paused"
            },
            row["next_run"].as_str().unwrap_or("-"),
            row["last_run"]["status"].as_str().unwrap_or("-"),
        );
        if let Some(check) = &schedule.check_command {
            println!("    check: {check}");
        }
    }
    Ok(())
}

pub(super) fn schedule_json(schedule: &Schedule) -> Value {
    let store = TaskStore::for_schedule(&schedule.id).ok();
    let clock_state = store.as_ref().and_then(|store| store.clock().ok());
    let latest = match store.as_ref().map(TaskStore::current_run) {
        Some(Ok(latest)) => latest,
        Some(Err(error)) => {
            eprintln!("warning: {}: {error}", schedule.id);
            None
        }
        None => None,
    };
    let next = trigger::next_run(
        schedule,
        &clock_state.unwrap_or_default(),
        &clock::system_zone(),
    )
    .map(|next| next.strftime("%Y-%m-%d %H:%M:%S").to_string());
    json!({
        "id": schedule.id,
        "name": schedule.name,
        "project_id": schedule.project_id,
        "preset_id": schedule.preset_id,
        "instructions": schedule.instructions,
        "check_command": schedule.check_command,
        "trigger": schedule.trigger,
        "enabled": schedule.enabled,
        "notify_when_done": schedule.notify_when_done,
        "created_at_ms": schedule.created_at_ms,
        "next_run": next,
        "last_run": latest.map(|run| json!({ "run_id": run.run_id, "status": run.status })),
    })
}

pub(super) fn run_line(run: &ScheduleRun) -> String {
    let mut line = format!(
        "{}  {:15}  {}",
        run.run_id,
        run.status.word(),
        run.scheduled_for.as_deref().unwrap_or("run now")
    );
    if let Some(phase) = run.phase.filter(|_| run.status.is_in_progress()) {
        line.push_str(&format!("  ({})", phase.word()));
    }
    if run.late {
        line.push_str("  late");
    }
    if run.needs_attention() {
        line.push_str("  needs attention");
    }
    if let Some(started) = run.started_at_ms.and_then(local_time) {
        line.push_str(&format!("  started {started}"));
    }
    if let Some(ended) = run.ended_at_ms.and_then(local_time) {
        line.push_str(&format!("  ended {ended}"));
    }
    if let Some(code) = run.exit_code {
        line.push_str(&format!("  exit {code}"));
    }
    if let Some(code) = run.check_exit_code {
        line.push_str(&format!("  check exit {code}"));
    }
    if let Some(session) = &run.session_id {
        line.push_str(&format!("  session {session}"));
    }
    if let Some(reason) = &run.reason {
        line.push_str(&format!("  ({reason})"));
    }
    if let Some(snippet) = &run.snippet {
        line.push_str(&format!("\n    {snippet}"));
    }
    if let Some(report) = &run.report {
        line.push_str(&format!(
            "\n    reported {}: {}",
            report.status, report.summary
        ));
    }
    line
}

fn local_time(ms: u64) -> Option<String> {
    clock::civil_at_ms(ms, &clock::system_zone())
        .map(|civil| civil.strftime("%Y-%m-%d %H:%M:%S").to_string())
}
