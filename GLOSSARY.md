# Unpeel (fork)

The fork's Mac workspace for running CLI agents, with VS Code-style views of
the project around the terminal, a Super Agent that coordinates other agents,
and Scheduled Tasks that start agents on their own. This glossary covers the
fork-only features; the shipped product
vocabulary (Host, Controller, Session, Project) is in `AGENTS.md`.

## Language

### Explorer

**Explorer Root**:
The folder the EXPLORER shows: the selected Session's worktree if it has
one, otherwise its Project's root. The Git views read its repository, or
the Nested Repository in use when it is not one. Local Hosts only.
_Avoid_: workspace folder, repo root

**File Operation**:
A change the EXPLORER makes to the working tree on the user's behalf: new
file or folder, rename, duplicate, move, copy, or Move to Trash. Acts as
Finder does, never through git, and is always undoable.
_Avoid_: file action, file command, edit

**Operation History**:
The undo and redo stacks of File Operations for one Explorer Root, kept for
the life of the app. ⌘Z in the EXPLORER walks it.
_Avoid_: undo stack, undo manager

**Draft Row**:
The temporary row with a name field that New File… or New Folder… inserts
into the tree; committing it creates the item, Escape removes it.
_Avoid_: placeholder row, new-item row

**Collision Prompt**:
The question a paste, drop or move asks when a name already exists in the
destination: Replace, Keep Both, or Skip, optionally for all items.
_Avoid_: overwrite dialog, conflict dialog

**Transfer**:
A paste or drop that copies more than about 50 MB or 200 items. It copies
out of sight first, showing a progress row with Cancel in the EXPLORER,
then puts everything in place as one undo step; cancelled or failed, it
leaves nothing behind and records nothing.
_Avoid_: copy job, background copy, progress task

### Git

**Git Status Decoration**:
The letter and colour on an EXPLORER row giving the file's git state
(modified, added, untracked, deleted, renamed, copied, conflicted); a folder
carries the strongest state among its descendants.
_Avoid_: git badge, git marker, git icon

**Git History**:
The read-only GIT HISTORY sidebar section: the commit log of the Explorer
Root's repository, with each commit expandable to its message and changed
files.
_Avoid_: git graph, source control, history pane, git log view

**History Branch Filter**:
The choice of which branch's commits Git History lists. It never changes the
working tree.
_Avoid_: branch selector, branch picker, branch switcher

**Nested Repository**:
A git repository in a folder inside an Explorer Root that is not itself a
repository. Git History and the Git Status Decorations follow the one in
use: chosen in Git History or with the EXPLORER's Use as Git Repository,
remembered per Explorer Root, and used without asking when it is the only
one found (up to two levels down). Never offered when the Explorer Root is
a repository.
_Avoid_: subrepo, child repo, submodule

**Checked-out Branch**:
The branch HEAD points to in the Explorer Root's working tree, shown in the
Git History header with its ahead/behind counts. It changes only through git
itself (an agent, the user's shell, or a new worktree), never through Git
History.
_Avoid_: current branch, active branch

### Scheduled Tasks

**Scheduled Task**:
A user's standing instruction to start a Session from a preset in a Project
each time its Trigger comes due and, for an Agent Preset, to give the agent
the task's instructions once it is ready. The Host keeps and fires it, app
open or not. The CLI and code call it a *schedule*.
_Avoid_: cron job, routine, automation, scheduled agent

**Trigger**:
When a Scheduled Task comes due: hourly, daily, on weekdays, weekly, once,
or by a cron expression, read on the Host's local wall clock. Each task has
exactly one.
_Avoid_: schedule (for the timing), timer, cadence

**Agent Preset**:
A preset whose command starts an agent runtime Unpeel recognises and can
tell is ready for input at launch, with or without its integration
installed. Only an Agent Preset takes a Scheduled Task's
instructions; any other preset (a script, a plain command) just runs.
_Avoid_: AI preset, agent command

**Run**:
One time a Scheduled Task came due and what came of it: done, needs you,
failed to start, failed, skipped, or nothing new, and "late" when it
started well after its time. A task with a check command runs it before
each Run's agent: "nothing new" is a Run whose check found no work, so no
agent started, and a check that fails fails its Run. Most Runs have a
Session; a skipped, nothing-new or failed-before-launch Run does not. An agent Run is done at its first idle, then keeps following its
Session: its end and reply move with each later turn, and the Session's
last report rides on it (a blocked one needs you; a done one is final). An
agent Run whose agent reports an error is failed, and gets a Retry while
attempts remain.
_Avoid_: execution, job, instance, invocation

**Retry**:
A new Run of the same occurrence, started after an agent Run failed on
its agent's error report or its check, which it runs again. An occurrence has at most three attempts, and a
pending Retry gives way to any newer Run of the task.
_Avoid_: rerun, re-attempt, resume

**Superseded Run**:
A Run of a Scheduled Task that is no longer the task's latest, whose Session
is not pinned, busy, or waiting on you. Session lists hide it; it stays
reachable from the task's history.
_Avoid_: old Run, stale Run

### Super Agent

**Router**:
An agent Session the user made a Super Agent from the sidebar: it holds the
Create & remove role and coordinates work instead of doing it, starting
Workers in the Projects where the work belongs. A workspace has at most one.
The app calls it a **Super Agent**; the docs and code call it the Router.
_Avoid_: orchestrator, lead, coordinator

**Worker**:
A Session doing one task for the Router: one the Router started (other than
a plugin panel) or one the user handed over. It reports to the Router, and
the Router stops it when its work is done. A Worker the user restarts
becomes the user's again until handed over.
_Avoid_: child, sub-agent, helper

**Hand-over**:
The user giving one of their agent Sessions to the Router, which makes it a
Worker; the Session summarises its conversation into the Router's Inbox so
the Router can carry on from there.
_Avoid_: handoff (in Unpeel that means restart-with-resume), adoption,
delegation

**Inbox**:
The messages waiting for one Session: its Workers' reports and Unpeel's
alerts about them. They arrive together as one batch when the Session is
idle and nobody is typing into it. A Worker reaches its Router only through
the Router's Inbox; so does a Run's report, with no approval prompt.
_Avoid_: queue, mailbox, message buffer

**Batch Window**:
How long an Inbox holds items nobody is waiting on (a finished report, a
Worker's Finished notice) so that items close together arrive as one batch:
two minutes by default. An **immediate** item, one someone is waiting on (a
question, a block, a task, an alert, or a report marked `deliver: "now"`),
ends the wait and takes everything pending with it.
_Avoid_: debounce (the 2-second wait for a burst to settle), delay, throttle

**Health Check**:
The Host's look, every five minutes, for Scheduled Tasks and a Router that
went wrong without anyone being told: a failed or skipped Run, a Run left
waiting or blocked, a missed fire, a stopped Router, an Inbox that is not
delivering. Each problem is told once, to the Router's Inbox and as a Mac
notification, and again only after it cleared and came back.
_Avoid_: watchdog (that is the Worker rules), monitor, heartbeat
