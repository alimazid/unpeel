"""Fork-only (#96, ADR 0021): a Scheduled Task's check command decides
whether its agent starts.

Real check commands run by a live `unpeel serve` before each scheduled Run's
agent, with a fake agent (a `claude` speaking OSC 7501, so the preset is an
Agent Preset) that records what it is typed:

* exit 0 with output: the agent starts and its instructions end with the
  "Check output:" block; the check ran in the Project folder with the task
  and Run ids, and the Run is done with check exit 0;
* exit 1: the Run is `no_work` ("the check found nothing new"), no Session
  starts, and `list_schedule_runs` returns it with checkExitCode 1;
* exit 2: the Run fails with "the check failed: it exited with status 2;
  stderr: …", and each of its 3 attempts runs the check again;
* a sleeper past the shortened timeout: the Run fails, and the check's
  whole process group is gone;
* Run now with a check starts the agent without running the check.

The writers keep it: `unpeel schedules add/edit --check` sets and clears it
and refuses it on a task without instructions, and the Super Agent's
`create_schedule` / `edit_schedule` do the same through the Host.
"""

import datetime
import json
import os
import re
import subprocess
import sys
import time
import zoneinfo

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from harness import run, run_cli  # noqa: E402

ZONE = "America/New_York"
SESSION_ID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")
QUIT = "QUIT-FAKE-AGENT"
INSTRUCTIONS = "triage the new issues"
REPLY = "Triage done."
CHECK_TIMEOUT_MS = 3_000
RETRY_SPACING_MS = 2_000

FAKE_AGENT = r'''
import base64, os, termios, time, tty
QUIT, RECEIVED, REPLY = %(quit)r, %(received)r, %(reply)r
tty.setraw(0, termios.TCSANOW)
def status(state, msg=None):
    pairs = "state=" + state + ":app=fake"
    if msg:
        pairs += ":msg=" + base64.b64encode(msg.encode()).decode()
    os.write(1, ("\x1b]7501;" + pairs + "\x1b\\").encode())
os.makedirs(RECEIVED, exist_ok=True)
path = os.path.join(RECEIVED, os.environ.get("UNPEEL_SESSION_ID", "unknown") + ".txt")
os.write(1, b"\x1b[?2004h")
time.sleep(2)
status("idle")
pending, prompted = b"", False
while True:
    data = os.read(0, 4096)
    if not data or QUIT.encode() in data:
        break
    pending += data
    with open(path, "wb") as handle:
        handle.write(pending)
    end = pending.find(b"\x1b[201~")
    if not prompted and end >= 0 and b"\r" in pending[end:]:
        prompted = True
        status("working", "Working on it")
        time.sleep(1)
        status("done", REPLY)
'''

CHECKS = {
    "found": 'echo "$PWD|$UNPEEL_SCHEDULE_ID|$UNPEEL_SCHEDULE_RUN_ID" >> "{dir}/found-ran"\n'
             'echo "#41 Crash on resume"\necho "#42 Typo in help"\nexit 0\n',
    "empty": 'echo ran >> "{dir}/empty-ran"\necho "nothing since last time"\nexit 1\n',
    "broken": 'echo ran >> "{dir}/broken-ran"\necho "gh: Not Found" >&2\nexit 2\n',
    "slow": 'echo $$ > "{dir}/slow-shell.pid"\nsleep 60 &\necho $! > "{dir}/slow-sleep.pid"\n'
            'wait\n',
    "manual": 'echo ran >> "{dir}/manual-ran"\nexit 1\n',
}


def cli(home, *args, env=None):
    return run_cli(home, list(args), env=dict({"TZ": ZONE}, **(env or {})), timeout=45)


def detail(result):
    return (result.stderr or result.stdout)[-600:]


def as_json(result):
    try:
        return json.loads(result.stdout)
    except ValueError:
        return {}


def stored(home):
    return {task["id"]: task for task in home.state().get("schedules", [])}


def lines(home, name):
    try:
        with open(home.path(name)) as handle:
            return handle.read().split("\n")[:-1]
    except OSError:
        return []


def write_files(home):
    """The fake agent and the check scripts; each check's command."""
    agent = home.path("agents", "claude")
    os.makedirs(os.path.dirname(agent), exist_ok=True)
    with open(agent, "w") as handle:
        handle.write(f"#!{sys.executable}\n" + FAKE_AGENT % {
            "quit": QUIT, "received": home.path("received"), "reply": REPLY})
    os.chmod(agent, 0o755)
    commands = {}
    for name, body in CHECKS.items():
        path = home.path("checks", f"{name}.sh")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as handle:
            handle.write("#!/bin/sh\n" + body.format(dir=home.root))
        os.chmod(path, 0o755)
        commands[name] = path
    return agent, commands


def history(home, task_id):
    try:
        return json.loads(cli(home, "schedules", "history", task_id, "--json").stdout)
    except ValueError:
        return []


def wait_history(service, home, task_id, predicate, timeout):
    service.wait_for(lambda: predicate(history(home, task_id)), timeout=timeout)
    return history(home, task_id)


def add_once(home, name, check):
    at = datetime.datetime.now(zoneinfo.ZoneInfo(ZONE)).replace(microsecond=0)
    at += datetime.timedelta(seconds=8)
    added = cli(home, "schedules", "add", name, "--project", "p", "--preset", "agent",
                "--once", at.strftime("%Y-%m-%dT%H:%M:%S"),
                "--instructions", INSTRUCTIONS, "--check", check)
    return added.stdout.strip()


def received(home, session_id):
    try:
        with open(home.path("received", f"{session_id}.txt"), "rb") as handle:
            return handle.read().decode(errors="replace").replace("\r", "\n")
    except OSError:
        return ""


def run_sessions_of(home, task_id):
    return [manifest for manifest in home.manifests().values()
            if manifest.get("session", {}).get("spawned_by") == f"schedule:{task_id}"]


def check_found(case, service, home, task_id):
    entries = wait_history(service, home, task_id,
                           lambda found: any(e.get("status") == "done" for e in found), 60)
    run = entries[0] if entries else {}
    case.check("exit 0: the agent starts and the Run is done with check exit 0",
               run.get("status") == "done" and run.get("check_exit_code") == 0
               and bool(run.get("session_id")) and run.get("snippet") == REPLY,
               json.dumps(entries)[-800:])
    typed = received(home, run.get("session_id", ""))
    block = "\n\nCheck output:\n#41 Crash on resume\n#42 Typo in help"
    case.check("its instructions end with the Check output block",
               INSTRUCTIONS + block in typed, repr(typed[-300:]))
    ran = lines(home, "found-ran")
    expected = f"{os.path.realpath(home.root)}|{task_id}|{run.get('run_id')}"
    case.check("the check ran once, in the Project folder, with the task and Run ids",
               [os.path.realpath(line.split("|")[0]) + "|" + line.split("|", 1)[1]
                for line in ran] == [expected], f"{ran} != {expected}")


def check_empty(case, service, home, task_id, reader):
    entries = wait_history(service, home, task_id,
                           lambda found: any(e.get("status") == "no_work" for e in found), 60)
    service.read_for(2)
    entries = history(home, task_id)
    run = entries[0] if entries else {}
    case.check("exit 1: the Run is no_work, with no Session, its times and check exit 1",
               len(entries) == 1 and run.get("status") == "no_work"
               and run.get("reason") == "the check found nothing new"
               and not run.get("session_id") and run.get("check_exit_code") == 1
               and run.get("started_at_ms") and run.get("ended_at_ms")
               and not run.get("retry_pending"),
               json.dumps(entries)[-800:])
    case.check("no Session started for it", not run_sessions_of(home, task_id),
               json.dumps(run_sessions_of(home, task_id))[-400:])
    listed = cli(home, "mcp", "workspace", "list_schedule_runs", f"schedule_id={task_id}",
                 env={"UNPEEL_SESSION_ID": reader})
    rows = as_json(listed).get("runs", [])
    case.check("list_schedule_runs returns the no_work Run with checkExitCode 1",
               len(rows) == 1 and rows[0].get("status") == "no_work"
               and rows[0].get("checkExitCode") == 1 and rows[0].get("sessionID") is None,
               detail(listed))


def check_broken(case, service, home, task_id):
    entries = wait_history(service, home, task_id,
                           lambda found: any(e.get("attempt") == 3 for e in found
                                             if e.get("status") == "failed"), 90)
    service.read_for(3)
    entries = history(home, task_id)
    reason = "the check failed: it exited with status 2; stderr: gh: Not Found"
    case.check("exit 2: each of 3 attempts fails on the check, with no Session",
               len(entries) == 3
               and all(e.get("status") == "failed" and e.get("reason") == reason
                       and e.get("check_exit_code") == 2 and not e.get("session_id")
                       for e in entries),
               json.dumps(entries)[-900:])
    last = next((e for e in entries if e.get("attempt") == 3), {})
    case.check("each Retry ran the check again, and the last has no Retry left",
               len(lines(home, "broken-ran")) == 3 and not last.get("retry_pending")
               and (last.get("snippet") or "").startswith("No retry left (attempt 3 of 3"),
               f"{lines(home, 'broken-ran')} {json.dumps(last)}")


def pid_alive(name, home):
    """A live process (an unreaped zombie is over) whose pid the file names."""
    try:
        with open(home.path(name)) as handle:
            pid = handle.read().strip()
    except OSError:
        return False
    state = subprocess.run(["ps", "-o", "stat=", "-p", pid], capture_output=True, text=True)
    return state.returncode == 0 and not state.stdout.strip().startswith("Z")


def check_slow(case, service, home, task_id):
    entries = wait_history(service, home, task_id,
                           lambda found: any(e.get("status") == "failed" for e in found), 60)
    first = next((e for e in entries if e.get("status") == "failed"), {})
    case.check("a sleeper past the timeout fails its Run, with a Retry pending",
               first.get("reason") == "the check failed: it was still running after 3 s"
               and first.get("retry_pending") is True and not first.get("session_id"),
               json.dumps(entries)[-800:])
    gone = service.wait_for(lambda: not pid_alive("slow-sleep.pid", home)
                            and not pid_alive("slow-shell.pid", home), timeout=5)
    case.check("the check's whole process group is gone",
               os.path.exists(home.path("slow-sleep.pid")) and bool(gone),
               "a check process survived")
    cli(home, "schedules", "rm", task_id)


def check_run_now(case, service, home, task_id):
    ran = cli(home, "schedules", "run", task_id)
    entries = wait_history(service, home, task_id,
                           lambda found: any(e.get("status") == "done" for e in found), 60)
    run = entries[0] if entries else {}
    case.check("Run now starts the agent without running the check",
               ran.returncode == 0 and run.get("status") == "done"
               and run.get("check_exit_code") is None and not lines(home, "manual-ran")
               and "Check output" not in received(home, run.get("session_id", "")),
               detail(ran) + json.dumps(entries)[-600:])


def check_cli_writes(case, home, task_id, commands):
    script = cli(home, "schedules", "add", "Script", "--project", "p", "--preset", "cat",
                 "--daily", "03:00", "--check", commands["empty"])
    case.check("add refuses a check on a task without instructions",
               script.returncode != 0 and "needs instructions" in script.stderr, detail(script))
    cleared = cli(home, "schedules", "edit", task_id, "--check", "")
    listed = {row["id"]: row for row in json.loads(cli(home, "schedules", "list", "--json").stdout)}
    case.check("edit --check '' clears it",
               cleared.returncode == 0 and "check_command" not in stored(home)[task_id]
               and listed[task_id].get("check_command") is None, detail(cleared))
    cli(home, "schedules", "edit", task_id, "--check", f"  {commands['manual']}  ")
    listed = {row["id"]: row for row in json.loads(cli(home, "schedules", "list", "--json").stdout)}
    plain = cli(home, "schedules", "list").stdout
    case.check("edit --check sets it, trimmed, and both lists show it",
               stored(home)[task_id].get("check_command") == commands["manual"]
               and listed[task_id].get("check_command") == commands["manual"]
               and f"    check: {commands['manual']}" in plain,
               json.dumps(stored(home)[task_id]) + "\n" + plain[-400:])
    bare = cli(home, "schedules", "edit", task_id, "--instructions", "")
    case.check("removing the instructions while a check is kept is refused",
               bare.returncode != 0 and "--check ''" in bare.stderr
               and stored(home)[task_id].get("instructions") == INSTRUCTIONS, detail(bare))


def check_mcp_writes(case, home, router, commands):
    def mcp(*words):
        return cli(home, "mcp", "workspace", *words, env={"UNPEEL_SESSION_ID": router})

    created = mcp("create_schedule", "name=Sweep", "project_id=p", "preset=agent",
                  'trigger={"kind":"daily","time":"04:00"}', f"instructions={INSTRUCTIONS}",
                  f"check_command={commands['empty']}", "enabled=false")
    row = as_json(created).get("schedule") or {}
    task_id = row.get("id", "")
    case.check("create_schedule saves a check command, and the row shows it",
               task_id.startswith("sch_") and row.get("checkCommand") == commands["empty"]
               and stored(home).get(task_id, {}).get("check_command") == commands["empty"],
               detail(created))
    rows = as_json(mcp("list_schedules")).get("schedules", [])
    case.check("list_schedules shows it", any(r.get("id") == task_id
                                              and r.get("checkCommand") == commands["empty"]
                                              for r in rows), json.dumps(rows)[-600:])
    edited = mcp("edit_schedule", f"schedule_id={task_id}", "check_command=")
    case.check("edit_schedule with an empty check_command clears it",
               edited.returncode == 0
               and "check_command" not in stored(home).get(task_id, {})
               and "checkCommand" not in (as_json(edited).get("schedule") or {}),
               detail(edited))
    script = mcp("create_schedule", "name=Bad", "project_id=p", "preset=cat",
                 'trigger={"kind":"daily","time":"05:00"}', f"check_command={commands['empty']}")
    case.check("a check on a task without instructions comes back with the Host's code",
               script.returncode != 0 and "check_needs_instructions" in script.stderr,
               detail(script))


def body(case):
    home = case.home
    home.project("p", "checks", home.root)
    agent, commands = write_files(home)
    home.preset(label="agent", command=agent, preset_id="agent")
    home.preset(label="cat", command="cat", preset_id="cat")
    service = case.serve(env={
        "HOME": home.root, "SHELL": "/bin/bash", "TZ": ZONE,
        "UNPEEL_SCHEDULE_RETRY_SPACING_MS": str(RETRY_SPACING_MS),
        "UNPEEL_SCHEDULE_CHECK_TIMEOUT_MS": str(CHECK_TIMEOUT_MS),
    })
    if not case.check("the Host starts with no app", bool(service.ready(timeout=25)), service.log()):
        return
    try:
        launched = cli(home, "new", "--preset", "cat", "--project", "p")
        callers = SESSION_ID.findall(launched.stdout)
        if not case.check("a Session to read from starts", bool(callers), detail(launched)):
            return
        tasks = {name: add_once(home, name, commands[name])
                 for name in ("found", "empty", "broken", "slow")}
        if not case.check("the tasks with checks are added",
                          all(t.startswith("sch_") for t in tasks.values()), json.dumps(tasks)):
            return
        check_found(case, service, home, tasks["found"])
        check_empty(case, service, home, tasks["empty"], callers[0])
        check_slow(case, service, home, tasks["slow"])
        check_broken(case, service, home, tasks["broken"])
        manual = cli(home, "schedules", "add", "Manual", "--project", "p", "--preset", "agent",
                     "--daily", "03:00", "--instructions", INSTRUCTIONS,
                     "--check", commands["manual"]).stdout.strip()
        check_run_now(case, service, home, manual)
        check_cli_writes(case, home, manual, commands)
        state = home.state()
        state["super_agent"] = {"session_id": callers[0], "since": int(time.time() * 1000)}
        home.write_state(state)
        check_mcp_writes(case, home, callers[0], commands)
    finally:
        for session_id in list(home.manifests()):
            cli(home, "rm", session_id)
        time.sleep(0.5)


run("schedules_check", body)
