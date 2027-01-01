"""Run only inside a disposable Arivo validation guest after local installation."""
import base64
import gzip
import json
import os
import re
import socket
import subprocess
import time
import uuid
from pathlib import Path
from http_smoke import Panel, code_for
from ci_timing import measure

BASIC = {"app-deploy", "app-logs", "app-backups", "connections", "monitoring"}


def owner_code(output):
    """Match the invariant field and the label printed by older Russian installers."""
    match = re.search(r"(?m)^(?:ARIVO_SETUP_CODE|Код владельца)[ \t]+([A-Za-z0-9_-]+)[ \t]*\r?$", output)
    assert match, "No owner setup code in installer output"
    return match.group(1)


def stoppable(command):
    """Run a fixed fixture command under a PID 1 that handles Docker's TERM."""
    return ('trap \'kill -TERM "$!" 2>/dev/null || :; exit 0\' TERM; '
            + command + ' & wait "$!"')


def check_stop_signals():
    # Keep one deliberately uncooperative PID 1. In all other tests a forced
    # shutdown masks errors and adds the full grace period to every operation.
    for responsive, expected in ((True, "0"), (False, "137")):
        command = "/bin/busybox sleep 60"
        script = stoppable(command) if responsive else "trap '' TERM; exec " + command
        cid = root("docker", "run", "-d", "--init=false", "--network", "none", "--cap-drop=ALL",
                   "--read-only", "arivo-test:local", "/bin/sh", "-ec", script)
        try:
            root("docker", "stop", "--time", "1", cid)
            status = root("docker", "inspect", "-f", "{{.State.ExitCode}} {{.State.OOMKilled}}", cid)
            assert status == expected + " false", (responsive, status)
        finally:
            root("docker", "rm", "-f", cid)
    print("ok  container_stops_on_term_and_stubborn_worker_requires_force")


@measure("commands")
def root(*args):
    extra = []
    cli = args[0] == "arivo" or (args[0] == "sh" and Path(args[1]).name == "uninstall.sh")
    if cli and os.environ.get("ARIVO_CLI_PROFILE"):
        extra = ["env", "LLVM_PROFILE_FILE=" + os.environ["ARIVO_CLI_PROFILE"]]
    with measure("docker" if args[0] == "docker" else None):
        return subprocess.check_output(["sudo", "-n", *extra, *args], text=True).strip()


def require_guest():
    hosted = os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    if (not hosted and not socket.gethostname().startswith("arivo-lab-")) or os.getuid() == 0:
        raise SystemExit("Use an isolated arivo-lab-* VM as unprivileged user")


def connect(base="http://127.0.0.1:8731"):
    require_guest()
    panel = Panel(base)
    # A disposable owner. Nothing confidential is printed by the test.
    saved = Path(os.environ.get("RUNNER_TEMP", ".")) / ".owner-fixture"
    if panel.send("auth/status")["registered"] and saved.exists():
        session = json.loads(saved.read_text())
        panel.token = session["token"]
        try:
            panel.node("overview")
            return panel
        except AssertionError:
            pass
    recovering = panel.send("auth/status")["registered"]
    code = root("arivo", "setup-code", *(["--recover"] if recovering else []))
    password, secret = panel.enroll(code)
    with os.fdopen(os.open(saved, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600), "w") as out:
        json.dump({"password": password, "secret": secret, "token": panel.token}, out)
    return panel


def mutate(p, operation, expected=200, **args):
    if operation == "bind-domains" and "expected_config" not in args:
        # Older installed agents do not publish revisions. For current
        # servers, exercise the same optimistic lock as the address editor.
        current=next((v for v in p.node("projects") if v["id"]==args["id"]),None)
        if current and current.get("config_version"):
            args["expected_config"]=current["config_version"]
            if "publish" in args and "direct_running" not in args and p.node("proxy")["engine"] == "none":
                assert not current["runtime"].get("unknown"), "Direct access requires live runtime data"
                args["direct_running"] = current["runtime"]["running"]
    return p.node(operation, dict(request_id=str(uuid.uuid4()), **args), expected=expected)


def login_again(panel, path):
    """Re-enter the disposable owner after a restart without replaying a code."""
    owner = json.loads(path.read_text())
    delay = (owner.get("otp_step", -1) + 1) * 30 + .1 - time.time()
    if delay > 0:
        time.sleep(delay)
    owner["otp_step"] = int(time.time()) // 30
    panel.token = panel.send("auth/login", dict(name="owner", password=owner["password"],
                                               otp=code_for(owner["secret"])))["token"]
    owner["token"] = panel.token
    path.write_text(json.dumps(owner))


def snapshot_log(p, target, lines=500):
    service = target.startswith(("systemd:", "docker:"))
    op = "service-log-export" if service else "log-export"
    result = p.node(op, {"target": target, "lines": lines})
    assert 0 < result["lines"] <= lines
    assert "request_id" not in result
    return gzip.decompress(base64.b64decode(result["gzip"], validate=True)).decode()


def main():
    p = connect()
    check_stop_signals()
    target = "docker:weather-api"
    command = ["docker", "inspect", "-f", "{{.State.Pid}}", "weather-api"]
    if "weather-api" not in root("docker", "ps", "-a", "--format", "{{.Names}}").splitlines():
        root("docker", "run", "-d", "--init", "--network", "none", "--name", "weather-api",
             "arivo-test:local", "/bin/sh", "-c",
             "while :; do echo 'INFO gauge online'; /bin/busybox sleep 1; done")
    initial = root(*command)
    snapshot = p.node("services", {"refresh": True})
    ids = {v["id"]: v for v in snapshot["items"]}
    assert "systemd:docker.service" in ids and target in ids, snapshot["warning"]
    assert snapshot["control"]
    mutate(p, "service-config", id=target, restart=False, monitor=True)
    mutate(p, "service-restart", id=target, expected=400)
    assert root(*command) == initial
    print("ok  discover_docker_systemd_and_deny_restart")
    security = p.node("security")
    assert security["sources"]
    assert any(event["kind"] == "security" for event in security["items"])
    denied = next(event for event in security["items"] if event["kind"] == "error")
    assert denied["login"] == "owner" and denied["ip"] == "127.0.0.1"
    assert denied["outcome"] == "failed" and denied["labels"]["reason"] == "server.ops.restart_blocked"
    assert denied["reason"] == "Restart is not allowed for this service"
    assert denied["display"]["reason"] == denied["reason"]
    print("ok  denied_restart_records_owner_peer_and_policy_reason")
    print("ok  broker_journal_and_panel_audit_are_available")
    with p.stream("logs/server:journal") as stream:
        packet=next(json.loads(line[5:]) for line in stream if line.startswith(b"data:"))
        assert packet["text"] and not packet["end"]
    print("ok  server_journal_stream_without_service_selection")
    with p.stream() as stream:
        samples = []
        for line in stream:
            if line.startswith(b"data:"):
                sample = json.loads(line[5:])
                samples.append(sample)
                if target in sample["services"] and sample["services"][target]["cpu"] is not None:
                    assert sample["services"][target]["ram"] > 0
                    break
            assert len(samples) < 10, "missing cgroup counters"
    print("ok  selected_container_real_cgroup")
    with p.stream("logs/" + target) as stream:
        f = next(json.loads(line[5:]) for line in stream if line.startswith(b"data:"))
        assert "gauge online" in f["text"], "docker log did not reach browser"
    print("ok  container_log_subscription")
    assert "gauge online" in snapshot_log(p, target)
    assert snapshot_log(p, "systemd:docker.service", 2000)
    assert snapshot_log(p, "server:journal", 10000)
    assert "arivo" in snapshot_log(p, "panel:arivo").lower()
    for action, source in [("service-log-export", "server:journal"),
                           ("service-log-export", "docker:absent-test-container"),
                           ("log-export", "systemd:docker.service"),
                           ("log-export", "build:..:bad")]:
        p.node(action, {"target": source, "lines": 500}, expected=400)
    print("ok  export_native_panel_boot_journal_docker_and_systemd_logs")
    mutate(p, "service-config", id=target, restart=True)
    payload = {"id": target, "request_id": str(uuid.uuid4())}
    result = p.node("service-restart", payload)
    after = root(*command)
    assert result["ok"] and after != initial
    assert p.node("service-restart", payload) == result
    assert root(*command) == after
    mutate(p, "service-config", id=target, restart=False, monitor=False)
    print("ok  permitted_restart_runs_only_once")
    print("observer:", p.node("usage"))


if __name__ == "__main__":
    main()
