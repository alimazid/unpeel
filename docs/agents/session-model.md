<!-- Split out of the repo-root AGENTS.md (2026-08-05). The root AGENTS.md holds the map, hard rules, and invariants; this file is the full detail for its topic. -->

## Session Model

`SessionInfo` in `crates/unpeel-core/src/state.rs` is the canonical app-level session record.

Important fields:

- `id`: Unpeel session id
- `command`: command Unpeel launched
- `label` / `custom_title`: display title; by default it follows the agent's own task summary when the foreground runtime publishes semantic terminal titles, falling back to the first typed prompt until one appears. Auto-titling is applied inside the session host (`apply_manifest_auto_title` in `session_host.rs`, on socket `write` commands), so every client — the native attach client, MCP `send_text` — titles sessions the same way. The shared parsing helpers (`extract_submitted_prompt`, `normalize_prompt_title`) live in `session_host.rs`. Slash-command lines (`/resume`, `/model opus`, …) are skipped — every agent CLI has them and none make a useful title — so a session whose first line is `/resume` titles from the next real prompt instead of being called "/resume" forever (absolute paths like `/tmp/build.log …` still title: the discriminator is a single-segment leading token). The native app also keeps user renames as a UserDefaults overlay (`UnpeelStore` session title overrides). The shared `session_title_mode` knob in `app-state.json` (Settings ▸ Appearance ▸ Session titles; `state.rs SessionTitleMode`) selects the driver: `agent` (default), `first_prompt` (one-shot from the first message), or `off` (no automatic titling). In agent mode, the host's `OscTitleScanner` passively watches the PTY output for `OSC 0/2` terminal titles and `apply_agent_terminal_title` folds them into the label, but only while the observed foreground runtime declares the `semantic_terminal_title` capability in its runtime package (Claude today — it publishes model-written task summaries; shell cwd spam, ssh hostnames, and static branding never retitle a row). Agent mode keeps following title updates like the App-title marker, falls back to the first-prompt title until the first OSC title arrives, and every mode loses permanently to a user rename. Hosts re-read the knob per title event, so a Settings change applies live.
- `created_at`: visible ordering timestamp
- `owner_principal_id`: immutable human/principal owner. Creation adapters
  derive it from authenticated Controller context; it is never accepted from
  `POST /mobile/sessions`. Local/SSH launches and older manifests resolve to
  the stable compatibility principal `host-owner:<host-id>`. A future Link
  account id can occupy the same field without tying ownership to one device.
- `created_by_device_id`: optional audit provenance for the independently
  revocable device that initiated creation. It is not an authorization key;
  all devices belonging to `owner_principal_id` are the same Session owner.
- `source_preset_id`: optional Host-owned preset selected at creation. The
  Host resolves the command from its own catalog before recording this id;
  clients cannot smuggle paths, commands, or ownership through preset
  metadata.
- `tag_id`: optional tag (carried in the model; the native app does not yet expose tag UI)

These ownership fields are additive. Old manifests decode with them absent;
Host summaries and native rescan expose an effective Host-owner principal
without rewriting historical files. New Session manifests are stamped before
publication. Restart/replacement preserves ownership; a fork preserves the
source Session's owner but records the device that initiated the fork.

This is only the persistence and attribution foundation for a future shared
Host. Today all paired Controllers remain owner-equivalent. Per-principal
Session filtering and authorization must land before non-owner Controller
enrollment is safe: list/bootstrap/output/artifacts and every Session
effect must all enforce `request principal == session owner` on the Host.

`HostedSessionManifest` in `session_host.rs` is the on-disk host record.

Important fields:

- `state`: `running` or `exited`
- `pid`
- `pid_started_at`: kernel-reported start time (ms epoch) of the process `pid`
  refers to, captured when the pid was recorded. Kill/reap paths (native
  `terminateHost`, host `reap_dead_sessions`) must verify a live process
  against it before signaling anything — under agent load the pid counter
  wraps in under an hour, so a stale manifest's pid routinely points at an
  unrelated live process, and an unverified `kill(-pid, SIGKILL)` takes out an
  innocent session's process group (this killed random live agents until
  2026-07-09). Legacy manifests omit it: identity is then provable only via a
  positive argv match on the session id, and a session that can't be
  positively identified is cleaned up without being signaled.
- `host_build_id`: optional build identity for the `unpeel-host` binary that
  created the manifest. New hosts write it from the executable's mtime/size;
  older manifests omit it. This is diagnostic only; do not use it to decide
  whether to show restart UI.
- `host_protocol_version`: optional stable capability/protocol version for the
  host. New hosts write it. Native restart recommendations compare this field
  to the app's required host protocol.
- `runtime.currentObservation`: optional live, display-only identity for a
  recognized agent in the Host-owned PTY foreground job. The first slice uses
  existing integration IDs such as `claude`/`codex` and includes bounded
  process diagnostics. It may change or clear as a user runs programs inside
  a blank shell. It never rewrites `SessionInfo.command`, chooses a transcript,
  or grants restart/resume/fork/context capabilities. Exited manifests do not
  advertise it as current, and remote summaries expose it separately as
  additive `activeRuntimeID` while legacy `providerID` remains launch-derived.
- `runtime_launch_generation` / `runtime_launched_at`: stable managed-launch
  generation inside this PTY and the time that generation began. Direct
  managed launches start at generation 1; blank terminals stay at 0. A
  successful in-place Resume Agent advances the generation so activity and
  hook evidence from the prior process cannot latch onto the new one.
- `runtime_launch_output_offset`: the `output.bin` boundary captured just
  before the current in-place relaunch command is submitted. Resume-failure
  detection scans from this boundary rather than matching an error retained in
  older scrollback.
- `runtime_launch_pending`: Host-owned duplicate-submission latch. Managed
  startup begins pending, and Resume Agent publishes it before the irreversible
  PTY write. It clears only after the expected runtime is observed or the
  shell-side completion wrapper proves the launch returned without one. The
  Controller wire spelling is additive `runtimeLaunchPending`; omission from
  an older summary decodes as `false`. While true, every frontend suppresses
  Resume Agent and the Host rejects another submission.
- `heartbeat_at`

A live control-socket Kill stays inside the Host's owned PTY boundary. On
Unix, the Host reads the terminal's current foreground process group, verifies
with `getsid` that it belongs to the still-unreaped child session created by
`portable-pty`, sends TERM then bounded KILL to that verified group, and kills
the exact owned wrapper child. The output reader uses a bounded poll so a
descendant retaining the slave cannot pin the manifest in `running`; buffered
termination output is drained first. Never signal an unverified process group.

## Persistence, Restart, and Resume

- `~/.unpeel/app-state.json` holds projects, presets, theme, Session pins in
  `pinned_sessions`, and additive plain-group `pinned_at` markers. It is the
  shared on-disk contract. Desktop Pin/Unpin appears only in the Session or
  group row's context menu; the sidebar renders a passive pin icon only after
  that row is pinned. Session pins form the top section of their owning group;
  pinned child groups are stably partitioned above the parent's ordinary mixed
  rows without destroying manual order. In the native detached drag, either
  kind remains sortable within that pinned partition; crossing its sidebar
  boundary is refused on drop, while Session-to-pane drops remain available
  because pane membership is Controller presentation state, not Session
  organization. Previously migrated **Pinned** child
  groups remain ordinary groups. Presets are read and written
  there by both frontends as their single source of truth; some other native
  fields still use UserDefaults overlays or the shared marker/order files
  documented here.
- Manual sidebar session order is shared separately in
  `~/.unpeel/session-order.json`. Both desktop and the (now-removed) TUI preview
  row movement in memory while dragging, then take the shared lock and persist/broadcast the
  final order once on drop. Cancelling a drag restores the last durable order
  without writing.
- Fork-only: that list can rank a project's child folders too. A Host-served
  list names its folders only once a drop leaves one out of its default slot
  (a folder moved, or a Session dropped above a folder), or the list already
  ranks one; a Session-only drag stays Sessions-only. A list that ranks a folder
  renders new Sessions above the folders and keeps stopped rows at their ranks.
  An expanded folder collapses as it lifts, drags in the one-slot gap, and comes
  back open when the drag ends; the collapse is never saved. On a Host-served
  list a pinned folder reorders among the pinned folders only, and nothing else
  gets a slot above them, since a row dropped there floats back below them.
- Each group (project, plain group, worktree, cwd bucket) can instead sort its
  sessions by shared lifecycle recency ("Recently updated" — pinned Sessions
  remain in their separate top section; live rows use the Recent rank, then
  the capped stopped preview forms a bottom section; no read-receipt
  priority).
  The lifecycle timestamp is `created_at` as the floor, command-aware real
  activity (hook seed, otherwise parsed-screen change / legacy output), and
  final manifest `updated_at` only after exit; a running heartbeat never
  counts. The row renders that same timestamp, so the age shown beside it
  always explains its position. The `"date"` mode value is kept for
  compatibility: `session_sort_modes` in `app-state.json`
  maps group id → `"date"` (absent = custom, the manual order). Both frontends
  offer it from the folder context menu ("Sort sessions"); while date sort is
  active drag re-ordering is disabled, and the stored manual order is kept so
  switching back restores the old arrangement.
- Lifecycle operations are serialized across processes by a per-session file
  lock. **Resume Agent** is offered only after a managed runtime has exited or
  crashed back to its still-live interactive shell. The Host freshly verifies
  that the original shell executable and interactive-login invocation still
  identify the owned Session leader, that it owns the terminal foreground, and
  that a complete owned-session scan contains no retained expected job,
  stopped/background job, or different recognized runtime. A process-scan
  failure is also a denial. Only then may it write the Host-derived resume
  command into the same PTY; it never stops or replaces an active runtime. The
  Session id, host pid, socket, `output.bin`, artifacts, `created_at`, title,
  pin/order metadata, grants, and approvals stay put. Passive observation in a
  blank terminal cannot authorize it. If the **Host** crashed instead, its
  health refresh marks the terminal stopped only when the recorded child is
  definitively absent or its PID was recycled; healthy or unknown-live process
  ownership remains non-resumable. Ordinary **Resume** then creates a
  replacement Host. **Reload
  Terminal** remains the distinct maintenance/recovery action for replacing a
  healthy live Host. Replacement paths retain the existing
  metadata/reference transfer rules. Remove prunes all shared references. See Resume recipes below.
- When a Session's launch command exits, the startup script writes its exit
  status (`0`, the command's code, or 128 + signal) to
  `<session dir>/startup-exit` — a temporary file renamed into place — before
  it execs the fallback login shell; `session_host::read_startup_exit` reads
  it. A launch clears a stale record first and refuses to start if it cannot.
  Commands typed later in the fallback shell and Resume Agent's in-place
  relaunch are not recorded, and the manifest's `exit_code` stays the PTY
  child's (the fallback shell's).
- A create's initial text is typed by `initial_text::deliver`: as soon as
  the control socket exists (`initialTextWhen: "attached"`, the default), or
  with `"agentReady"` only after the agent's first readiness signal after
  launch — a program status idle record, a hook seed reporting idle, or the
  runtime's `[screen]` idle prompt (`agent_readiness`, read from the
  manifest and Session dir, so it holds whoever owns notifications). A
  Running Session with no activity is never ready, and neither is one
  showing a select menu (`menu_prompt_active`), whichever tier says idle:
  the text's Enter would answer it, as on Codex's update picker (#55).
  After 120 s nothing is typed. An `agentReady` wait's outcome lands in
  `<session dir>/initial-text.json` (`state`: `waiting`, `delivered` with
  its `signal`, `readiness_timeout`, `exited`, `host_not_ready`,
  `delivery_failed`); `attached` records nothing, as before the field.
- A Scheduled Task with instructions runs its Agent Preset as typed and
  types them through the same `agentReady` wait
  (`unpeel_serve::schedules::agent_run`). Its Run line records the phase —
  `checking` (its task's check command running before any Session, #96;
  kept on a `no_work` or check-failed line), `launching`, `waiting_ready`,
  `prompted` (with `prompted_at_ms`),
  `working` — and the worker follows it on its own activity rows, rebuilt
  every rescan in both notification-ownership modes, never on rescan's
  "finished" rule (which skips screen-tier edges). `working` is the first
  working signal after the paste (a program's `last_non_idle_at` counts, so
  a turn between two scans is not missed); `done` is the first idle or done
  edge after it, with the program's done summary, the Stop hook's reply, or
  else the reply on screen as its snippet. No readiness in 120 s is
  `failed_to_start` (the Session stays open); no working signal within 60 s
  of the paste, or an attention edge, is `needs_you` — in progress, never
  timed out or killed, still finished by a later done edge; the agent
  exiting first is `failed` with its exit code. A Host restart while a Run
  starts fails it. `UNPEEL_AGENT_WORKING_TIMEOUT_MS` shortens the 60 s
  window on test Hosts (`UNPEEL_TEST=1`).
- A `done` Run with instructions keeps following its Session while it is
  the task's latest Run (`unpeel_serve::schedules::follow`, #81): each
  later idle after the agent worked again — the worker saw it working
  (a screen-tier agent's only trace), or a program, hook or report stamp is
  newer than the Run's last line — moves `ended_at_ms` to now and the
  snippet to the newer reply, if any (a screen-tier agent has no reply of
  its own, so its snippet stays as at the first idle). The status stays
  `done`, so "Notify
  when done" fires once, at the first idle, and the next occurrence is never
  held back; the Run cutoff (#62) still counts the Session's own idle time.
  A report the Run Session sends (`sessions report` or `unpeel report`,
  accepted) is written to `<session dir>/run-report.json`
  (`schedules::run_report`, the last one wins) and the worker records it on
  the Run as `report: {status, summary, at_ms}`, in progress or done. A
  `blocked` report leaves the status alone; the Host publishes the Run
  with `needsAttention: true` (`ScheduleRun::needs_attention`, unless the
  Run failed) and Controllers show that, never reading the report
  themselves. A `done` report is the final word once the turn that sent it
  ends (a line at or after its `at_ms`). Following stops when the Session
  ends (exits, is stopped, or goes away: one line records
  `session_ended: true` and the Run stays `done`, so a Session resumed
  under the same id is never followed again), when a newer Run becomes the
  latest, and after a done report's turn; a task without instructions is
  never followed, its Session being the user's once its agent is ready.

### Recent ordering (sidebar + shared ⌘K/^K contract)

The sidebar and both palettes use one lifecycle rank: working sessions
(starting/busy) lead, then latest shared lifecycle timestamp. The sidebar
adds its persistent filing structure around that rank: all live rows first,
then the most recent stopped rows. That window is also the **keep limit**
("Stopped sessions to keep", Settings ▸ Advanced ▸ Cleanup;
`sidebar_stopped_limit` remains the compatibility key in `app-state.json`,
default 5 per group, 0 = none): the Host's retention sweep
(`unpeel-serve/src/retention.rs`) removes stopped Sessions past it, never
pinned or unread ones, re-checking under the lifecycle lock that each is
still stopped (`session_ops::remove_stopped_session`) so a Resume wins. The
sweep also never removes a Session holding files that exist nowhere else
(anything under `artifacts/`, or runtime storage pinned under the Unpeel
home such as a pre-0.7 Pi session dir); those stay on disk until the user
removes them, and the sweep re-checks them every ten minutes. Otherwise the
sidebar is the whole list; the provider's own history still holds removed
conversations. Reading/marking a Session does not move it. Everything is derived
from shared Host artifacts and `updatedAtUnixMs` is published to Controllers,
so local, headless, and remote views do not invent their own recency from
Controller-local files. The Rust helpers are
`session_ops::latest_lifecycle_ms` / `recents_recency_ms`; the now-removed
TUI's rows were sorted by `sessions::compare_recent`. The app's in-memory `sessionMRU` survives only
for the ⌃Tab switcher, which is deliberately within-app selection order, not
the shared list.

The full **All recent** page remains an event history: Active work first, then
persisted start/input/finish/exit events newest-first. A session list can show
only one row per session, so its lifecycle rank is the latest shared event that
corresponds to that history.

### Stopping sessions (archive removed)

**Stop is the non-destructive end of a Session; Remove stays the destructive
one.** There is no archive (removed in protocol minor 23): agent terminals
have Resume, so a stopped Session simply stays in the sidebar as a resumable
stopped row. Stop ends the hosted PTY (the same identity-guarded kill path as
Remove, plus `__browser_cleanup__`) and keeps the Session dir's manifest,
title, artifacts, and provider id — but truncates `output.bin`: Resume starts
a replacement terminal and never replays the old journal, and kept journals
were what grew `app-sessions/` into gigabytes. A Session that exits on its own
keeps its output (it may explain why it died). So does a **Run Session** (its
`spawned_by` is `schedule:<task id>`), agent or script, whoever stops it: the
next Run stopping it as it comes up, auto-stop, or the user
([ADR 0006](../adr/0006-a-stopped-run-session-keeps-its-output.md)).
`unpeel logs <id>` and the MCP `sessions read_output` action read it. Its
row carries `keptOutput: true` while it is stopped with bytes past the
retention floor (`run_sessions::publish`, both row builders), and the Mac app
then shows that output read-only in its terminal area instead of the stopped
placeholder, with Resume in the bar above it (`KeptOutputView`). The app
reads it with one tail read of `GET /mobile/output` (no offset, the bridge's
`outputTail` resource operation, so no output cursor moves) through the
selected scope's Host connection, Local included, never from disk. The
journal's own cap still applies, and it goes with the directory when Run
retention removes the Session (five stopped Runs per task). Resume of a
stopped Run still starts a fresh terminal. Each `unpeel serve` worker
start migrates legacy `archived.json` Sessions to plain stopped rows
(`session_ops::migrate_archived_sessions`: marker and scrollback dropped).

**Sidebar model (`sidebarLists` in `UnpeelStore`):** each project's list is
pins, then ACTIVE (live) subtree blocks — never truncated — then stopped
blocks capped at `sidebarVisibleSessionLimit` (the keep limit above); the
default is 5. Unread stopped rows stay past the cap and are never removed.
"Recently updated" applies the shared lifecycle rank inside the live and
stopped sections; the final exited manifest timestamp makes a newly stopped
row recent. The phone mirrors the model from the same Host snapshot.
`invalidateSidebarLists()` is the choke-point for these lists' inputs
(pins, order, stopped windowing, inline confirm and rename state, approval
attention, which tree is displayed). An input invalidates only when its value
changes. A Host projection uses the per-project form, which only drops the
projects that changed, so an unchanged bootstrap rebuilds nothing (#48). A
cancelled drag invalidates itself. The live PROJECTS rows
(`sidebarTreeRows`, #44) are the flattener's output over the displayed
tree. They are cached against a key of that tree, expansion, hidden pane
members and the choke-point's revision.

Stop vs Remove is offered from Host resume evidence, published as
`capabilities.resumable` on every Session summary: the launch names a managed
runtime with a resume recipe AND this exact Session has durable
provider-owned state (a non-empty provider transcript, a real lifecycle event
paired with its provider id, or populated managed per-Session storage). A
pre-minted id or empty directory alone is not enough. Non-resumable live rows
offer Remove instead. Older Controllers still send the retired
`archived: true` organization patch; the Host runs Stop for it.

The single Settings ▸ Advanced ▸ Cleanup picker is **"Auto-stop inactive
terminals"**: resumable sessions continuously idle past the cutoff get Stop —
skipping pinned, unread-attention, busy, and any Session without exact
durable resume evidence — and never delete anything. Its continuous-idle
clock uses the same shared lifecycle timestamp as Recently updated; raw
terminal repaints cannot keep a hook-owned idle agent alive forever. The knob
is shared state: `auto_stop_archive_minutes` in `app-state.json` (the key
keeps its archive-era name; absent = on at 1 day, explicit 0 = off); the
sweep runs in the `unpeel-serve` driver (`auto_stop.rs`). A Run Session
stops after two idle hours when the picker says longer, and never when it
says Off (#62; detail in [serve.md](serve.md#auto-stop-sweep-why-a-session-was-not-stopped)).

### Restart Recommendation API

Long-lived sessions can survive an app update and keep running an older
`unpeel-host`. The native app does not force-kill them. Instead it exposes a
small session-level restart recommendation API:

- `crates/unpeel-core/src/session_host.rs` writes `host_build_id`,
  `host_protocol_version`, the managed runtime generation, and registration
  evidence plus the saved MCP domain grants into every hosted-session
  manifest. Treat `host_build_id` as
  diagnostic only. `host_protocol_version` is the stable compatibility lever;
  bump it only when an existing live host should recommend restart to pick up a
  protocol/capability change. `mcp_client_registered` records whether the
  Sessions MCP client was actually injected into a managed launch; a blank
  shell is `false` even if `mcp_enabled` lets a manually configured provider
  use the local server. Browser uses the same grant/evidence split.
- `UnpeelStore.restartRecommendations` is the native derived API:
  `[session id: SessionRestartRecommendation]` (a `{ token, message, action }`
  value). It
  is rebuilt during `rescan()` from live manifests by
  `restartRecommendation(for:)`. Missing
  `host_protocol_version` is treated as unknown and does **not** recommend
  restart by itself, because older sessions may be functionally fine but
  predate the metadata field.
- **One trigger today:** the live host's `host_protocol_version` is older than
  the app's required version (token `host-protocol:<n>`).
  (An earlier `mcp-access:on` trigger was removed — sessions launch with the
  MCP client by default, and the host's per-call gate handles revokes live.)
- `TerminalArea.swift` renders `RestartRecommendedBar` directly under the
  title bar and above the terminal when the selected live session has a
  recommendation. The recommendation carries its operation: an old known
  Host protocol calls **Reload Terminal**, because only replacing the Host can
  update it.
- The X button only dismisses the current recommendation token. Dismissals are
  stored in `NativeOverlay.restartRecommendationDismissalsKey` and pruned with
  the session. Raising the required host protocol changes the token, so the bar
  can appear again for sessions that report an older known protocol.

Since 2026-09-07 both Reload Terminal on a live Session and **Restart App**
(an App pane's menu) use `session.reload` (`/mobile/session-action#reload`,
protocol minor 16): the Host stops the live host (identity-verified) and
relaunches the same command under the **same Session id**, so the row's
filing, title, pin, approvals, and an App's panel binding all survive; the
old host's scrollback and artifacts do not. The Mac pane re-attaches
because `SurfaceCache` keys a live pane on the host's pid + start time and
rebuilds it when that identity changes under the same id. Hosts without
the capability get the older stopped-only replacement restart.

Use this API for "session should restart, but does not have to restart right
now" cases. If a future feature needs a restart to apply safely, add a stable
recommendation token/reason/action through
`restartRecommendation(for:)`
instead of introducing a second banner path. Avoid build timestamp/mtime
comparisons for restart UI; they are too noisy after ordinary rebuilds and
signing.

### Resume recipes

`session_ops::relaunch_command` is the canonical Rust derivation used by both
in-place Resume Agent and replacement restore/handoff paths. The live Host
owns `SessionHostCommand::ResumeAgent`; local callers use
`session_ops::resume_agent` / `unpeel-host __resume_agent__`, and Controllers
use the additive protocol-minor-6 `session.runtime.resume` capability with the
`resume_agent` action. Legacy `restartAgent`/`restart_agent` decoding and route
support remain for compatibility only: current summaries omit the old
per-Session capability and current clients do not surface it. The older
`unpeel-host __resume__` derivation remains for operations that need a command
before spawning a Host. `ResumeCommand.hostRelaunchCommand` is the native thin
caller; its Swift derivation remains a shipped fallback until the Host path has
lived for one release. The result makes the agent pick up its previous
conversation through three mechanisms, in order of strength:

The Host is authoritative even when a Controller cached an eligible summary.
Immediately before input it repeats the owned-login-shell, foreground, retained
job, and pending-launch proofs described above. It sets
`runtime_launch_pending` before writing Ctrl-U plus the command as one PTY
submission; duplicates receive a conflict until the expected runtime appears or
the completion wrapper returns control. This preserves terminal output and
scrollback but does not add a promised entry to the user's shell command
history.

- **Hook-captured precise** (every provider whose integration is installed; the capture also records which runtime spoke, `provider_runtime` in `provider-session.json`, so a hand-typed agent in a blank terminal is transcript-backed and auto-titled exactly like a preset launch — `transcripts::transcript_provider_for_manifest` resolves launch command → captured runtime → live observation): the provider forwards its conversation id in hook POSTs (`session_id`/`thread_id`/`conversation_id`…). The native hook server captures it (`HookEvent.providerSessionID`, `HookServer.swift`) and `UnpeelStore` persists a `unpeel-id → provider-id` map in a UserDefaults overlay (`NativeOverlay.providerSessionIDsKey`), pruned with the session in `pruneNativeState`; replacement Resume reads it **before** the prune, with the manifest's `provider_session_id` as fallback. Precise forms per CLI: `claude`/`gemini`/`grok`/`cursor-agent`/`copilot --resume <id>`, `cline --id <id>`, `codex resume <id>`, `amp threads continue <id>`, `opencode --session <id>`. Capture is latest-wins and outranks an id the user wrote into the launch command, so a user who switches conversations *inside* the tool (`/resume`, `/clear`) re-targets later resume to the conversation they actually ended up in; claude reports the switch immediately (its `SessionStart` hook, forwarded as metadata-only `HookSeen`, fires on in-tool resume/clear with the new id), other providers on their next hook-bearing event. Nothing mints an id at launch any more: a command runs exactly as typed, and the first hook event is what makes a Session precisely resumable.
- **Older managed storage**: launches from earlier builds pinned pi to `--session-dir ~/.unpeel/pi-sessions/<session-id>`. Such a command keeps its directory across resumes and `confirmRemoveSession` still reaps it on true removal (`unpeelManagedPiSessionDir`); new pi launches run as typed and resume with pi's own `--continue`.

A blank terminal (empty launch command) where the user hand-typed an agent resumes that agent: the recipe is derived from the primary command alias of the runtime the hooks captured (`provider_runtime`) (`session_ops::resume_base_command`). The exception is an agent the user quit back to the shell: the Host stamps `agent_returned_to_shell_at` on a *proven* return to the owned login shell (never on a bare observation timeout, which also fires as a dying Session winds down), and when that stamp is newer than the last hook event the shell comes back instead. A different agent observed in the foreground never inherits the captured conversation.

Sessions with none of the above (or launched by older builds before an id was captured) fall back to the provider's **continue-last** flag (`codex resume --last`, `gemini --resume latest`, `amp threads continue --last`, `--continue`). Exact for worktree sessions (own cwd); in a shared project root it resumes whichever conversation ran there most recently. Cline is the exception: it has no continue-last flag, so an older id-less session opens `cline history` for an explicit choice.

The rewrite is idempotent (skips when a resume flag is already present;
replaces a stale id with the freshly-captured one) and shared by native and
headless lifecycle paths. An in-place relaunch commits the rewritten stable
command only after its bytes were accepted by the same PTY, advances
`runtime_launch_generation`, and clears the old durable hook seed. Fresh
Sessions launched by user/controller flows never resume.


### Titling from a resumed conversation

When a provider-id capture *changes* a session's conversation identity (the user ran `/resume` inside the tool — the typed line was a slash command, which auto-titling skips), the still-untitled session is titled from the conversation it now points at: `transcripts::auto_title_session_from_transcript` reads the transcript head (Claude's `summary` record when present, else the first real user prompt; compact-continuation preambles and anything `normalize_prompt_title` rejects fall through) and applies it via `apply_manifest_auto_title`, so all the settled/custom-title rules hold. It refuses the `cwd_match` transcript fallback — only an id- or captured-path-anchored resolution may title, since cwd discovery can land on a different conversation. Triggers: the app shells `unpeel-host __auto_title__ <id>` from `recordProviderMetadata` when the provider-id map changes; the `unpeel serve` hook listener calls it in-process when `session_ops::set_provider_session` reports a marker change (so headless hosts title too; the now-removed TUI's hook listener did the same). Best-effort and idempotent — no transcript yet, settled title, or nothing normalizable all no-op.
