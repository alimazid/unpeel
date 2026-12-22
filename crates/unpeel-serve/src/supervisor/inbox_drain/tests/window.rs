//! Fork-only (#94): the batch window, and the immediate items that skip it.

use super::*;

const WINDOW: u64 = 120_000;

/// A fixture with the default batch window (#94).
fn windowed_fixture() -> Fixture {
    let fx = fixture();
    fx.io.with(|world| world.config.inbox_window_ms = WINDOW);
    fx
}

fn queue(fx: &Fixture, new: NewItem, at: u64) {
    fx.store.enqueue("router", new, at).unwrap();
}

#[test]
fn two_done_reports_a_minute_apart_go_out_as_one_batch_after_the_window() {
    let mut fx = windowed_fixture();
    let idle = router(Status::Idle);
    report(&fx, "first result", T0);
    fx.step(&idle, T0 + 30_000);
    assert_eq!(fx.hold().as_deref(), Some("window"));
    report(&fx, "second result", T0 + 60_000);
    fx.step(&idle, T0 + WINDOW - 1);
    assert!(fx.pastes().is_empty());
    assert_eq!(fx.hold().as_deref(), Some("window"));

    fx.step_and_settle(&idle, T0 + WINDOW);
    let pastes = fx.pastes();
    assert_eq!(pastes.len(), 1, "{pastes:?}");
    assert!(pastes[0].contains("· 2 items ·"), "{}", pastes[0]);
}

#[test]
fn an_update_report_and_a_finished_notice_wait_for_the_window_too() {
    for (name, new) in [
        ("an update report", item("note", "update", Priority::Wake)),
        (
            "a finished notice",
            NewItem {
                sender: Sender::Host,
                kind: ItemKind::Lifecycle,
                about: Some("w1".into()),
                ..item("w1 finished", "finished", Priority::Wake)
            },
        ),
    ] {
        let mut fx = windowed_fixture();
        let idle = router(Status::Idle);
        queue(&fx, new, T0);
        fx.step(&idle, T0 + WINDOW - 1);
        assert!(fx.pastes().is_empty(), "{name}");
        assert_eq!(fx.hold().as_deref(), Some("window"), "{name}");
        fx.step_and_settle(&idle, T0 + WINDOW);
        assert_eq!(fx.pastes().len(), 1, "{name}");
    }
}

#[test]
fn a_report_marked_deliver_now_takes_everything_pending_after_the_debounce() {
    let mut fx = windowed_fixture();
    let idle = router(Status::Idle);
    report(&fx, "an older result", T0);
    progress(&fx, "a note", T0 + 1_000);
    fx.step(&idle, T0 + 10_000);
    assert_eq!(fx.hold().as_deref(), Some("window"));

    let answers = NewItem {
        deliver_now: true,
        ..item("the user's answers", "done", Priority::Wake)
    };
    queue(&fx, answers, T0 + 10_000);
    fx.step(&idle, T0 + 11_000);
    assert_eq!(fx.hold().as_deref(), Some("debounce"));
    fx.step_and_settle(&idle, T0 + 12_000);
    let pastes = fx.pastes();
    assert_eq!(pastes.len(), 1, "{pastes:?}");
    for summary in ["an older result", "a note", "the user's answers"] {
        assert!(pastes[0].contains(summary), "{summary}: {}", pastes[0]);
    }
}

#[test]
fn every_immediate_kind_goes_out_without_waiting_for_the_window() {
    let host = |kind, status: &str| NewItem {
        sender: Sender::Host,
        kind,
        about: Some("w1".into()),
        ..item(status, status, Priority::Wake)
    };
    let from_worker = |kind| NewItem {
        kind,
        status: None,
        ..item("words", "done", Priority::Wake)
    };
    let questions = NewItem {
        // `report_item` marks a report that asks questions.
        deliver_now: true,
        ..item("which db?", "update", Priority::Wake)
    };
    for (name, new) in [
        ("a blocked report", item("stuck", "blocked", Priority::Wake)),
        ("a report with questions", questions),
        ("a message", from_worker(ItemKind::Message)),
        ("a task", from_worker(ItemKind::Task)),
        ("a handover", from_worker(ItemKind::Handover)),
        ("a watchdog item", host(ItemKind::Watchdog, "stalled")),
        (
            "an unexpected exit",
            host(ItemKind::Watchdog, "exited_unexpectedly"),
        ),
        // The Host as sender is enough, whatever the status.
        ("a Host report", host(ItemKind::Report, "done")),
        (
            "a needs-input notice",
            host(ItemKind::Lifecycle, "needs_input"),
        ),
    ] {
        let mut fx = windowed_fixture();
        queue(&fx, new, T0);
        fx.step_and_settle(&router(Status::Idle), T0 + 2_000);
        assert_eq!(fx.pastes().len(), 1, "{name}");
    }
}

#[test]
fn a_promoted_ride_along_item_is_already_due() {
    let mut fx = windowed_fixture();
    progress(&fx, "halfway", T0);
    report(&fx, "just finished", T0 + 15 * MINUTE - 1_000);
    fx.step_and_settle(&router(Status::Idle), T0 + 15 * MINUTE);
    assert_eq!(fx.pastes().len(), 1);
}
