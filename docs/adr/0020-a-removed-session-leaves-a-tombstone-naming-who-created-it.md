# A removed Session leaves a tombstone naming who created it

**Status:** accepted (2026-12-23)

## Context

Removing a Session deletes its folder, and with it the Worker marker that
names its Router. Afterwards nothing tells "removed" from "never existed".
The Super Agent closes Workers the Host already removed (by the stopped-
Session sweep or by the user), and each close fails with "Unknown session
id": 32 of its 117 tool errors in 43 days (#100).

## Decision

Every removal of a Session that has a creator (`spawned_by`) or a Worker
marker writes a tombstone `{session_id, spawned_by, router_id, removed_at,
removed_by}` to one ledger file in the workspace home
(`session-tombstones.json`), under an exclusive flock on `<file>.lock`,
before the Session's files go and before the removal's own Lifecycle
announcement on the state bus (which covers it; no new channel).
`removed_by` is `user` (the Controller's Remove, `unpeel rm`), `cleanup`
(the retention sweep, and an exited App companion the Host replaces) or
`close`. Tombstones are kept 7 days, at most 1,000, pruned on write; a
missing or unreadable ledger reads as empty and never fails a removal.

`close`, and the Router's `stop`, of an id with no manifest whose tombstone
names the caller as owner (the marker's `router_id` for the Router,
`spawned_by` otherwise) succeed with a note that it was already removed, by
whom and when, and hand back any Inbox items still queued for it. No
tombstone keeps the "Unknown session id" error; another owner's tombstone
gets the not-yours refusal. A tombstone never shows in lists, never raises
a notice, and a live manifest always wins over it. A Router Resume moves
`router_id` to the new id, as it moves Worker markers; `spawned_by` never
moves, since a resumed caller loses removal rights over what it created.

## Considered Options

- **Treat every unknown id as already closed.** Rejected: a typo and
  another agent's Session would succeed too, and "not yours" would stop
  meaning anything.
- **Keep the removed Session's folder (or its marker) until the sweep
  forgets it.** Rejected: removal means the folder is gone, and the
  retention sweep and the Controllers count folders as Sessions.
- **Record who ran each `close`.** Not needed for the decision: the note
  says "by a sessions close", which is true whoever closed it.

## Consequences

- One more shared file in the home, bounded in size and age.
- Closing a Session that is already gone becomes a success, so agents don't
  have to treat removal by the sweep as an error.
- Ownership questions about a removed Session are answerable for 7 days,
  then fall back to "Unknown session id".
- Pseudo-creators (`cli`, `schedule:<id>` for Runs) are recorded like any
  `spawned_by`. No caller can match them, so they only take ledger slots,
  which the 1,000 cap bounds.
