//! Check 5: the Router's Inbox.

use super::*;

fn pending(oldest_at: u64, oldest_wake_at: Option<u64>) -> PendingStats {
    PendingStats {
        items: 1,
        wake: oldest_wake_at.is_some(),
        oldest_at: Some(oldest_at),
        oldest_wake_at,
        // Due at once, whatever the batch window (#94).
        oldest_immediate_at: oldest_wake_at,
        newest_at: Some(oldest_at),
    }
}

#[test]
fn a_wake_item_undelivered_for_fifteen_minutes_alerts_the_mac() {
    let facts = router(true, pending(T0, Some(T0)));
    // The check has watched the Router run since before the item.
    let state = checks(
        &router(true, PendingStats::default()),
        HealthState::default(),
        &[T0 - MIN],
    )
    .0;
    let (state, raised) = checks(&facts, state, &[T0 + 10 * MIN]);
    assert!(raised.is_empty(), "{raised:?}");
    let (_, raised) = checks(&facts, state, &[T0 + 15 * MIN, T0 + 20 * MIN]);
    assert_eq!(raised.len(), 1, "{raised:?}");
    let alert = &raised[0].1;
    assert_eq!(alert.check, Check::InboxUndelivered);
    assert_eq!(alert.session_id.as_deref(), Some("router-1"));
    assert_eq!(
        alert.text,
        "Health check: the Super Agent's Inbox (Session id:router-1) has had items due for \
         delivery for 15 min (the Host holds them: busy)."
    );
    assert!(!alert.check.to_router() && alert.check.to_mac());
}

#[test]
fn ride_along_items_are_due_once_promoted() {
    let running = checks(
        &router(true, PendingStats::default()),
        HealthState::default(),
        &[T0 - MIN],
    )
    .0;
    let facts = router(true, pending(T0, None));
    // Promoted at 15 min, late 15 min after that.
    let (state, raised) = checks(&facts, running, &[T0 + 15 * MIN, T0 + 25 * MIN]);
    assert!(raised.is_empty(), "{raised:?}");
    let (_, raised) = checks(&facts, state, &[T0 + 30 * MIN]);
    assert_eq!(raised.len(), 1, "{raised:?}");
    // A wake item queued after an old ride-along one is due from its own time.
    let mixed = router(true, pending(T0, Some(T0 + 5 * MIN)));
    let running = checks(
        &router(true, PendingStats::default()),
        HealthState::default(),
        &[T0 - MIN],
    )
    .0;
    let (_, raised) = checks(&mixed, running, &[T0 + 20 * MIN]);
    assert_eq!(raised.len(), 1, "{raised:?}");
}

#[test]
fn an_item_the_batch_window_holds_is_due_only_once_the_window_ends() {
    let running = checks(
        &router(true, PendingStats::default()),
        HealthState::default(),
        &[T0 - MIN],
    )
    .0;
    let windowed = PendingStats {
        oldest_immediate_at: None,
        ..pending(T0, Some(T0))
    };
    let facts = router(true, windowed);
    let facts = Facts {
        router: facts.router.map(|router| RouterFacts {
            inbox_window_ms: 10 * MIN,
            ..router
        }),
        ..facts
    };
    // Due at T0 + 10 min, so late only at T0 + 25 min.
    let (state, raised) = checks(&facts, running, &[T0 + 15 * MIN, T0 + 24 * MIN]);
    assert!(raised.is_empty(), "{raised:?}");
    let (_, raised) = checks(&facts, state, &[T0 + 25 * MIN]);
    assert_eq!(raised.len(), 1, "{raised:?}");
}

#[test]
fn the_inbox_is_not_late_while_the_router_is_down_or_just_back() {
    let stuck = pending(T0, Some(T0));
    // Down: check 4 speaks, not check 5.
    let (state, raised) = checks(
        &router(false, stuck),
        HealthState::default(),
        &[T0 + 30 * MIN],
    );
    assert_eq!(
        raised
            .iter()
            .map(|(_, alert)| alert.check)
            .collect::<Vec<_>>(),
        vec![Check::RouterDown]
    );
    // Back at T0 + 35: its Inbox counts from then.
    let back = router(true, stuck);
    let (state, raised) = checks(&back, state, &[T0 + 35 * MIN, T0 + 45 * MIN]);
    assert!(raised.is_empty(), "{raised:?}");
    let (_, raised) = checks(&back, state, &[T0 + 50 * MIN]);
    assert_eq!(
        raised
            .iter()
            .map(|(_, alert)| alert.check)
            .collect::<Vec<_>>(),
        vec![Check::InboxUndelivered]
    );
}
