# A Scheduled Task's check command decides whether its agent starts

**Status:** accepted (2026-12-23)

## Context

Most sweep Runs start a full agent only to find nothing new: 178 of 293 in
six weeks, and one sweep found nothing in 49 of 53 Runs (#96). Reading
whether there is anything new usually needs no model: a GitHub or Microsoft
Graph query with a time filter answers it. The Host's Health Check alerts
the Router on a skipped Run, so an empty Run can't simply be `skipped`.

## Decision

A task on an Agent Preset may name `check_command`. Before each Run's agent
starts (after the awake gate), the Host runs it in the user's login shell in
the task's Project folder, with no Session, for at most 5 minutes. Exit 0
means work found: the agent starts, and the check's stdout (cut at 8,000
characters) is appended to the instructions. Exit 1 means nothing new: the
Run gets the new status `no_work` and no Session. Anything else, a signal or
the timeout fails the Run, which gets the usual Retry (ADR 0017) that runs
the check again. Run now skips the check. `no_work` is never a Health Check
finding and never notifies. The Host keeps no watermark; checks keep their
own state.

## Consequences

- Empty Runs cost a shell command, not an agent.
- A check that can't see a source (one only an agent's connector reads)
  needs its own floor, such as exiting 0 once a day.
- Older readers show `no_work` as a raw word.
- The exit codes are a contract users write scripts against: change them
  only additively.
- A `no_work` Run is a healthy outcome: like a done Run, it ends a task's
  failure episode in the Health Check, so the next failure alerts again.
