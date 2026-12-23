//! Fork-only (#100): unit tests for `session_tombstones`, against a temp
//! ledger, and the removal paths against this binary's private home.

use super::*;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn temp_ledger() -> (tempfile::TempDir, Ledger) {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::at(dir.path().join("session-tombstones.json"));
    (dir, ledger)
}

fn count(ledger: &Ledger) -> usize {
    ledger.load().tombstones.len()
}

fn tombstone(id: &str, removed_at: u64) -> Tombstone {
    Tombstone {
        session_id: id.into(),
        spawned_by: Some("creator".into()),
        router_id: None,
        removed_at,
        removed_by: RemovedBy::User,
    }
}

#[test]
fn a_tombstone_outlives_the_process_that_wrote_it() {
    let (dir, ledger) = temp_ledger();
    let worker = Tombstone {
        router_id: Some("router-1".into()),
        removed_by: RemovedBy::Cleanup,
        ..tombstone("w1", 10 * DAY_MS)
    };
    ledger.record(worker.clone(), 10 * DAY_MS).unwrap();

    let reopened = Ledger::at(dir.path().join("session-tombstones.json"));
    assert_eq!(reopened.find("w1", 10 * DAY_MS), Some(worker));
    assert_eq!(reopened.find("never-existed", 10 * DAY_MS), None);
    // The stored shape the brief names, nothing else.
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("session-tombstones.json")).unwrap())
            .unwrap();
    assert_eq!(
        raw["tombstones"][0],
        serde_json::json!({
            "session_id": "w1",
            "spawned_by": "creator",
            "router_id": "router-1",
            "removed_at": 10 * DAY_MS,
            "removed_by": "cleanup",
        })
    );
}

#[test]
fn a_session_keeps_one_tombstone_however_often_its_removal_runs() {
    let (_dir, ledger) = temp_ledger();
    ledger.record(tombstone("s1", 5), 5).unwrap();
    let again = Tombstone {
        removed_by: RemovedBy::Close,
        ..tombstone("s1", 9)
    };
    ledger.record(again.clone(), 9).unwrap();
    assert_eq!(ledger.find("s1", 9), Some(again));
    assert_eq!(count(&ledger), 1);
}

#[test]
fn tombstones_are_kept_seven_days() {
    let (_dir, ledger) = temp_ledger();
    let now = 30 * DAY_MS;
    ledger
        .record(tombstone("old", now - 8 * DAY_MS), now - 8 * DAY_MS)
        .unwrap();
    ledger
        .record(tombstone("edge", now - 7 * DAY_MS), now - 7 * DAY_MS)
        .unwrap();
    // Until the next write prunes it, an expired tombstone already reads as
    // gone: the Session is just unknown again.
    assert_eq!(ledger.find("old", now), None);
    assert!(ledger.find("edge", now).is_some());

    ledger.record(tombstone("new", now), now).unwrap();
    assert_eq!(
        count(&ledger),
        2,
        "the 8-day-old tombstone is pruned on write"
    );
    assert!(ledger.find("old", now - 8 * DAY_MS).is_none());
}

#[test]
fn the_ledger_keeps_at_most_a_thousand_dropping_the_oldest() {
    let (_dir, ledger) = temp_ledger();
    let now = 7 * DAY_MS;
    for n in 0..1_005u64 {
        ledger
            .record(tombstone(&format!("s{n}"), now + n), now + n)
            .unwrap();
    }
    assert_eq!(count(&ledger), 1_000);
    let latest = now + 1_004;
    for gone in 0..5 {
        assert_eq!(ledger.find(&format!("s{gone}"), latest), None, "s{gone}");
    }
    assert!(ledger.find("s5", latest).is_some());
    assert!(ledger.find("s1004", latest).is_some());
}

#[test]
fn a_missing_or_unreadable_ledger_reads_as_empty_and_is_rewritten() {
    let (dir, ledger) = temp_ledger();
    assert_eq!(ledger.find("s1", 1), None);

    std::fs::write(dir.path().join("session-tombstones.json"), b"{ not json").unwrap();
    assert_eq!(ledger.find("s1", 1), None);
    ledger.record(tombstone("s1", 1), 1).unwrap();
    assert!(ledger.find("s1", 1).is_some());
}

#[test]
fn a_resumed_router_keeps_answering_for_the_workers_removed_before() {
    let (_dir, ledger) = temp_ledger();
    let worker = |id: &str, router: &str| Tombstone {
        router_id: Some(router.into()),
        ..tombstone(id, 5)
    };
    ledger.record(worker("w1", "router-1"), 5).unwrap();
    ledger.record(worker("w2", "router-2"), 5).unwrap();
    // Resume gives the Router a new id; its Worker markers follow, and so
    // do its removed Workers' tombstones. Creators do not (upstream's rule).
    assert!(ledger.follow_router("router-1", "router-1b", 6).unwrap());
    assert_eq!(
        ledger.find("w1", 6).and_then(|found| found.router_id),
        Some("router-1b".into())
    );
    assert_eq!(
        ledger.find("w1", 6).and_then(|found| found.spawned_by),
        Some("creator".into())
    );
    assert_eq!(
        ledger.find("w2", 6).and_then(|found| found.router_id),
        Some("router-2".into())
    );
    // Nothing names the id: the ledger is left as it was.
    assert!(!ledger.follow_router("no-router", "other", 6).unwrap());
}

#[test]
fn a_write_waits_for_the_ledger_lock() {
    let (dir, ledger) = temp_ledger();
    let path = dir.path().join("session-tombstones.json");
    let held = crate::app_state::lock_exclusive(&path).unwrap();
    assert!(dir.path().join("session-tombstones.lock").exists());

    let writer = {
        let ledger = ledger.clone();
        std::thread::spawn(move || ledger.record(tombstone("s1", 1), 1))
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(
        ledger.find("s1", 1),
        None,
        "the write must wait for the lock"
    );
    drop(held);
    writer.join().unwrap().unwrap();
    assert!(ledger.find("s1", 1).is_some());
}

#[test]
fn only_a_session_with_a_creator_or_a_router_gets_a_tombstone() {
    assert_eq!(tombstone_for("s1", None, None, RemovedBy::User, 5), None);
    assert_eq!(
        tombstone_for("s1", None, Some("router-1"), RemovedBy::Cleanup, 5),
        Some(Tombstone {
            session_id: "s1".into(),
            spawned_by: None,
            router_id: Some("router-1".into()),
            removed_at: 5,
            removed_by: RemovedBy::Cleanup,
        })
    );
    assert_eq!(
        tombstone_for("s1", Some("agent-1"), None, RemovedBy::Close, 5)
            .map(|found| found.spawned_by),
        Some(Some("agent-1".into()))
    );
}

#[test]
fn the_note_says_who_removed_it_and_when() {
    for (removed_by, who) in [
        (RemovedBy::User, "by the user, "),
        (
            RemovedBy::Cleanup,
            "by the Host's stopped-Session cleanup, ",
        ),
        (RemovedBy::Close, "by a sessions close, "),
    ] {
        let note = Tombstone {
            removed_by,
            ..tombstone("w1", 1_766_500_000_000)
        }
        .already_removed("close");
        assert!(
            note.starts_with(&format!("Session w1 was already removed ({who}")),
            "{note}"
        );
        assert!(note.ends_with("); nothing to close."), "{note}");
        // A local date and clock, e.g. "2025-12-23 14:26".
        let when = note
            .trim_start_matches(&format!("Session w1 was already removed ({who}"))
            .trim_end_matches("); nothing to close.");
        assert_eq!(when.len(), "2025-12-23 14:26".len(), "{when}");
        assert!(when.starts_with("2025-12-2"), "{when}");
    }
}

/// A stopped Session in this binary's private home, as the Host leaves it.
fn exited_session(spawned_by: Option<&str>, router_id: Option<&str>) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let dir = crate::app_paths::app_sessions_root().join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = serde_json::json!({
        "session": {
            "id": id, "project_id": "p1", "label": "t", "command": "",
            "created_at": 1, "spawned_by": spawned_by,
        },
        "cwd": "/tmp", "state": "exited", "pid": null,
        "created_at": 1, "heartbeat_at": 1, "updated_at": 1,
    });
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    if let Some(router_id) = router_id {
        crate::supervision::write_worker_marker_in(
            &dir,
            &crate::supervision::WorkerMarker {
                router_id: router_id.into(),
                since: 1,
                origin: crate::supervision::WorkerOrigin::Created,
            },
        )
        .unwrap();
    }
    id
}

fn tombstones_for(id: &str) -> Vec<Tombstone> {
    Ledger::home()
        .load()
        .tombstones
        .into_iter()
        .filter(|tombstone| tombstone.session_id == id)
        .collect()
}

#[test]
fn every_removal_path_leaves_one_tombstone_naming_how() {
    let now = crate::supervision::now_ms();
    let removed = exited_session(Some("agent-1"), None);
    crate::session_ops::remove_session(&removed, RemovedBy::User).unwrap();
    let closed = exited_session(Some("router-1"), Some("router-1"));
    crate::session_ops::remove_session(&closed, RemovedBy::Close).unwrap();
    let swept = exited_session(None, Some("router-1"));
    assert!(crate::session_ops::remove_stopped_session(&swept).unwrap());

    for (id, spawned_by, router_id, removed_by) in [
        (&removed, Some("agent-1"), None, RemovedBy::User),
        (
            &closed,
            Some("router-1"),
            Some("router-1"),
            RemovedBy::Close,
        ),
        (&swept, None, Some("router-1"), RemovedBy::Cleanup),
    ] {
        assert!(!crate::app_paths::app_sessions_root().join(id).exists());
        let found = tombstones_for(id);
        assert_eq!(found.len(), 1, "{removed_by:?}: {found:?}");
        assert_eq!(found[0].spawned_by.as_deref(), spawned_by);
        assert_eq!(found[0].router_id.as_deref(), router_id);
        assert_eq!(found[0].removed_by, removed_by);
        assert!(found[0].removed_at >= now);
    }
}

#[test]
fn a_session_with_no_creator_and_no_router_leaves_no_tombstone() {
    let plain = exited_session(None, None);
    crate::session_ops::remove_session(&plain, RemovedBy::User).unwrap();
    assert!(!crate::app_paths::app_sessions_root().join(&plain).exists());
    assert!(tombstones_for(&plain).is_empty());
}
