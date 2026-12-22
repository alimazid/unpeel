# Inbox items wait in a batch window unless they are immediate

**Status:** accepted (2026-12-22)

## Context

Every Inbox paste starts a Router turn, and each turn re-reads the Router's
whole context. Items that arrive a minute apart start separate turns, so the
Router pays for a full re-read to learn one small thing (#94). Of the Super
Agent's 1,201 gaps between batches from 9 Nov to 21 Dec, 447 were 2 minutes
or less. A report's status can't tell an item the Router or the user is
waiting on from an FYI: a Run that relays the user's answers sends them as
`done`, like any finished work.

## Decision

An Inbox item is delivered at one of three speeds:

- **Immediate:** goes out at once with everything pending, after the 2 s
  burst debounce (at most 30 s after the oldest immediate item). This
  covers:
  - a report the sender marks `deliver: "now"` (`unpeel report --now`);
  - a `blocked` report and a report with questions;
  - any message, task or handover;
  - every watchdog item, an unexpected exit included;
  - the health check's Host reports;
  - a Worker's "needs input" notice.
- **Windowed:** waits until the oldest wake item has waited
  `supervisor_inbox_window_seconds` (default 120, 0 to 600; 0 is the old
  2 s / 30 s debounce). This covers every other wake item: `done` and
  `update` reports, and the other lifecycle notices. The hold word is
  `window`.
- **Ride-along:** unchanged. These go with the next batch, or are promoted
  by age (#83), which makes them due at once.

The classification is one function over a stored item
(`InboxItem::is_immediate`). The marker is stored on the item
(`deliver_now`), so a Host restart keeps it; items stored before this change
read as not marked. A report that asks questions is marked too, because its
questions are stored only in its body. `deliver: "now"` also makes an
`update` or `progress` report wake its target. An unknown `deliver` value is
ignored, never an error, so a later value is safe to send to this Host. The
window never holds back what the user types, because that never passes
through the Inbox. The health check counts a windowed delivery as due only
once the window ends.

## Considered Options

- **Infer urgency from status:** rejected. Answers relayed for the user
  arrive as `done`.
- **Infer urgency from the sender or its label:** rejected. Session ids
  change, and labels are free text.
- **Debounce on quiet only** (deliver once nothing new arrived for N s):
  rejected. A steady trickle would never go out, and a lone item would wait
  the full quiet time anyway.
- **A window for the Router's Inbox only:** rejected. One rule for every
  Inbox is simpler, and the items other Inboxes get (tasks, messages) are
  immediate anyway.

## Consequences

A lone `done` report reaches the Router up to the window later than before.
A sender that needs speed must say so with `deliver: "now"`, and it can do
that only after its Host has this change: the `sessions` tool's input
schema rejects unknown arguments, so an older Host refuses the call. The
window must stay below the health check's 15-minute "delivery due" limit,
which is why the setting caps at 600 s. Test Hosts in the PTY matrix run
with the window at 0 unless a case sets it, so cases that wait on a `done`
report keep their timing.
