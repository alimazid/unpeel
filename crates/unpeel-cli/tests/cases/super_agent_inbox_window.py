"""The Inbox batch window (fork-only, #94, ADR 0018).

`supervisor_inbox_window_seconds` lists with its default of 120 and is set
here with `unpeel settings`. With a 6 s window, two `done` reports to an idle
7501 agent queued 2 s apart are held `window` (in `sessions inbox` and in
the second report's result) and go out as one paste once the first has
waited the window, never before; an unknown `deliver` value is accepted and
ignored. With a 600 s window, a `done` report waits until `unpeel report
--now` queues one the user is waiting on: both go out at once; a `blocked`
report goes at once without the marker; and a report marked `--now` while
the agent is busy keeps its mark across a Host restart.
"""

import json
import os
import shlex
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from harness import BINARY, CRATES, run, run_cli, wait_running, TRUST_SESSION_ENV  # noqa: E402
from hook_cancellation import control, fixture_started, read_json  # noqa: E402
from super_agent_inbox import HEADER, write_fixture  # noqa: E402

WINDOW_KEY = "supervisor_inbox_window_seconds"
SHORT_WINDOW_S = 6
LONG_WINDOW_S = 600


def body(case):
    home = case.home
    home.project("p", "inbox", home.root)
    state = home.state()
    # No Controller answers approval prompts here.
    state["mcp_nonchild_write_access"] = "allow"
    # The real default: the harness's own state turns the window off for
    # every other case, so the key is dropped from the file itself.
    state.pop(WINDOW_KEY, None)
    with open(home.path("app-state.json"), "w") as handle:
        json.dump(state, handle, indent=2)
    environment = {"HOME": home.root, "SHELL": "/bin/bash"}
    os.makedirs(home.path("bin"), exist_ok=True)
    log = home.path("stdin.log")
    program = home.path("bin", "inbox-agent")
    write_fixture(home, program, log)
    home.preset(label="agent", command=shlex.quote(program), preset_id="agent")
    home.preset(label="cat", command="cat", preset_id="cat")

    def settings(*words):
        done = run_cli(home, ["settings", *words, "--json"])
        try:
            return json.loads(done.stdout or "{}"), done
        except ValueError:
            return {}, done

    listed, done = settings("list")
    case.check("settings list shows the window with its default of 120",
               WINDOW_KEY not in home.state() and listed.get(WINDOW_KEY) == 120,
               (done.stdout + done.stderr)[:600])

    def set_window(seconds):
        _, done = settings("set", WINDOW_KEY, str(seconds))
        return case.check(f"the window can be set to {seconds} s",
                          done.returncode == 0 and home.state().get(WINDOW_KEY) == seconds,
                          (done.stdout + done.stderr)[:300])

    refused = run_cli(home, ["settings", "set", WINDOW_KEY, "601"])
    case.check("a window over 600 s is refused and nothing is written",
               refused.returncode != 0 and WINDOW_KEY not in home.state(),
               (refused.stdout + refused.stderr)[:300])
    if not set_window(SHORT_WINDOW_S):
        return

    service = case.serve(env=environment)
    if not case.check("isolated Host starts", bool(service.ready(timeout=25)), service.log()):
        return

    def launch(preset):
        started = run_cli(home, ["new", "--preset", preset, "--project", "p"], env=environment)
        ids = [w for w in started.stdout.split() if len(w) == 36 and w.count("-") == 4]
        return ids[0] if ids else ""

    agent, caller = launch("agent"), launch("cat")
    ids = [agent, caller]
    if not case.check("two sessions start", all(ids) and all(wait_running(home, i) for i in ids),
                      str(ids)):
        return
    if not fixture_started(case, service, home.path("app-sessions", agent)):
        return

    def caller_env():
        return dict(os.environ, UNPEEL_HOME=home.root, UNPEEL_TEST="1",
                    UNPEEL_SESSION_ID=caller, **TRUST_SESSION_ENV)

    def mcp(session_id, action, *words):
        env = dict(caller_env(), UNPEEL_SESSION_ID=session_id)
        done = subprocess.run([BINARY, "mcp", "sessions", action, *words],
                              capture_output=True, text=True, timeout=60, env=env, cwd=CRATES)
        try:
            return json.loads(done.stdout), done
        except ValueError:
            return {}, done

    def report(summary, status, *extra):
        return mcp(caller, "report", f"session_id={agent}", f"summary={summary}",
                   f"status={status}", *extra)

    def report_now(summary):
        """`unpeel report --now`, as the caller Session."""
        done = subprocess.run([BINARY, "report", summary, "--to", agent, "--status", "done",
                               "--now"], capture_output=True, text=True, timeout=60,
                              env=caller_env(), cwd=CRATES)
        try:
            return json.loads(done.stdout), done
        except ValueError:
            return {}, done

    def inbox():
        return mcp(agent, "inbox")[0]

    def pending_item(item_id):
        return next((item for item in inbox().get("pending", []) if item.get("id") == item_id), {})

    def activity():
        return read_json(home.path("activity-state.json")).get("sessions", {}).get(agent, {})

    def published(raw_status):
        return lambda: activity().get("raw_status") == raw_status \
            and activity().get("activity_source") == "program"

    def manifest():
        return read_json(home.path("app-sessions", agent, "manifest.json"))

    def signal(data):
        # The harness's own control writes: not a person typing.
        return control(home, agent, data, origin="program")

    def pasted():
        try:
            with open(log, "rb") as handle:
                return handle.read().decode("utf-8", "replace")
        except OSError:
            return ""

    def quiet_and_idle():
        service.wait_for(published("idle"), timeout=10)
        service.wait_for(
            lambda: time.time() * 1000 - (manifest().get("screen_changed_at") or 0) >= 3_500,
            timeout=10)

    def delivered():
        return bool(service.wait_for(lambda: inbox().get("pending") == [], timeout=15))

    def lands_within(pastes, seconds):
        started = time.time()
        landed = service.wait_for(lambda: pasted().count(HEADER) >= pastes, timeout=seconds)
        return bool(landed), time.time() - started

    try:
        case.check("the agent is idle from its own report",
                   bool(service.wait_for(published("idle"), timeout=15)), str(activity()))
        case.check("the agent's terminal has bracketed paste on",
                   bool(service.wait_for(
                       lambda: 2004 in ((manifest().get("terminal_modes") or {}).get("set") or []),
                       timeout=10)), str(manifest().get("terminal_modes")))

        # 1. Two done reports 2 s apart: held by the window, then one paste
        #    once the first has waited it. `deliver: "later"` is ignored.
        quiet_and_idle()
        first, done = report("first result", "done")
        case.check("a done report is queued", first.get("queued") is True,
                   (done.stdout + done.stderr)[:300])
        stored_at = pending_item(first.get("item_id")).get("at") or 0
        case.check("sessions inbox shows the window holding it",
                   bool(service.wait_for(lambda: inbox().get("hold") == "window", timeout=5)),
                   str(inbox())[:300])
        time.sleep(2)
        second, done = report("second result", "done", "deliver=later")
        case.check("an unknown deliver value is accepted and the report is held by the window",
                   second.get("queued") is True and second.get("delivery") == "held:window",
                   (done.stdout + done.stderr)[:300])
        case.check("and it is not marked",
                   "deliver_now" not in pending_item(second.get("item_id")), str(inbox())[:400])
        last_absent = [0.0]

        def paste_landed():
            if HEADER in pasted():
                return True
            last_absent[0] = time.time() * 1000
            return False
        case.check("the batch is pasted once the window has passed",
                   bool(service.wait_for(paste_landed, timeout=SHORT_WINDOW_S + 20)),
                   pasted()[-300:])
        waited = last_absent[0] - stored_at
        case.check("never before the first report has waited the window",
                   stored_at > 0 and waited >= SHORT_WINDOW_S * 1000 - 500, f"{waited:.0f} ms")
        text = pasted()
        case.check("one paste carries both reports",
                   text.count(HEADER) == 1 and "first result" in text and "second result" in text,
                   text[-600:])
        case.check("the agent's turn confirms the delivery", delivered(), str(inbox())[:400])

        # 2. A long window: a done report waits, until a report the user is
        #    waiting on takes it along.
        if not set_window(LONG_WINDOW_S):
            return
        quiet_and_idle()
        report("an older result", "done")
        case.check("a done report waits in the long window",
                   bool(service.wait_for(lambda: inbox().get("hold") == "window", timeout=5)),
                   str(inbox())[:300])
        now, done = report_now("the user's answers")
        case.check("unpeel report --now is queued to go out when idle",
                   done.returncode == 0 and now.get("queued") is True
                   and now.get("delivery") == "when_idle", (done.stdout + done.stderr)[:300])
        landed, after = lands_within(2, 15)
        case.check("the marked report goes out at once", landed, f"{after:.1f} s {pasted()[-300:]}")
        last = pasted().split(HEADER)[-1]
        case.check("and takes the waiting report with it",
                   "an older result" in last and "the user's answers" in last, last[-600:])
        case.check("its turn confirms the delivery", delivered(), str(inbox())[:400])

        # 3. A blocked report needs no marker.
        quiet_and_idle()
        report("stuck on a migration", "blocked")
        landed, after = lands_within(3, 15)
        case.check("a blocked report goes out at once", landed, f"{after:.1f} s")
        case.check("its turn confirms the delivery", delivered(), str(inbox())[:400])

        # 4. The mark is stored on the item: a Host restart keeps it.
        service.wait_for(published("idle"), timeout=10)
        signal("w")
        case.check("the agent turns busy", bool(service.wait_for(published("busy"), timeout=10)),
                   str(activity()))
        marked, done = report_now("relayed answers")
        case.check("a report marked --now on a busy agent is stored marked",
                   pending_item(marked.get("item_id")).get("deliver_now") is True,
                   (done.stdout + done.stderr + json.dumps(inbox()))[:500])
        service.close()
        service = case.serve(env=environment)
        if not case.check("the Host starts again", bool(service.ready(timeout=25)), service.log()):
            return
        signal("i")
        landed, after = lands_within(4, 20)
        case.check("idle again, the restarted Host pastes it without the window", landed,
                   f"{after:.1f} s {inbox()}")
        case.check("it carries the marked report", "relayed answers" in pasted().split(HEADER)[-1],
                   pasted()[-300:])
        case.check("and its turn confirms it", delivered(), str(inbox())[:400])
    finally:
        try:
            signal("q")
        except OSError:
            pass
        for session_id in ids:
            if session_id:
                run_cli(home, ["rm", session_id], env=environment, timeout=45)


if __name__ == "__main__":
    run("super_agent_inbox_window", body)
