"""Fork-only (#90, ADR 0017): an agent's error report fails its Run, and the
Host retries it.

A fake agent (a `claude` speaking OSC 7501, so the preset is an Agent
Preset) takes its instructions and reports `working`, then `error` with an
API error as its message, on its first launch, and `working` then `done` on
its second. A Once task fires on its own a few seconds out:

* its first Run is `failed`, with the program's message as its reason, a
  Retry pending and a snippet that says so (attempt 1 of 3);
* after the shortened Retry spacing a Retry starts: a new Run of the same
  occurrence in a new Session, naming the Run it retries and its attempt,
  even though the Once task switched itself off when it fired; it ends
  `done` with the agent's reply;
* the Retry's Session stops the failed attempt's (a Superseded Run), and
  `list_schedule_runs` shows both Runs with the new fields;
* a second task whose agent errors every time gets exactly 3 attempts: the
  last one's snippet says no Retry is left, and `list_schedule_runs` shows
  it with no Retry pending.
"""

import datetime
import json
import os
import re
import sys
import time
import zoneinfo

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from harness import run, run_cli  # noqa: E402
from hook_cancellation import control, fixture_started  # noqa: E402

ZONE = "America/New_York"
SESSION_ID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")
QUIT = "QUIT-FAKE-AGENT"
ERROR = "API Error: Can't reach the API server (ENOTFOUND)"
REPLY = "Nightly report written."
RETRY_SPACING_MS = 2_000

FAKE_AGENT = r'''
import base64, os, termios, time, tty
QUIT, HOME, ERROR, REPLY, KIND = %(quit)r, %(home)r, %(error)r, %(reply)r, %(kind)r
tty.setraw(0, termios.TCSANOW)
def status(state, msg=None):
    pairs = "state=" + state + ":app=fake"
    if msg:
        pairs += ":msg=" + base64.b64encode(msg.encode()).decode()
    os.write(1, ("\x1b]7501;" + pairs + "\x1b\\").encode())
launches = os.path.join(HOME, KIND + "-launches")
with open(launches, "a") as handle:
    handle.write(os.environ.get("UNPEEL_SESSION_ID", "unknown") + "\n")
with open(launches) as handle:
    fails = KIND == "hopeless" or len(handle.read().split()) == 1
os.write(1, b"\x1b[?2004h")
os.write(1, b"HOOK_FIXTURE_PROCESS_STARTED\r\n")
time.sleep(2)
status("idle")
pending, prompted = b"", False
while True:
    data = os.read(0, 4096)
    if not data or QUIT.encode() in data:
        break
    pending += data
    end = pending.find(b"\x1b[201~")
    if not prompted and end >= 0 and b"\r" in pending[end:]:
        prompted = True
        status("working", "Working on it")
        time.sleep(1.5)
        if fails:
            status("error", ERROR)
        else:
            status("done", REPLY)
'''


def cli(home, *args, env=None):
    return run_cli(home, list(args), env=dict({"TZ": ZONE}, **(env or {})), timeout=45)


def detail(result):
    return (result.stderr or result.stdout)[-500:]


def local_now():
    return datetime.datetime.now(zoneinfo.ZoneInfo(ZONE)).replace(microsecond=0)


def stored(moment):
    """A local date-time as the Host stores it: seconds only when not zero."""
    text = moment.strftime("%Y-%m-%dT%H:%M:%S")
    return text[:-3] if text.endswith(":00") else text


def write_fake(home, kind):
    """`flaky` errors on its first launch only; `hopeless` on every one."""
    path = home.path("agents", kind, "claude")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as handle:
        handle.write(f"#!{sys.executable}\n" + FAKE_AGENT % {
            "quit": QUIT, "home": home.root, "error": ERROR, "reply": REPLY, "kind": kind})
    os.chmod(path, 0o755)
    return path


def history(home, task_id):
    try:
        return json.loads(cli(home, "schedules", "history", task_id, "--json").stdout)
    except ValueError:
        return []


def wait_history(service, home, task_id, predicate, timeout):
    service.wait_for(lambda: predicate(history(home, task_id)), timeout=timeout)
    return history(home, task_id)


def first_attempt(entries):
    return next((entry for entry in entries if not entry.get("retry_of")), {})


def retry_of(entries, run_id):
    return next((entry for entry in entries if entry.get("retry_of") == run_id), {})


def check_failed_attempt(case, service, home, task_id, at):
    entries = wait_history(service, home, task_id,
                           lambda found: first_attempt(found).get("status") == "failed",
                           timeout=60)
    failed = first_attempt(entries)
    case.check("the first Run fails on the agent's error report, with its message as reason",
               failed.get("status") == "failed" and failed.get("reason") == ERROR,
               json.dumps(entries)[-800:])
    case.check("it ran for its occurrence and says a Retry is pending (attempt 1 of 3)",
               failed.get("scheduled_for") == stored(at) and failed.get("retry_pending") is True
               and failed.get("snippet") == f"Retry pending (attempt 1 of 3 failed): {ERROR}",
               json.dumps(failed))
    return failed


def check_retry(case, service, home, task_id, failed):
    run_id = failed.get("run_id")
    entries = wait_history(service, home, task_id,
                           lambda found: retry_of(found, run_id).get("status") == "done",
                           timeout=60)
    retry = retry_of(entries, run_id)
    case.check("a Retry of the same occurrence starts in a new Session and ends done",
               retry.get("status") == "done" and retry.get("attempt") == 2
               and retry.get("scheduled_for") == failed.get("scheduled_for")
               and bool(retry.get("session_id"))
               and retry.get("session_id") != failed.get("session_id")
               and retry.get("snippet") == REPLY,
               json.dumps(entries)[-800:])
    spaced = (retry.get("started_at_ms") or 0) - (failed.get("ended_at_ms") or 0)
    case.check("the Retry started no sooner than the spacing after the failed attempt",
               spaced >= RETRY_SPACING_MS, f"{spaced} ms")
    service.read_for(3)
    case.check("the occurrence had exactly two attempts, and the failed line was never rewritten",
               len(history(home, task_id)) == 2
               and first_attempt(history(home, task_id)) == failed,
               json.dumps(history(home, task_id))[-800:])
    return retry


def check_superseded(case, service, home, failed):
    session_id = failed.get("session_id") or ""
    stopped = service.wait_for(
        lambda: home.manifests().get(session_id, {}).get("state") not in (None, "running"),
        timeout=20)
    case.check("the Retry's Session stopped the failed attempt's",
               bool(stopped), json.dumps(home.manifests().get(session_id, {}).get("state")))


def listed_runs(home, task_id, caller):
    listed = cli(home, "mcp", "workspace", "list_schedule_runs", f"schedule_id={task_id}",
                 env={"UNPEEL_SESSION_ID": caller})
    try:
        return listed, json.loads(listed.stdout).get("runs", [])
    except ValueError:
        return listed, []


def check_listed(case, home, task_id, failed, retry, caller):
    listed, runs = listed_runs(home, task_id, caller)
    rows = {row.get("runID"): row for row in runs}
    first = rows.get(failed.get("run_id"), {})
    second = rows.get(retry.get("run_id"), {})
    case.check("list_schedule_runs shows the failed attempt's pending Retry",
               first.get("status") == "failed" and first.get("retryPending") is True
               and first.get("reason") == ERROR
               and first.get("snippet") == failed.get("snippet") and "retryOf" not in first,
               detail(listed))
    case.check("and the Retry, naming the Run it retries and its attempt",
               second.get("status") == "done" and second.get("retryOf") == failed.get("run_id")
               and second.get("attempt") == 2 and "retryPending" not in second,
               detail(listed))


def add_once(home, name, preset):
    at = local_now() + datetime.timedelta(seconds=8)
    added = cli(home, "schedules", "add", name, "--project", "p", "--preset", preset,
                "--once", at.strftime("%Y-%m-%dT%H:%M:%S"),
                "--instructions", "write the nightly report")
    return at, added


def check_attempt_cap(case, service, home, task_id, caller):
    entries = wait_history(service, home, task_id,
                           lambda found: any(entry.get("attempt") == 3
                                             and entry.get("status") == "failed"
                                             for entry in found),
                           timeout=90)
    service.read_for(4)
    entries = history(home, task_id)
    by_attempt = {entry.get("attempt") or 1: entry for entry in entries}
    case.check("hopeless: an occurrence gets exactly 3 attempts, each failed on the error report",
               len(entries) == 3 and sorted(by_attempt) == [1, 2, 3]
               and all(entry.get("status") == "failed" and entry.get("reason") == ERROR
                       for entry in entries),
               json.dumps(entries)[-900:])
    second, last = by_attempt.get(2, {}), by_attempt.get(3, {})
    case.check("hopeless: each Retry names the attempt before it",
               second.get("retry_of") == by_attempt.get(1, {}).get("run_id")
               and last.get("retry_of") == second.get("run_id"),
               json.dumps(entries)[-900:])
    case.check("hopeless: the second says a Retry is pending, the last that none is left",
               second.get("retry_pending") is True
               and second.get("snippet") == f"Retry pending (attempt 2 of 3 failed): {ERROR}"
               and "retry_pending" not in last
               and last.get("snippet") == f"No retry left (attempt 3 of 3 failed): {ERROR}",
               json.dumps([second, last]))
    listed, runs = listed_runs(home, task_id, caller)
    row = next((row for row in runs if row.get("runID") == last.get("run_id")), {})
    case.check("hopeless: list_schedule_runs shows the last attempt with no Retry pending",
               row.get("status") == "failed" and row.get("attempt") == 3
               and row.get("snippet") == last.get("snippet") and "retryPending" not in row,
               detail(listed))


def body(case):
    home = case.home
    home.project("p", "retry", home.root)
    home.preset(label="cat", command="cat", preset_id="cat")
    for kind in ("flaky", "hopeless"):
        home.preset(label=kind, command=write_fake(home, kind), preset_id=kind)
    service = case.serve(env={
        "HOME": home.root, "SHELL": "/bin/bash", "TZ": ZONE,
        "UNPEEL_SCHEDULE_RETRY_SPACING_MS": str(RETRY_SPACING_MS),
    })
    if not case.check("the Host starts with no app", bool(service.ready(timeout=25)), service.log()):
        return
    try:
        launched = cli(home, "new", "--preset", "cat", "--project", "p")
        callers = SESSION_ID.findall(launched.stdout)
        if not case.check("a Session to read the history from starts", bool(callers),
                          detail(launched)):
            return
        at, added = add_once(home, "Nightly", "flaky")
        task_id = added.stdout.strip()
        if not case.check("the Once task is added", task_id.startswith("sch_"), detail(added)):
            return
        started = wait_history(service, home, task_id,
                               lambda found: first_attempt(found).get("session_id"), timeout=45)
        session_id = first_attempt(started).get("session_id") or ""
        if session_id:
            fixture_started(case, service, home.path("app-sessions", session_id))
        failed = check_failed_attempt(case, service, home, task_id, at)
        if failed.get("status") != "failed":
            return
        retry = check_retry(case, service, home, task_id, failed)
        check_superseded(case, service, home, failed)
        check_listed(case, home, task_id, failed, retry, callers[0])
        task = next((t for t in home.state().get("schedules", []) if t.get("id") == task_id), {})
        case.check("the Once task switched itself off when it fired",
                   task.get("enabled") is False, json.dumps(task))
        _, added = add_once(home, "Hopeless", "hopeless")
        hopeless = added.stdout.strip()
        if case.check("the hopeless task is added", hopeless.startswith("sch_"), detail(added)):
            check_attempt_cap(case, service, home, hopeless, callers[0])
    finally:
        for session_id in list(home.manifests()):
            try:
                control(home, session_id, QUIT)
            except OSError:
                pass
            cli(home, "rm", session_id)
        time.sleep(0.5)


run("schedules_retry", body)
