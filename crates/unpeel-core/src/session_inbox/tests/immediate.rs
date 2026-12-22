//! Fork-only (#94): which items skip the batch window, and the stored mark.

use super::*;

/// #94: what goes out at once, past the batch window. Each row is queued
/// and read back from disk, so the marker is what a restarted Host sees.
#[test]
fn an_item_is_immediate_when_someone_is_waiting_on_it() {
    let (_tmp, store) = store();
    let from_worker = |kind, status: Option<&str>| NewItem {
        kind,
        status: status.map(str::to_owned),
        ..report("w1", "r")
    };
    let rows: Vec<(&str, NewItem, bool)> = vec![
        (
            "a done report",
            from_worker(ItemKind::Report, Some("done")),
            false,
        ),
        (
            "an update report that wakes",
            from_worker(ItemKind::Report, Some("update")),
            false,
        ),
        (
            "a blocked report",
            from_worker(ItemKind::Report, Some("blocked")),
            true,
        ),
        (
            "a done report marked deliver now",
            NewItem {
                deliver_now: true,
                ..report("w1", "answers")
            },
            true,
        ),
        ("a message", from_worker(ItemKind::Message, None), true),
        ("a task", from_worker(ItemKind::Task, None), true),
        ("a handover", from_worker(ItemKind::Handover, None), true),
        (
            "a Host report (the health check)",
            NewItem {
                sender: Sender::Host,
                ..report("w1", "a Run failed")
            },
            true,
        ),
        (
            "a watchdog alarm",
            NewItem {
                kind: ItemKind::Watchdog,
                ..host_notice("w1", "stalled", None)
            },
            true,
        ),
        (
            "an unexpected exit",
            NewItem {
                kind: ItemKind::Watchdog,
                ..host_notice("w1", "exited_unexpectedly", None)
            },
            true,
        ),
        (
            "a Worker waiting for input",
            host_notice("w1", "needs_input", None),
            true,
        ),
        (
            "a Worker finished",
            host_notice("w1", "finished", None),
            false,
        ),
        (
            "a Worker compacted",
            host_notice("w1", "compacted", None),
            false,
        ),
        // Ride-along items keep their own timing, whatever they are.
        (
            "a task moved over to ride along",
            NewItem {
                priority: Priority::RideAlong,
                ..from_worker(ItemKind::Task, None)
            },
            false,
        ),
        (
            "a ride-along report marked deliver now",
            NewItem {
                priority: Priority::RideAlong,
                deliver_now: true,
                ..progress("w1", "halfway")
            },
            false,
        ),
    ];
    for (name, new, immediate) in rows {
        let queued = store.enqueue("router", new, 1).unwrap();
        let stored = store.item("router", &queued.item_id).unwrap().unwrap();
        assert_eq!(stored.is_immediate(), immediate, "{name}");
    }
}

#[test]
fn an_item_stored_before_the_marker_reads_as_not_marked() {
    let (_tmp, store) = store();
    let queued = store.enqueue("router", report("w1", "r"), 1).unwrap();
    let path = store
        .root
        .join("router/pending")
        .join(format!("{}.json", queued.item_id));
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(
        !stored.contains("deliver_now"),
        "unmarked items stay as they were: {stored}"
    );
    let item = store.item("router", &queued.item_id).unwrap().unwrap();
    assert!(!item.deliver_now && !item.is_immediate());
    let marked = store
        .enqueue(
            "router",
            NewItem {
                deliver_now: true,
                ..report("w1", "r")
            },
            2,
        )
        .unwrap();
    let listed = store.list("router").unwrap();
    let header = listed
        .pending
        .iter()
        .find(|h| h.id == marked.item_id)
        .unwrap();
    assert!(header.deliver_now, "sessions inbox shows the marker");
}

#[test]
fn pending_stats_spot_the_oldest_immediate_item() {
    let (_tmp, store) = store();
    store.enqueue("router", report("w1", "done"), 100).unwrap();
    assert_eq!(store.pending_stats("router").oldest_immediate_at, None);
    let blocked = NewItem {
        status: Some("blocked".into()),
        ..report("w2", "stuck")
    };
    store.enqueue("router", blocked.clone(), 300).unwrap();
    store.enqueue("router", blocked, 500).unwrap();
    let stats = store.pending_stats("router");
    assert_eq!(
        (stats.oldest_wake_at, stats.oldest_immediate_at),
        (Some(100), Some(300))
    );
}
