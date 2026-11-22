# A Run starts only after the Host has been awake for a minute

**Status:** accepted (2026-11-22)

## Context

ADR 0004 has the Host fire Scheduled Tasks without ever waking the Mac:
"a Trigger missed while the Mac slept … fires once when it's back". On
battery, though, a sleeping Mac dark-wakes about every 15 minutes, for
2 s at the median and never more than 46 s in the week we looked at. The
Host's tick runs in those windows, so it fired the due occurrence there.
Its agent then found no network (ENOTFOUND), or froze mid-turn when the
Mac went back to sleep. In #90, all 27 Runs that died on an API error and
could be matched to the power log had started in a dark wake on battery.
None failed after a full wake. All 14 Runs that started in a dark wake on
AC succeeded, because on AC a dark wake lasts long enough to work (one
lasted 16 hours).

## Decision

The scheduler starts a Run only once the Host has been awake for 60 s in
a row since its last sleep. That covers an occurrence's Run and a Retry
(ADR 0017). Run now is the user's own request and is not held.

The Host notices a sleep from its own clocks. Between two ticks it
compares how far the wall clock moved with how far a monotonic clock
that stops during sleep moved. That clock is `CLOCK_UPTIME_RAW` on macOS
and `CLOCK_MONOTONIC` on Linux, which is what Rust's `Instant` reads
today. When the wall clock got ahead by more than a small tolerance, the
machine slept in between. A late or missed tick moves both clocks
together, so it is never mistaken for a sleep, however long the gap. A
Host start is not a wake.

A due occurrence held this way is never skipped for it. It starts once
the minute has passed, marked late like any Run that starts more than
2 minutes after its time. The health check does not count a held
occurrence as a missed fire.

## Considered Options

- **Never start a Run in a dark wake**, read from macOS power state.
  Rejected: it would hold the Runs that work today with the lid closed on
  AC, and it is macOS-only.
- **Probe the network before firing.** Rejected: a reachable path during
  a 2 s wake says nothing about the minutes a turn needs, and probing a
  provider's API host is provider-specific code outside `runtimes/`.

## Consequences

On battery with the lid closed, a due Run now waits until the Mac is
really awake. It would have failed anyway. On AC, Runs start as before,
after one minute. "When it's back" in ADR 0004 now means the Host has
been awake for a minute.
