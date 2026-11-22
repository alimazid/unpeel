# An agent's error report fails its Run, and the Host retries it

**Status:** accepted (2026-11-22)

## Context

When a turn ends on an API error, Claude Code reports it over the Program
Status Protocol as `state=error`, with the error text as its message. The
Host showed that as idle, so the agent Run was recorded `done`, with the
error as its snippet. In six days, 36 Runs across 9 tasks ended this way
("Can't reach the API server", "Your computer went to sleep
mid-response"). None of them was retried, alerted on, or marked failed,
and a task's own report never arrived (#90).

## Decision

- **Failed.** An agent Run whose program reports `error` for the turn
  after its instructions ends `failed`, with the program's message as
  its reason. The Session's activity stays idle, as Controllers see it
  today. Only the Run line changes.
- **Retried as a new Run.** A Run that failed this way gets a Retry. The
  Retry is a new Run of the same occurrence, in a new Session, and its
  line names the Run it retries and its attempt number. The failed
  attempt's Session is stopped like any Superseded Run, and its output is
  kept (ADR 0006).
- **Bounded.** An occurrence gets at most 3 attempts: the first and
  2 Retries. A Retry starts at least 5 minutes after the previous attempt
  ended, and only after the Host has been awake for a minute (ADR 0016).
  Any program-reported error is retried. Provider messages are not
  parsed, so an error a Retry can't fix just uses up its attempts. A
  Retry starts only while the failed attempt is still the task's latest
  Run: the next occurrence, or a Run now, goes ahead instead of a pending
  Retry, never both.
- **No network probe.** "The network is back" means the wake rule and the
  spacing above. The Retry's own outcome is the probe.
- **Told once.** A failed attempt with a Retry pending says so in its
  snippet and reason (attempt n of 3). It raises no Mac banner and no
  health-check alert. The last attempt failing alerts the way a failure
  does today (ADR 0015). A Retry dropped for the next occurrence alerts
  nothing, because that newer Run now speaks for the task.
- The skip rule stays: an occurrence due while the latest Run, Retry
  included, is in progress is skipped.

## Considered Options

- **Resume the failed Session** by typing "continue" into it. Rejected:
  the Run log is append-only with one line per attempt, and the health
  check judges a failure by when its line was recorded. Reopening a
  failed line breaks both.
- **Retry only network errors**, read from the error text. Rejected: that
  text is provider-specific, and the attempt bound already caps what a
  hopeless Retry costs.

## Consequences

A Retry does the task again from the top, so a task's instructions
should tolerate a rerun, for example by checking what an earlier attempt
already posted. Runtimes that
don't speak the Program Status Protocol keep today's outcome. Script
Runs keep their exit code as their outcome, and only ADR 0016's wake rule
applies to them.
