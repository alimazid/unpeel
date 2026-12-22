# A Worker's "needs input" reaches the Router once per wait

**Status:** accepted (2026-12-22)

## Context

The Host turned every change of a Router's Worker into a waiting state into
a wake notice for the Router (#93). A prompt that went away and came back
with nobody answering it woke the Router again, and so did each prompt the
user was already answering at the Worker. Each wake costs the Router a
turn, and its screen read shows nothing new.

## Decision

- **Once per wait, as the health check does (ADR 0015).** After a "needs
  input" notice for a Worker, a later prompt queues nothing until
  something reaches the Worker: a Router write, key or stop
  (`router-touch`), a user keystroke (the manifest's `last_input_at`), a
  prompt submit or Busy edge, a finish, or an exit. The next prompt after
  any of them is a new wait and raises a notice as before. A prompt the
  Router caused itself still raises nothing and does not count as told.
- **The wait's clocks span it.** A prompt back in the same wait keeps the
  wait's start, so the escalation to the user after
  `supervisor_escalate_minutes` and the watchdog's `blocked` alarm are timed
  from its first prompt and fire once for the whole wait. Without this, a
  prompt that comes and goes faster than the escalation time would reach
  the Router once and the user never.
- **A wait the user is handling rides along.** The user typed into the
  Worker within 10 s before the prompt (the window that marks a turn as
  the user's), and the Router has not touched the Worker since that
  keystroke: the notice keeps its text and waits for the Router's next
  wake batch.
- The Worker's own status is untouched: `sessions list` and the Worker
  cards show it waiting the whole time, and the user still hears nothing of
  a wait that went to the Router until it is escalated.

## Considered Options

- **A dedupe key per prompt text.** Rejected: the same prompt text after an
  answer is a new wait.
- **Suppress "needs input" whenever the Router answered the previous prompt
  recently.** Rejected: a new prompt after an answer is real, and the
  Router owns it.

## Consequences

The wait lives in the supervisor's memory, so a Host restart during a wait
may raise its notice once more. A run of separate prompts that the Router
answers one by one still raises one notice each.
