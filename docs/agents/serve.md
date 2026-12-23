<!-- Split out of the repo-root AGENTS.md (2026-08-31). The root AGENTS.md holds the map, hard rules, and invariants; this file is the full detail for its topic. -->

## Unpeel Host service (`unpeel serve`)

`unpeel serve` is the canonical UI-free Host lifecycle. The public product
name is **Unpeel Host service**; “supervisor” and “workspace worker” describe
its internal processes, not separate products. The implementation is
`crates/unpeel-serve`, and both public binaries enter it:

- `unpeel serve` is the documented CLI spelling;
- bundled `unpeel-host __serve__` is the native app/service-manager entry;
- `__serve_workspace__` is a private child-process argument and must never be
  documented as a user command.

The runtime is deliberately not one process with several mutable
`UNPEEL_HOME`s. Much of the shipped state contract resolves paths process-wide.
One process per workspace preserves that isolation while one supervisor gives
the machine, app, and service manager a single lifecycle.

### Process and ownership model

```text
Unpeel Host service                     one per user/machine
  ├─ workspace Host worker: Default     one per UNPEEL_HOME
  │    ├─ Session unpeel-host           one persistent PTY per Session
  │    └─ Session unpeel-host …
  ├─ workspace Host worker: Writing
  │    └─ Session unpeel-host …
  └─ workspace Host worker: Research

Mac app / local gateway
  └─ unpeel-attach → session.sock        terminal data plane per visible pane
```

The machine supervisor owns discovery, worker restart, and clean worker
shutdown. A workspace worker owns activity, hooks, approvals, the framed local
Host contract, pairing, Direct, Link, and its workspace serving lease. It does
**not** own Session PTYs: each Session remains a separate `unpeel-host`
`__session_host__` process with its own journal and control socket. The app
is a frontend; `unpeel-attach` continues to connect directly to a
Session's `session.sock` for the terminal byte stream.

Package boundaries are intentional:

- `crates/unpeel-serve` is the standalone UI-free Host runtime package. It
  contains workspace serving plus the machine/workspace supervision layer.
- `crates/unpeel-core` contains reusable state, protocol, Session, transcript,
  Browser and MCP domain implementations. Keeping those libraries
  below `unpeel-serve` lets Session hosts, gateways, tests, and future clients
  share one implementation without turning the supervisor into a monolith.
- `crates/unpeel-host` is the shipped multipurpose helper binary. In
  `__serve__` mode it launches `unpeel-serve`; in `__session_host__` mode one
  process owns one PTY; and each `__mcp__` invocation is a separate stdio MCP
  sidecar started by an agent client and scoped to its calling Session.
- `unpeel-attach` is only the direct terminal data plane.

MCP therefore belongs to the **Host architecture**, but not in the
machine-service process. Its stdio lifetime belongs to the agent client that
starts `unpeel-host __mcp__`; the implementation lives in
`unpeel-core::mcp_host`. Direct terminal reads and writes may use the same
per-Session artifacts and `session.sock` data plane as other Host-side tools.
Workspace policy, approvals, and semantic effects belong to the workspace
worker (with native capability adapters where required), so the MCP sidecar
must not become another long-lived Host authority. The Mac app is a
capability adapter and Controller, not a second MCP/serving engine; the
compatibility Swift Host was retired on 2026-09-03.

Controller-transport ownership now depends on the client generation:

1. for the native app, the Rust workspace worker owns pairing, Direct,
   Link, and the supervised TLS terminal streamer continuously—even while
   the app is open (every build and channel since 2026-09-03).

(The interactive terminal UI's compatibility Host path and its
development-gated loopback Controller path — `UNPEEL_DEV_LOCAL_HOST_CLIENT=1`,
which started/attached to the scoped or machine Host service before it could
create any compatibility hook, approval, pairing, Direct, or Link owner, using
the same `RemoteSessionBackend` over the worker's `host.sock` as the SSH
Controller while terminal output, input, and resize stayed on the direct
per-Session `session.sock` plane — were removed with the TUI on 2026-09-03.)

The Dev app advertises `X-Unpeel-Controller-Owner: serve` on its loopback
listener. The worker reads that explicit intent independently of the
connection-scoped platform adapter, so an adapter reconnect cannot bounce
Direct/Link ownership back to Swift. The private
`controller.transport.host-owned` adapter service supplies the same immediate
intent during registration but is never exposed as a public Host capability.
`serve.json.nativeAppOwnsControllers` records the effective compatibility
handoff result; it is `false` in the client-only path.

The native client-only migration is development-gated. In an explicitly
branded Unpeel Dev bundle, the app's own Local sidebar/projects/Sessions/preset
reads and the existing protocol-minor-8 lifecycle/organization verbs use its
workspace worker over `host.sock`, through the same `RemoteHostRuntime` used
for other Host scopes. This includes create, stop, remove,
restart/resume, rename, pin, move, and project/Session ordering. Once the
Local client starts, semantic effects fail closed during worker recovery;
an unavailable socket cannot silently reactivate the duplicate Swift engine.

The local gateway reaps completed connection workers on every accept-loop
iteration, including while idle. Only finished threads are joined; live
Controllers keep their existing sockets. Retaining completed `JoinHandle`s
until shutdown retained pthread stacks on macOS, so a Host running for days
could accumulate gigabytes of stack memory and time out new connections.
`host_gateway_churn.py` exercises 200 short-lived connections while keeping
one Controller connected and verifies stack reclamation on macOS.

Pairing and paired-device administration also use the live worker's reserved
local control route: begin/status/cancel, list sanitized devices, revoke, and
toggle per-device Link allowance. The app never constructs
`MobileRemoteServer`, starts `RemoteControlManager`, or owns
`RelayUplinkManager` in this path. `unpeel-attach` remains the direct terminal
data plane and the worker supervises exactly one `__remote__` TLS streamer.

### Direct `/mobile` transport: TLS with the Host certificate

The direct `/mobile` listener (`crates/unpeel-serve/src/mobile.rs`) binds all
interfaces on the persisted phone port and serves HTTP/1.1 **over TLS** with
the Host certificate — the same self-signed material under
`<home>/remote/tls/` that the `__remote__` WSS streamer serves
(`unpeel_core::remote_server::ensure_tls_material`). A Controller therefore
holds one fingerprint pin for both transports: the sealed pairing response and
`/mobile/bootstrap` carry it as `remoteServerCertificateFingerprint`
(advertised whenever the direct listener has it, streamer alive or not),
`serve.json.directCertificateFingerprint` publishes it for operators, and the
bootstrap capability `host.mobile.tls` (`protocol/host-capabilities-v1.json`,
protocol 1.15) tells a Controller the endpoint is TLS. Bootstrap and the
sealed pairing response also carry the additive `serverVersion` (the Host's
crate version, e.g. `"0.5.3"`), the phone's fallback signal when the
capability list is unavailable (`serverVersion >= 0.5.3` means TLS), and the
pairing response adds `directTLS: true`. Without loadable certificate
material there is no listener (fail closed); a cleartext-only server would
refuse every paired device anyway.

One port carries both transports during the client transition. Each accepted
socket is classified by peeking its first byte (`0x16` is a TLS ClientHello;
`Transport::Tls` / `Transport::Plaintext`), and the plaintext gate runs before
routing and before any token lookup: a cleartext request that presents an
`Authorization` header is answered `426 Upgrade Required`
(`Upgrade: TLS/1.3, HTTP/1.1`, `Connection: close`, body
`{"error":"use https"}`) and the token is never hashed or compared. Plaintext
may still reach `POST /mobile/pair`, whose exchange is sealed at the
application layer, so the QR-code pairing client and `unpeel pair` work
unchanged; every other plaintext request gets the 401/404 it always got. The
advertised endpoint string stays `http://<lan>:<port>/mobile` for the shipped
Controllers' parsers; a TLS-aware Controller connects HTTPS to that authority
with its pin. Phones on builds that still speak cleartext fall back to the
relay path, which is unaffected.

Proofs: `mobile.rs` unit tests (first-byte classification, the gate's truth
table, plaintext bearer → 426 end to end, TLS bearer past the gate, pairing on
both transports, a wrong pin never completing the handshake), the process
tests `serve_command.rs`, `remote_streamer_supervision_process.rs`, and
`local_gateway_process.rs` (pinned TLS clients via
`unpeel_core::remote_attach::pinned_client_config`), and the PTY matrix, whose
`mobile_request` helper pins the private home's certificate the way a phone
does (`crates/unpeel-cli/tests/harness.py`).

### Terminal streamer supervision

The worker owns the `unpeel-host __remote__` TLS/WSS streamer's whole
lifetime (`crates/unpeel-serve/src/remote_streamer.rs`, stepped from every
`HostRuntime::tick`), with the policy the compatibility Swift
`RemoteControlManager` had: an exit is detected with `try_wait`, the child is
respawned after 2 s, an exit within 10 s of launch counts as a rapid failure,
and five consecutive rapid failures give up until the paired-device set
changes (a fresh pairing or revocation is the user actively trying) or the
mobile server restarts. Before every spawn the pid named in `remote.json` is
checked with `pid_started_at`; only a proven-stale instance that is not the
worker's own child receives `SIGTERM` (never `pkill -f`), so a mobile-server
restart, ownership handoff, or Direct rebind leaves neither two streamers nor
none. Stopping the mobile server still kills and reaps the child. The state
is published additively as `serve.json.terminalStreamer`
(`state` = `live` | `restarting` | `gaveUp` | `unavailable`, plus `pid`,
`port`, `restarts`, `rapidFailures`, `lastExit`) and therefore inside
`unpeel serve status`; bootstrap already hides a dead streamer, so a phone on
a `gaveUp` Host falls back to long-poll instead of getting a dead WSS
endpoint. Every exit, respawn, stale reap, and give-up is a `host-worker`
trace line (`terminal streamer exited …`, `… respawned (pid …)`), so the next
investigation does not need `ps` archaeology. Process proof:
`crates/unpeel-host/tests/remote_streamer_supervision_process.rs` (kill the
live streamer under a running worker; crash-loop ceiling and retry on pairing
change through a shim `unpeel-host`).

### PTY core (default since 0.4.4; `UNPEEL_PTY_CORE=0` opts out)

The shared `unpeel-host __pty_core__` process hosts N Sessions in one
detached process (setsid, stdio null) instead of one `__session_host__` per
Session. Its on-disk contract is `$UNPEEL_HOME/pty-core.json`
(`{pid, pid_started_at, socket, host_build_id, protocol}`), a 0600
`pty-core.sock` speaking one newline-delimited JSON request per connection
(`ping`, `launch`, `shutdown`), and a single-instance flock on
`pty-core.lock` (a second core exits 0 at once). Manifests, `session.sock`,
`output.bin`, the attach protocol, and hook env are byte-for-byte unchanged;
`session_host::spawn_host_process_from_launch_file` routes a launch to the
core when the socket exists and falls back to a per-process host on any
failure. `UNPEEL_PTY_CORE=0` forces per-process everywhere; unset (the
default since 0.4.4, 65f7a76) manages a core, exactly like routing.

The workspace worker owns the core's *start*, never its *stop*
(`crates/unpeel-serve/src/pty_core_supervisor.rs`, stepped from every
`HostRuntime::tick`). While the gate is on: at start the worker reads
`pty-core.json`, verifies the recorded pid with `pid_started_at`
(`recorded_pid_identity`; a record without a start time is *unknown*, never
*refuted*), and requires a `ping` on the socket to answer with that pid —
then it **adopts** the core. Otherwise it spawns `unpeel-host __pty_core__`
detached exactly like a session host (setsid, stdio null, leaked `HERDR_*`
removed) and waits non-blocking for `ping`; a spawned core that stays silent
is warned about after 15 s and left alone. An exit of the worker's own child
is re-checked against the record first (a lock-losing duplicate exits 0 and
the survivor is adopted); a real exit respawns after 2 s with the streamer's
rapid-failure shape (an exit within 10 s of launch counts; five in a row →
`failed` until the worker restarts). An adopted core is pinged every 5 s to
refresh `sessions`; it counts as lost only when its pid is provably gone.
The supervisor never sends SIGTERM/SIGKILL to a core, never issues socket
`shutdown`, and dropping it does nothing to the process.

**`unpeel serve` stopping (or being killed) does not stop terminals** —
exactly like per-process hosts today. A clean worker stop reports
`worker stopping; PTY core pid … left running`, and the next worker adopts
it. The gate variable is inherited unchanged by everything the worker spawns
(workers, streamer, session hosts), so routing and the escape hatch agree
across the whole process tree.

Status is additive in `serve.json.ptyCore` next to `terminalStreamer`:
`{state: "off"|"starting"|"live"|"adopted"|"failed", pid, sessions,
rapidFailures, lastExit}` — absent while the gate is off. Every adopt, start,
ready, exit, loss, give-up, and leave-running is a `host-worker` trace line
(`PTY core adopted (pid …)`, `PTY core exited (…)`). Proof:
`pty_core_supervisor.rs` unit tests (adopt vs spawn vs stale record,
lock-race adoption, crash-loop ceiling) and the PTY case
`crates/unpeel-cli/tests/cases/pty_core_adopt.py` (gate off publishes
nothing; gate on adopts a fake core; `kill -9` of the worker leaves the core,
socket, and record untouched; the restarted worker re-adopts).

### Auto-stop sweep: why a Session was not stopped

`sweep_auto_stop` (`auto_stop.rs`) runs on every rescan tick (1 s) and gives
a due Session the plain Stop verb: it becomes a resumable stopped row and
its scrollback is dropped, unless it is a Run Session of a Scheduled Task
([ADR 0006](../adr/0006-a-stopped-run-session-keeps-its-output.md)). A
running row is due only when ALL hold: status Idle, `resumable` (a
resumable conversation:
`session_ops::has_resume_evidence` — a provider session id plus transcript
resume data or a real lifecycle hook; plain shells and an agent that has not
completed a turn never qualify), not pinned, not **unread attention** (a
Session waiting on the user who has not seen the question is never stopped
unseen; a merely unread idle Session DOES stop after the cutoff — decided
2026-09-04 for headless Hosts, where nobody views anything), no attempt
pending, and idle for the whole cutoff as observed by THIS worker (the clock
starts at the later of the row's idle start and the worker's start, so a
Host restart is never a mass stop). The cutoff is `auto_stop_archive_minutes`
(the key keeps its archive-era name) and accepts only
0/30/60/120/240/480/1440 — any other value reads as off. The sweep traces the
FIRST blocking condition per row, once per reason change (`host-worker
auto-stop skips <id>: unread attention (waiting on the user; never
auto-stopped unseen)` / `no resumable conversation …` / `idle for less than
the cutoff` / `pinned` / …), so "why did this never stop" is one grep.

A Run Session of a Scheduled Task has a shorter cutoff,
`auto_stop::RUN_MINUTES` (two hours, #62), whenever the workspace's is
longer: a task's latest Run otherwise keeps its whole agent process alive
until the workspace's cutoff (a day by default) runs out or the next Run
stops it. It never lengthens the workspace's cutoff, and Off is off for Runs
too (`auto_stop::cutoff_minutes`). Every other rule above still holds, so a
Run waiting on an unseen question and a pinned Run stay live. A looping Run
(an agent that schedules its own next turn) restarts its idle clock on every
wake, because each turn moves its lifecycle stamp, so auto-stop never stops
one whose gaps stay under the cutoff (an hourly wake leaves an hour to
spare); the next Run of its task still stops it if it is idle then. Stopping
a Run costs the user only the live process: its output stays readable (ADR
0006: the stopped Run's row, and its entry in the SCHEDULED section's Run
history, show it read-only), and Resume brings the conversation back. Run
Sessions take no slot in the stopped window below; their own keep limit is
five per task (`run_sessions::expired_run_sessions`), so stopping Runs
sooner never pushes the user's stopped rows or stopped Workers out. The
trace line names the cutoff that applied (`auto-stopped idle session <id>
after 120 minutes`).

### Project display names (protocol minor 24)

`project.organization.set` accepts `displayName` for a top-level project as
well as a plain group (`session_ops::rename_project`; worktree children are
still refused). A top-level project's `name` is display only: its `path`
stays the identity, so sessions, worktrees, and hooks are untouched. Hosts
advertise it as `project.name.set`; Controllers offer **Rename…** only when
the selected Host does, and send the folder name for a blank entry (#24).

### Archive removed (protocol minor 23)

There is no archive: Stop is the only non-destructive end of a Session, and
it keeps a resumable stopped row (manifest, title, provider id) while
truncating `output.bin` (a Run Session keeps it,
[ADR 0006](../adr/0006-a-stopped-run-session-keeps-its-output.md)) —
Resume never replays the old journal, and kept journals were what grew
`app-sessions/` into gigabytes. Each worker start
runs `session_ops::migrate_archived_sessions`, which turns every legacy
`archived.json` beside a non-running manifest into a plain stopped row
(marker and scrollback dropped). `session.archive`, `session.archive.list`,
and `session.restore` are withdrawn; an older Controller's `archived: true`
organization patch runs Stop and `archived: false` is a no-op, and summaries
pin `archived`/`capabilities.archive` to false while `capabilities.resumable`
carries the resume evidence.

### Stopped-Session retention (keep limit)

`sweep_retention` (`retention.rs`) runs after the auto-stop sweep on every
rescan. The sidebar's stopped window (`sidebar_stopped_limit`, "Stopped
sessions to keep", default 5 per group, 0 = none) is the keep limit:
`scan_sidebar` lists the stopped rows past it in `SidebarModel.expired`
(never pinned or unread rows), and the sweep removes them one batch at a
time through `session_ops::remove_stopped_session`, which re-checks under
the Session's lifecycle lock that it is still stopped, so a concurrent
Resume or Reload wins. A failed removal backs off for a minute and is
reported as a worker warning; each removal is traced (`host-worker removed
stopped session <id> past the keep limit`).

### Scheduled Tasks for Controllers (fork-only)

`unpeel_core::controller_schedules` serves two read routes from the core
router, so `/mobile`, the local gateway and SSH answer alike, to paired
devices and owner transports only: `GET /mobile/schedules` (capability
`schedule.list`: every task with its next run and latest Run — the Run in
progress if there is one, else the newest outcome, `schedules::current_run`,
the same Run the worker follows, so an occurrence skipped behind a live Run
never hides it) and `GET
/mobile/schedules/runs?scheduleID=<id>[&limit=<n>]` (`schedule.runs`: the
history, newest first; a Run carries `report: {status, summary, atMs}`
once its own Session reported and `needsAttention: true` while that report
is blocked and the Run has not failed, #81, additive; a Retry carries
`retryOf` and `attempt`, and a failed attempt awaiting one `retryPending:
true`, #90, additive; a task with a check command lists `checkCommand`, and
a Run whose check exited carries `checkExitCode`, with the status `no_work`
when it found nothing new, #96, additive). Both read the disk,
never the scheduler: definitions from `app-state.json`, the next run from
the `clock.json` the worker publishes and the Runs from `runs.jsonl`.
Bootstrap's `schedulesRevision` moves whenever either route would answer
differently, and the worker pings the state bus (`schedules`) when a sweep
starts or records a Run or saves a task's clock (its next run moved: a new
task, an edit, a resume; `SweepEvent::Published`), so Controllers reread on
the refresh they already have instead of polling, and a list read between a
write and that sweep is corrected.
`protocol/schedules-samples-v1.json` pins both bodies for the Host and the
Swift DTOs. The Mac app's SCHEDULED section (`ScheduledSectionModel`) is the
reader. The list route keeps the Host's order; the section shows the
soonest next run first, then tasks with none, then paused ones
(`ScheduledSectionRows`).

The user's writes (and the Super Agent's, which the MCP server sends over
the local socket after checking the caller is the Router; see
`sessions-mcp.md`) are core routes too, all `POST`, camelCase bodies with
the Trigger in its stored shape: `/mobile/schedules` (`schedule.create`),
`/mobile/schedules/edit` (`schedule.edit`; pause and resume are `enabled`),
`/mobile/schedules/delete` (`schedule.delete`: the task and its history,
never its Run Sessions; a delete during a sweep wins, as for `unpeel
schedules rm`, and the sweep's `SweepEvent::Deleted` adds no ping) and
`/mobile/schedules/run` (`schedule.run`: Run now, 409 while a Run is in
progress, 500 `run_log_unreadable` when the task's Run log will not read,
so the Host cannot tell). They edit `app-state.json` raw under its flock
and announce, like `unpeel schedules`, and are replay-protected.
Every refusal of the schedules routes answers `{"error": <message>, "code":
<code>}`; the codes (`trigger_in_past`, `not_agent_preset`,
`run_in_progress`, …) are listed with their statuses in
`scheduleWriteRefusals` of `protocol/host-conformance-v1.json`, and
Controllers word a refusal from its code, never its message (the bridge
hands the Mac app `hostStatus`, `hostCode` and `hostMessage`).
They check a task with the same save rules as the CLI and a starting Run
(`unpeel_core::schedules::save`). What they cannot do from the disk comes
from the `ScheduleHost` the workspace worker installs at start
(`schedules::host::WorkerHost`): `trigger::for_save` on the Host's clock (a
task saved enabled must come due; the stored Trigger sent back in an edit is
not checked again; resuming re-checks, and refuses a Once time that has
passed until the task has a new one), the create catalog
its Runs resolve against (a Project with a folder, an enabled preset,
instructions only on an Agent Preset), Run now through the driver (the same request `unpeel schedules run` sends
over `/_unpeel/schedules`, which answers its refusals with the same status
and code; `schedules::host::run_now`), and a saved task's next run: a
create or edit answers with `trigger::published_next_run` on the Host's
clock, the value the worker's next sweep writes to `clock.json`, rather
than the disk's
(none yet, or an older Trigger's). A process without a worker (the SSH fallback
gateway) leaves the four ids out of its descriptor and answers 503. Every
bootstrap preset row carries `agentPreset` and `bypassesApprovals`
(`controller_schedules::mark_agent_presets`), so a Controller shows a task's
Instructions field only where the Host would accept them, and warns about a
preset that turns off its agent's approval prompts from the runtime's own
declared flags (`[approvals]` in its `runtime.toml`), never by parsing the
command itself.

Session rows carry three additive fields on a Run Session (`spawned_by`
`schedule:<id>`), from both builders (`sessions.rs` `mobile_snapshot` and
`controller_host.rs` `DiskCatalog`): `scheduleID` (the task; the app's clock
badge), `superseded`, and `keptOutput` (only on a stopped Run whose
`output.bin` holds bytes past its retention floor,
`session_host::journal_has_retained_output`; the Mac app then shows that
output read-only instead of the stopped placeholder, read with one tail
`GET /mobile/output`,
[ADR 0006](../adr/0006-a-stopped-run-session-keeps-its-output.md)). A Run
Session is superseded when it is not the
Session of its task's `current_run`; a pinned Run never is, and a task
with no Run log supersedes nothing (`schedules::run_sessions`). Once the
logged Session is gone, the task's newest Run Session stands in: Resume
replaces a Session under a new id but keeps its `spawned_by` and
`created_at`. Controllers
hide a superseded row from every Project listing (PROJECTS, AGENTS, ⌘K, the
phone's sidebar and bell) but keep it openable by id, which is how the
SCHEDULED section reaches older Runs. Run Sessions take no slot in either
builder's stopped window; Run retention bounds them per task.

When a Run's Session comes up, the worker stops the Sessions of the task's
Superseded Runs (its earlier Run Sessions that are idle and not pinned)
through the pid-verified stop path (`run_sessions::stop_superseded`): the
latest Run replaces the previous one, even if its task is deleted meanwhile. While a Run's Session is starting or
its instructions are being typed, the worker sweeps even a workspace with no
task left (`Scheduler::needs_sweep`), so that outcome is handled on the next
rescan, never when some later task is created. Deleting a task stops none of
its Run Sessions by itself.

**The wake gate** ([ADR 0016](../adr/0016-a-run-starts-only-after-a-minute-awake.md),
#90). The scheduler starts an occurrence's Run, or a Retry, only once the
Host has been awake for `wake::AWAKE_MS` (60 s) in a row since its last
sleep; Run now is never held. On battery a sleeping Mac dark-wakes for
seconds at a time, and a Run started there finds no network or freezes
mid-turn. At each sweep the worker reads the wall clock and a clock that
stops during sleep (`CLOCK_UPTIME_RAW` on macOS, `CLOCK_MONOTONIC` on
Linux, read by name through `libc::clock_gettime`), and a wall clock that
got more than `SLEEP_TOLERANCE_MS` (5 s) ahead between two sweeps is a
sleep (`schedules::wake`). A late tick moves both clocks together, so it is
never one; a Host start is not a wake. A held occurrence is never skipped
for being held: its clock does not record it as fired, the next run it
publishes stays the held one, and it starts when the gate opens, marked
late by the usual rule.

**Retries** ([ADR 0017](../adr/0017-an-agents-error-report-fails-its-run-and-the-host-retries-it.md),
#90). An agent Run in progress whose program reports `error` (OSC 7501)
for the turn after its instructions ends `failed`, with the program's
message as its `reason`, read at the finished edge from the same row
(`AgentActivity::error_report`); the Session itself still shows idle. A
done Run the Host still follows is unaffected by later turns' errors. A
Run of an occurrence that failed this way has `retry_pending` and a
snippet saying `Retry pending (attempt n of 3 failed): <message>`; the
last of `retry::MAX_ATTEMPTS` (3) says `No retry left …`, and a Run now
gets no Retry. The Retry is a new Run with the same `scheduled_for`, its
line naming the Run it retries (`retry_of`) and its `attempt`, never
`late` (lateness is when the occurrence first started), in a new
Session, which stops the failed attempt's as a Superseded Run (its output
is kept). It starts once the failed attempt has been over for
`retry::RETRY_SPACING_MS` (5 minutes) and the wake gate is open, while that
attempt is still the task's latest Run and the task is on (a Once task,
which switches itself off when it fires, uses its attempts anyway). The
next occurrence or a Run now goes ahead instead and drops it, never both,
and so does a clock restarted since the attempt failed (Resume, a new
Trigger): an occurrence before the restart never fires, nor its Retry;
an occurrence due while a Retry is in progress is skipped as usual. The
pending Retry is derived from the Run log, so it survives a restart, and
old lines are never rewritten. A failed line with a Retry pending raises no
Run notice and no health-check alert. Test Hosts (`UNPEEL_TEST=1`) may
shorten the awake minute and the spacing with `UNPEEL_SCHEDULE_AWAKE_MS`
and `UNPEEL_SCHEDULE_RETRY_SPACING_MS`.

**Check commands** ([ADR 0021](../adr/0021-a-scheduled-tasks-check-command-decides-whether-its-agent-starts.md),
#96). A task on an Agent Preset with instructions may name `check_command`
(trimmed, at most 4,096 bytes, no NUL; every writer runs
`save::read_check_command` and refuses one on a task without instructions
with `save::check_has_instructions`). Each scheduled Run, an occurrence or
a Retry but never Run now, runs it once,
after the wake gate and before any Session: the step emits `Action::Check`,
the Run line is `running` in phase `checking` (so an occurrence due
meanwhile is skipped and Run now refused, as for any Run in progress), and
an `unpeel-schedules` helper runs it (`runner/checks.rs`,
`unpeel_core::schedules::check_run`): in the user's login shell (`-l -c`,
`/bin/sh` for a shell that is neither POSIX nor fish) as typed, in the
Project folder, with the Host's environment less what a Session's launch
strips and any Session id (`session_host::strip_inherited_process_env`),
plus `UNPEEL_SCHEDULE_ID` and `UNPEEL_SCHEDULE_RUN_ID`, stdin empty,
stdout (its first 64 KiB) and stderr (its last 4 KiB) captured, in its own
process group. One still running after `check::TIMEOUT_MS` (5 minutes) is
killed by that group, only once its leader is proven the Host's (its
recorded start time, or its own unreaped child); a check orphaned by a Host
restart is not killed (its Run fails as interrupted). A check that exits
while a background child holds its output open counts as still running.
The outcome comes back to the next step
(`schedules::check::settle`): exit 0 starts the agent as before, its
instructions followed by `Check output:` and the stdout (trailing blank
lines dropped, cut at 8,000 characters with a mark, or sooner with its own
mark to keep the whole within one prompt, no block when it printed
nothing), the line keeping `check_exit_code: 0` (the Run reads a reply off
its agent's screen below that whole text, or below the instructions alone
after a Host restart); exit 1 is
`no_work` ("the check found nothing new", start and end times, exit code,
no Session); anything else, a signal, the timeout, a check that would not
start, or a Host that stopped while it ran is `failed`, its reason starting
`the check failed:` with the exit code or signal and the last stderr line
(at most 200 characters), and it gets the Retry above, which runs the check
again. A `no_work` Run never notifies (not even with Notify when done), is
never a health-check finding, takes no Session or keep-limit slot, and
leaves the task's newest Run Session listed. The Host keeps no watermark;
a check keeps its own state. Test Hosts may shorten the timeout with
`UNPEEL_SCHEDULE_CHECK_TIMEOUT_MS`.

### Health check (fork-only, #84)

`crate::health` runs in the workspace worker once per rescan when due:
every 5 minutes on the wall clock (`CHECK_INTERVAL_MS`; a restart or a sleep
keeps the pace), after the scheduler's sweep and the supervisor's step, so a
Trigger that fired this tick has already moved its next run. No LLM
([ADR 0015](../adr/0015-the-host-health-check-alerts-once-per-episode.md)). It
reads the task definitions, each task's `clock.json` and `runs.jsonl`, the
rows of the last rescan, when the scheduler's wake gate opened, the Router
mark and its Inbox (`health/host.rs`), and the rules are pure (`health/check.rs`, injected
time):

1. **Failed or skipped.** A task whose newest finished Run (in log order:
   a done agent Run's end moves on with its later turns) is `failed` or
   `failed_to_start`, or whose newest Run is a `skipped` one with no Run
   started since. Only a line recorded after the last check is news, so
   history never alerts. One alert per task episode: again only after a Run
   of it is done or found nothing new (failed; a `no_work` Run, #96, is
   never a finding itself) or starts (skipped). A failed attempt with a
   Retry pending is no outcome yet (#90): its last attempt, or the newer
   Run that dropped the Retry, speaks for the task, so a dropped Retry
   alerts nothing.
2. **Waiting.** The task's Run in progress is `needs_you` or its Session
   row asks, for `RUN_WAITING_MS` (30 minutes) counted from when a check
   first saw it so (the Run line has no such time); or any Run of it
   reported `blocked` (#81, `needs_attention`) that long ago, which a later
   Run does not clear (a new report or a failure does). A waiting Run that
   reported `blocked` is that one alert. The words say what to do: answer
   the prompt in that Run's Session, or read its blocked report.
3. **Missed fire.** An enabled task whose published next run
   (`trigger::published_next_run`) passed `MISSED_FIRE_MS` (10 minutes) ago:
   the scheduler moves it on whenever it fires or skips an occurrence, so a
   next run that stays in the past means nothing started (a Run log that
   will not read, a clock that will not save). An occurrence the wake gate
   holds is not missed: the limit counts from the later of its due time and
   when the gate last opened (`Facts::wake_gate_opens_at_ms`).
4. **Router down.** A Router mark whose Session is not running.
5. **Inbox undelivered.** A delivery due in the Router's Inbox for
   `INBOX_UNDELIVERED_MS` (15 minutes): due from the oldest immediate item's
   queue time, once the oldest wake item has waited the batch window (#94,
   `supervisor_inbox_window_seconds`, read at each check), or once the oldest
   item is old enough for ride-along promotion (#83,
   `PendingStats::oldest_immediate_at`, `oldest_wake_at`, `oldest_at`), and
   never counted from before a check saw the Router running. The words name
   the hold.

A new problem goes to the Router's Inbox as one Host `report` (status
`blocked`, wake, `about` the task or Session, label the task's name,
deduped per episode) and to the Mac as an `alert` through
`notification.deliver` (title the task's name or "Super Agent", the app's
name for the Router; `scheduleID` for a task, so a task without a Session is
still a valid callback). Checks 4 and 5 are notification only, since the
report would sit in the same Inbox; check 1's failures are report only,
since the Run's own failure notice (`schedules::notice`) is already the
Mac's. While the Router is down the other reports still queue: the Inbox is
durable and moves with Resume. A notification no app is connected to show
(no adapter with `notification.deliver`, or the app went away delivering
it), the Run failure notice included, is kept and shown in order once one
connects, after a check runs then; at most 20 are kept, and a kept health
alert whose problem cleared before then is dropped.

The state lives in `<UNPEEL_HOME>/health/state.json` (only this worker
writes it: temp file + rename): the last check's time, every problem it saw
with when its clock started and whether it alerted, when it first saw the
Router running, and the kept notifications. A problem alerts once, and
again only after a check saw it gone and a later one saw it back, across
restarts; a state file that will not read starts over (traced). Every alert
is a `health` trace line. `UNPEEL_HEALTH_SECONDS=1` (tests only, with
`UNPEEL_TEST`) reads the interval and every limit's minutes as seconds.

### Local sites on session rows (fork-only)

A running Session that serves a local site carries `detectedLocalURLs`
(#63) from both row builders: the manifest's host-probed
`detected_local_urls`, omitted when empty and on stopped rows. The Mac app's
Local scope reads it into `LocalSiteIndex` on every snapshot, since its disk
scan stops once the Host answers. That index feeds the project row's globe
and the title strip's site chip, so a site that starts after launch shows up
too. A scoped local workspace's chip and project globes read that
workspace's own snapshots the same way (#73, #77). A page a swipe brings in,
Local or another workspace on this Mac, builds its globes from the pooled
snapshot its rows come from, with verdicts probed as each snapshot lands
(#73, #77). Only a Controller on the Host's own machine can open these URLs,
so other Controllers ignore the field.

### Browser engine install (`serve.json.browserEngine`)

At start the worker spawns one `browser-engine-install` thread that runs
`unpeel_core::browser_engine::ensure_installed(home)` (pin:
`protocol/browser-engine-v1.json`; detail: `docs/agents/browser-mcp.md`).
`serve.json.browserEngine` is additive: `{state: "installing"}` until the
thread reports, then `{state: "ready", version, path}` or `{state:
"failed", version, error}`. It is never a startup failure; a failure is
also a `browser-engine` trace line. `UNPEEL_BROWSER_ENGINE_INSTALL=0`
(also `false`/`off`/`no`) starts no thread and publishes `{state:
"disabled"}` — `scripts/bench-memory.sh` sets it so the start-up
footprint never includes a download (the install streams through a 64 KiB
buffer to a `.part` file and hashes as it goes, but a benchmark must not
depend on the network at all); resolution still finds an engine installed
by hand or by `unpeel browser install`. The install is flock-serialised on
`~/.unpeel/browser/bin/.lock`, so sibling workspace workers and a manual
`unpeel browser install` wait and re-verify rather than racing.

### Desktop-session service

Desktop tools supplied by an agent or VM environment can use the Host's
graphical session. Unpeel does not install or run a desktop automation engine.
Legacy `computerUse`, `computerUseAvailable`, and `computerUseReady` fields
remain false for older Controllers; saved grants cannot reactivate the domain.

`unpeel serve install --graphical` (systemd only; launchd refuses) writes
`packaging/service/unpeel-serve-graphical.service` under the same unit name:
`PartOf=`/`After=`/`WantedBy=graphical-session.target`, so the Host starts
inside the desktop session and inherits the display the session manager
imported into the user manager. It is enabled, and started immediately only
if the target is already active. A hand-rolled session (Xvfb script, a
streamed Xorg desktop such as a Box) must run `systemctl --user
import-environment DISPLAY XAUTHORITY` and start a session target that
binds `graphical-session.target` (which refuses manual start by design):
`packaging/service/unpeel-desktop-session.target` is that target; an
`ExecStartPre=` import cannot substitute, because it runs with the
manager's own environment. `serve status` prints the unit
variant, the target's `is-active` state, and the desktop session (or its
missing piece) visible to the calling shell. Wayland stays best-effort for
0.5.0 (X11/Xvfb is the proven baseline).

### Link uplink: token rotation without eviction

The uplink loop in `crates/unpeel-serve/src/relay.rs` re-reads the
`(deviceID, relayTokenHash)` registrations every poll. Before 2026-09-02 any
difference tore the Host socket down, and the Relay then closed every
established phone; a phone reconnecting inside that window presented a token
the Relay no longer knew, called `relay.credentials.recover`, which minted a
new token, rewrote `devices.json`, and tore the uplink down again (observed
looping 2026-09-01). Now a change that keeps the announced device-id set and
only rotates token hashes (`token_rotation_only`) is re-announced **in
place**: the Host resends the ordinary hello frame over the same socket
(rate-limited to one per second), and the deployed Relay replaces its
registered token set on that repeated hello without closing any client
(`unpeel-cloud:apps/relay` integration test "a repeated hello rotates a device token in
place without evicting clients"). No new Relay message exists; an older
hello-only Relay sees the same frame it always accepted. Pairing, unpairing,
or re-scoping a device (`relayAllowed`) still replaces the uplink, because
the Relay must forget a revoked token and never admit an unannounced one.
The authenticated `GET /mobile/relay-credentials` route additionally keeps a
15-second per-device replay window: a phone that retries recovery inside it
receives the credential already minted instead of rotating the Host again
(`relay-recovery` trace line). Proofs: PTY case
`crates/unpeel-cli/tests/cases/link_token_rotation.py` (two rotations, one
uplink, one re-announcement each; scope change still tears down) and the
`relay_credential_recovery_replays_a_fresh_mint…` unit test in `mobile.rs`.

The native `HookServer` is therefore a client callback listener, not a Host.
It dispatches only `/_unpeel/platform-adapter/call`, `/state-changed`,
`/show-window`, and `/reload-appearance`; provider hooks, `/mcp/*`,
`/notify/*`, hosted-App context/theme/opener routes, and every mobile Host
route return 404, and no Swift handler for them exists any more. Every
response carries `X-Unpeel-Controller-Owner: serve`.

Controller-assisted pairing is Controller-owned and deliberately separate
from both surfaces. `ControllerPairingProxy` opens one short-lived listener
for exactly `POST /mobile/pairing-proxy/<id>/pair`, forwards one opaque sealed
exchange through the selected Host connection, and then expires. It has no
bootstrap, Session, pairing authority, credentials, or other Host route.

The already-scanned disk view stays visible until a complete typed snapshot
arrives, so startup or worker recovery never flashes an empty sidebar. A
failed connection asks `HostServiceManager` to relaunch the machine service
with a bounded retry. `RemoteHostRuntime` never polls terminal output, marks a
Session read, fits a desktop, or sends terminal input for this Local transport.
Local rendering remains the direct `unpeel-attach` + `session.sock` data
plane. Provider lifecycle broadcasts are consumed only by the worker after
Local connects; the Swift `SessionActivityEngine` and its disk scan are frozen
as the no-flash startup fallback. The worker writes `activity-state.json` for
legacy/MCP readers and `activity-log.jsonl` for history; the app refreshes that
Host-published feed instead of appending duplicate edges. Native notification
delivery and other platform-owned capabilities remain adapters during this
transition, and project/worktree record creation still uses the sanctioned
locked shared-state path until matching Host verbs exist.
Since 0.4.0 this path is the release default in every build and channel,
and since 2026-09-03 it is the ONLY path: the compatibility Swift Host
(`MobileRemoteServer`, `RemoteControlManager`, `MCPBridge`, the Swift Relay
uplink, hook ingestion, provider hook-asset installs, and the store's
spawn/kill/reap/auto-stop half) is deleted, there is no Settings switch,
and the app never reads `UNPEEL_DEV_LOCAL_HOST_CLIENT` (the terminal UI that
once did was removed 2026-09-03).
`LocalHostClientFeature.resolveForLaunch` runs once per launch: it restarts
a stale service (`HostServiceIdentity`: version skew either way, a replaced
image of the bundled `unpeel-host`, or a pre-0.4.0 record —
identity-verified SIGTERM, at most once per launch, never a same-version
foreign service), starts the bundled service, and probes `host.sock` off the
main thread for up to 5 s. The outcome is only a status
(`HostServiceManager.serviceState`: `starting` → `live` or
`unavailable(reason)`), logged to NSLog and `hooks/trace.log`. A service
that never answers FAILS CLOSED: the app stays a client, the already-scanned
disk view stays visible, the content area shows a small non-modal "Host
service unavailable — Retry" banner ("Host service starting…" appears only
after 2.5 s of silence), Retry forces one relaunch past the cooldown, and the
store's Local connection loop keeps requesting the bounded relaunch. A
successful Local connection flips the state to `live` regardless of what the
launch probe concluded.

### Machine service and workspace workers

Bare `unpeel serve` (with no non-empty `UNPEEL_HOME`) acquires the machine
lease under the real `~/.unpeel`, ignoring any scoped workspace path. It reads
the compatibility registry `~/.unpeel/profiles.json`, always includes the
implicit Default workspace, and reconciles the registry once per second. A new
record gets a worker; an unregistered record's owned worker is stopped without
deleting that workspace's data. A failed worker is restarted after a bounded
delay. If an independently launched scoped Host already owns a workspace
lease, the machine service reports it as `external` and does not compete.

`unpeel --workspace NAME serve` and a direct `unpeel serve` invocation with a
non-empty `UNPEEL_HOME` intentionally run one foreground workspace Host. This
is the container/specialized service-unit form. It does not take the machine
lease or enumerate sibling workspaces.

The native `HostServiceManager` starts bundled `unpeel-host __serve__`
**through launchd**, never as its own child (`HostServiceAgent`): it writes
`~/Library/LaunchAgents/com.unpeel.native.serve.plist` (dev builds:
`com.unpeel.native.dev.serve.plist`, so a dev bundle never re-points the
real unit), bootstraps it into `gui/<uid>`, and kickstarts it whenever the
Local connection cannot be made. It never retains or terminates the service;
the service survives app/window exit. The lease makes simultaneous launches
harmless, which is also why the app's unit has no `KeepAlive`: a losing
second service exits at once, and launchd would otherwise respawn it every
`ThrottleInterval`. The unit label is distinct from `unpeel serve install`'s
`com.unpeel.serve`, so the two never rewrite each other's file.

Why launchd (2026-09-06): every process carries its parent's coalition from
fork, and `setsid` does not leave it. Force Quit terminates the app's whole
jetsam coalition, so a service forked by the app died with the app — and so
did every worker, session host, and PTY core forked under it since that app
instance had started the service (the only terminal created in that window
was killed 44 ms after the Force Quit; terminals from earlier app instances
survived because they belonged to coalitions that no longer had an app).
A launchd job is launchd's child with its own coalition. Verify with
`proc_pidinfo(PROC_PIDCOALITIONINFO)`: the service and a fresh session host
must not share the app's jetsam coalition. Launch rules are load-bearing:

- the default app instance and a registry-backed workspace instance remove
  `UNPEEL_HOME`, so every app instance addresses the same machine service,
  and both use the launchd unit; if launchd refuses (a disabled login item,
  a missing `gui/<uid>` domain) the app forks the service as before and
  writes `launchd refused` to the trace, so terminals still come up, only
  without Force Quit protection; `UNPEEL_NATIVE_SERVICE_LAUNCHER=direct`
  forces the fork for diagnostics;
- an unregistered dev/blank home preserves `UNPEEL_HOME` and gets one scoped
  worker forked by the app, keeping test state out of the real registry and
  never registering a login item for a throwaway home;
- `UNPEEL_TEST_*` and `UNPEEL_SNAPSHOT*` launches never start a persistent
  service;
- stdout/stderr are null for app launches, so durable trace logging below is
  mandatory.

### Leases and status files

All leases use a non-blocking advisory `flock`; status JSON is written
atomically and removed only by the PID that published it.

| Scope | Lease | Status | Meaning |
| --- | --- | --- | --- |
| Machine | `~/.unpeel/host-service.lock` | `~/.unpeel/host-service.json` | One supervisor, its executable/PID/start time, and every desired workspace/worker state. |
| Workspace | `<home>/serve.lock` | `<home>/serve.json` | One semantic Host runtime for that home, hook port, local socket, Direct/Link ownership, and native handoff state. |
| Session | `<home>/app-sessions/<id>/session.sock` plus manifest PID identity | `<home>/app-sessions/<id>/manifest.json` | One persistent hosted PTY. This is independent of both serve leases. |

`SIGINT` and `SIGTERM` stop a foreground supervisor or scoped worker cleanly.
The supervisor sends `SIGTERM` to only the child workers it spawned, waits a
bounded grace period, then kills/reaps a child that did not exit. It never
signals an `external` workspace owner. Stopping the service removes serving
status/sockets but deliberately leaves Session hosts running.

### Local Host contract and pairing control

Every worker exposes the same bounded `UPL1` framed Host contract used by the
SSH stdio gateway. The preferred endpoint is `<home>/host.sock`. macOS Unix
socket paths are capped near 104 bytes, so a deep workspace home uses the
stable same-user fallback
`/tmp/unpeel-host-<uid>-<home-hash>.sock`; `serve.json.localSocket` is the
authoritative resolved path. The socket is mode `0600`.

`LocalProcessConnection` keeps its released ABI by spawning a tiny
`unpeel-host __remote_stdio__` compatibility child with
`UNPEEL_LOCAL_GATEWAY=1`. If the worker socket is reachable, that child is only
a stdin/stdout byte proxy; it does not instantiate another
`ControllerHostRuntime`. If no worker exists, it falls back to the historical
on-demand semantic gateway so older installs and narrow tests keep working.
The native Local client sets the additional private
`UNPEEL_LOCAL_HOST_REQUIRED=1` launch policy. That strict form fails closed
when `host.sock` is unavailable and can never instantiate the historical
in-child semantic Host; service recovery belongs to `HostServiceManager`.

The compatibility proxy and worker socket are persistent transports, not
one-request pipes. Accepted sockets must be put explicitly into blocking mode
on macOS, where a nonblocking listener can leak that flag to its accepted
socket. The proxy must flush every binary response chunk to stdout; a
line-buffered short effect receipt otherwise sits in the child until disconnect
and the Controller incorrectly reports a completed effect as outcome-unknown.

Most local requests retain `ControllerHostRuntime`'s disk-catalog and
generation-bound replay semantics. Two routes cannot be reconstructed from
disk: controller-assisted pairing and approval answers. The socket delegates
those directly to the worker's one live `PairingWindow` and `ApprovalHub`, the
same authorities Direct and Link use. A local client therefore cannot mint a
second pairing service or answer a stale frontend-owned approval queue.

### Native platform capability registration

Platform behavior is injected into the worker over the same mode-`0600`
`host.sock`, never inferred from the operating system or Host kind. A native
process keeps one framed connection open and registers through the reserved
`POST /_unpeel/platform-adapter` control route. Version 1 carries a bounded
`instanceID`, loopback `callbackPort`, ephemeral `callbackToken`, and an exact
list of allowed capability ids. The worker accepts only native-only operations
from the canonical Host capability ledger plus a bounded allowlist of
Host-internal services that are actually delegated by its router.

Registration is scoped to that socket connection. Disconnecting the app,
restarting the worker, or failing the callback transport withdraws the
registration immediately. The reconnecting native bridge registers again
after a worker/service restart and sends status heartbeats while connected.
The worker dynamically adds only the live subset to bootstrap
`hostProtocol.capabilities` and records it in `serve.json.platformCapabilities`;
Controllers never probe a route or branch on Host kind.

Calls go from the worker to
`POST http://127.0.0.1:<callbackPort>/_unpeel/platform-adapter/call` with the
ephemeral bearer. The callback envelope is versioned and names one operation;
the app validates its bounded type before applying the platform effect; the
Rust Host retains resource ownership and semantic validation. Three public
operations and ten internal services/ownership markers currently cross this
boundary:

- `session.notify_when_done.set` keeps Local UI intent on the ordinary Host
  verb while only the native preference half runs in Swift;
- `push.register` keeps the authenticated `/mobile/push-token` route in the
  Rust Host and delegates its locked APNs-token persistence to the app;
- `relay.credentials.recover` keeps the authenticated public route in Rust
  while native atomically rotates the device's Relay token and E2E key across
  Keychain plus the shared locked authority file.
- `notification.deliver` keeps lifecycle edges, observation policy, unread,
  exact viewing-device suppression, and phone targeting in the Host while the
  app performs only macOS banner and APNs delivery. (Fork-only: a `done`
  body is the program's `msg` from the report that made the edge, else a
  flattened, ≤240-character snippet of the turn's Stop
  `last_assistant_message` (`completion_snippet.rs`), else "Finished". That
  text is also sent in the phone push through Link/APNs.)
- `approval.present` mirrors the Host's bounded approval queue into native
  presentation. Answers return through the generation-bound Host approval
  verb; Swift is not another approval authority.

- `overlay.snapshot` projects an exact allowlist of workspace-scoped native
  UserDefaults as one bounded plist. The worker refreshes it asynchronously,
  binds the result to the adapter generation, and caches it for sidebar,
  bootstrap, `/app-theme`, and `/app-context` reads; hook request threads
  never wait on the app or inspect another workspace's defaults domain.
- `overlay.project-color.set` keeps project lookup, main-project eligibility,
  color validation, compound-effect ordering, and the Controller response in
  Rust while the app writes only its workspace-scoped UserDefaults value.
  Both local `host.sock` and Direct/Link routes use this same seam. An
  adapter-free default-macOS Host retains the historical `defaults` writer
  for app-less operation; isolated workspaces require their live native
  adapter.
- `artifact.thumbnail` is optional ImageIO enrichment after Rust has already
  authenticated the Controller and validated/read the selected Session
  artifact. Rust then requires the returned chunk to match the exact Session,
  kind, name, range, size, and JSON schema; a missing, failed, or malformed
  adapter falls back to the original Host-owned bytes.
- `link.entitlement.refresh` sends only the public Host id to the app. Swift
  reads the legacy license key from Keychain, uses the existing service and
  shared-authority transaction, and returns only `{available}`; the Host
  independently verifies that a fresh allowed cache revision was committed
  before starting Link. Neither the key nor bearer crosses the callback.
- `mobile.e2e-key.reconcile` mirrors worker-created shared phone E2E revisions
  into the workspace-scoped Keychain account and removes a revoked mirror
  only after a fresh locked authority read proves the device is still absent.
  `devices.json` remains authorization authority, so stale callbacks cannot
  delete a newly re-paired device's key.
- `app.open-in-editor` keeps the hosted-App route and Session/path validation
  in the worker, then delegates only the existing macOS preferred-opener
  effect. It is absent on a headless Host and does not make Swift another App
  router.
- `controller.transport.host-owned` is a live ownership marker rather than a
  callback. While registered, the worker keeps pairing, Direct, Link, and its
  TLS streamer across an adapter reconnect.

The overlay, Link, and Keychain maintenance callbacks run off the Host tick;
connection generation changes discard late results. Adapter timeout or app
exit cannot block snapshot publication, Session PTYs, or headless operation.

Both public phone operations derive `deviceID` from the authenticated paired-device
principal; the request body cannot select another device. Adapter-free Hosts
continue to omit the capabilities and answer 404. Ordinary Session validation,
mobile authentication, and route ownership remain in Rust. The direct terminal
data plane never crosses this callback.

The reserved framed route `POST /_unpeel/pairing` is same-user local control,
not part of the remote Host capability ledger. It accepts `begin`, `status`,
`cancel`, `devices`, `revoke-device`, and `set-relay-allowed`, allowing the CLI
and native client to manage pairing inside an already-running worker without a
second Direct listener or service restart. Device listings are bounded and
sanitized: pairing hashes, bearer material, Relay credentials, and E2E keys
never cross this management response.
Remote Controllers continue to use the ordinary authenticated pairing
protocol; they never see this control route.

### Environment boundaries

- `UNPEEL_HOME` selects one workspace for a worker and every child it owns.
- The machine supervisor uses `app_paths::real_unpeel_home()` so registry and
  machine coordination never drift into a selected workspace.
- Default workers have `UNPEEL_HOME` removed; named workers receive the
  absolute registry home.
- Worker/session spawning preserves the existing `UNPEEL_*`/`HERDR_*`
  containment rules. Never switch homes in-process.
- `UNPEEL_LOCAL_GATEWAY=1` is private to the app's loopback compatibility
  gateway and must not be forwarded over SSH.
- `UNPEEL_DEV_LOCAL_HOST_CLIENT=1` selected the interactive terminal UI's
  now-removed loopback Controller before any compatibility Host ownership
  started. It was a development/conformance gate, never a documented release
  setting, and no longer has a consumer.

### Durable diagnostics and debugging

Machine-service and Default-worker lifecycle events append to
`~/.unpeel/hooks/trace.log`. A named workspace worker writes to
`<home>/hooks/trace.log`. The same trace carries hook, Direct-path, and Relay
diagnostics; core rotates it at 10 MiB to one `trace.log.1` generation. This is
the diagnostic source for an app-launched service because its stdout/stderr
are intentionally disconnected.

Useful read-only checks:

```sh
cat ~/.unpeel/host-service.json
cat ~/.unpeel/serve.json
tail -f ~/.unpeel/hooks/trace.log
ps -axo pid,args | grep -E '__serve__|__serve_workspace__|__session_host__|unpeel-attach' | grep -v grep
```

For a named workspace, read its `home` from `profiles.json`, then inspect that
home's `serve.json` and `hooks/trace.log`. `host-service.json` may briefly say
`starting` between a child spawn and its first atomic `serve.json` publish.
The complete manual stop/recovery commands live in the website troubleshooting
page; never delete a workspace merely to clear a stale process.

### Service packaging and boot units

`unpeel serve install|uninstall|status` (implementation:
`crates/unpeel-serve/src/service_install.rs`; CLI notes:
`docs/agents/cli.md`) wraps the checked-in unit templates in
`packaging/service/` — a macOS per-user LaunchAgent and Linux systemd
`--user` units usable verbatim in containers/golden images with `unpeel` at
`/usr/local/bin/unpeel`. Always per-user, never a root daemon: the service
owns `~/.unpeel`, the user Keychain, and the per-user machine lease, so a
headless Mac needs auto-login and a headless Linux user needs
`loginctl enable-linger`. Machine scope installs `com.unpeel.serve` /
`unpeel-serve.service`; a registered workspace home installs a scoped
`--workspace NAME serve` unit. Uninstall stops the managed service and
removes only the unit file — never workspace data, and Session hosts keep
running. Scripted Link activation for the same provisioning lane is
`unpeel link enroll <key>` (shared `unpeel_core::license` implementation
with the interactive path — see `docs/agents/cli.md` for the invariants).

### Change gates

Serve lifecycle, protocol, or launch changes must run these gates, one after
another in the checkout. Other worktrees' PTY matrices may run alongside: the
matrix shares the machine through slots (`crates/unpeel-cli/tests/README.md`).

```sh
(cd crates && cargo test --workspace)
(cd crates && cargo test -p unpeel-cli --test serve_command --test unified_service)
crates/unpeel-cli/tests/run.sh
clients/native/build-rust-bridge.sh debug
(cd clients/native/UnpeelNative && swift build)
scripts/verify-attach.sh
```

The full `crates/unpeel-cli/tests/run.sh` matrix (20 cases) is required,
including `compat_bridge`, `compat_state`, and `compat_serve`; do not replace
it with a filtered run. `compat_serve` guards version skew against the last
shipped TUI-era 0.4.3 archive (cached, sha256-pinned,
`UNPEEL_MATRIX_COMPAT_ARCHIVE` override, SKIP with NOTE when unavailable) —
the interactive terminal UI and its own `compat_standalone.py`/
`compat_mobile.py`/`compat_pairing.py`/`compat_approvals.py` cases were
removed 2026-09-03. The focused real process proofs must continue to show:

- one machine service supervises Default plus multiple registry workspaces;
- duplicate machine/workspace leases fail cleanly;
- every local socket answers a typed bootstrap;
- pairing opens through the live worker;
- canonical `standalone`, `mobile`, `pairing`, and `approvals` behavior runs
  directly on serve with no terminal UI in its Host process tree;
- a native loopback gateway proxies the persistent worker instead of starting
  a second semantic Host;
- `host_launch_conformance` runs every case in
  `protocol/host-conformance-v1.json` through both the exact native app launch
  (`unpeel-host __serve__`) and the headless CLI launch (`unpeel serve`), and
  resolves a real worker-owned approval over each `host.sock`;
- a live platform registration adds its exact operation to bootstrap, invokes
  the authenticated callback, and withdraws it when the socket closes;
- the Swift listener rejects every Host route while retaining its exact
  platform/frontend callback surface (`HookServerParsingTests`,
  `PlatformAdapterCallbackTests`);
- the Controller pairing proxy completes one real sealed phone exchange,
  rejects replay, and exposes no Host bootstrap route;
- `SIGTERM` removes service/worker status and sockets without ending Session
  hosts;
- app-style null stdio still leaves durable trace diagnostics;
- `serve_install` drives install/uninstall/status through fake
  `launchctl`/`systemctl` shims (never a real service registration), and
  `link_enroll` proves scripted enrollment shares the interactive path's
  durable suppression/pending semantics and that a live serve starts Link
  from it without restart;
- `remote_streamer_supervision_process` respawns a killed `__remote__`
  streamer under a running worker with no service restart, re-advertises it
  in bootstrap, and holds a crash loop at the ceiling until pairing changes;
- `verify-attach.sh` preserves replay, live echo, and reattach independently
  of the serving lifecycle.

Website documentation and the private "headless-serve" design record must stay aligned
with this file, but this `docs/agents/serve.md` is the authoritative current
subsystem map. Directional app-as-client migration belongs in the plan until
each increment ships.
