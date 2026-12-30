"""Black-box checks in a disposable, offline Arivo guest with a fresh policy."""

import json
import os
import socket
import subprocess
import uuid
from pathlib import Path

from lab_remove_instance import projects, removal
from lab_services import BASIC, connect, mutate, require_guest, root, snapshot_log, stoppable


def main():
    require_guest()
    assert os.environ.get("ARIVO_LAB_VM") == "yes"
    assert socket.gethostname().startswith("arivo-lab-")
    # Docker has already created its local bridge. No physical NIC or route out.
    interfaces = {p.name for p in Path("/sys/class/net").iterdir()}
    assert interfaces <= {"lo", "docker0"} and "lo" in interfaces
    if "docker0" in interfaces:
        assert Path("/sys/class/net/docker0/bridge").is_dir()
    assert not root("ip", "route", "show", "default")
    assert not root("ip", "-6", "route", "show", "default")
    policy = "/etc/arivo/permissions.json"
    assert root("stat", "-c", "%u:%a", policy) == "0:600"
    assert set(json.loads(root("cat", policy))["enabled"]) == BASIC
    panel = connect()
    assert set(panel.node("server-permissions")["enabled"]) == BASIC
    print("ok  fresh owner has exactly five basic grants", flush=True)

    def locate(target):
        view = panel.node("services", {"refresh": True})
        return next(v for v in view["items"] if v["id"] == target)

    def worker(message):
        return "echo " + message + "; " + stoppable("/bin/busybox sleep 3600")

    label = "demo" + uuid.uuid4().hex[:8]
    app = mutate(
        panel,
        "deploy",
        config={
            "project": label,
            "instance": "test",
            "method": "docker",
            "source": "arivo-test:local",
            "start": worker("app-ready"),
        },
    )
    key = app["id"]
    current = projects(panel)[key]
    assert current["runtime"]["running"]
    source = current["runtime"]["targets"][0]
    row = locate(source)
    assert row["managed_by"] == key and row["monitor"]
    assert "app-ready" in snapshot_log(panel, source)
    history = panel.node(
        "service-log-read", {"id": source, "container": row["docker"]["id"], "period": 900}
    )
    assert any("app-ready" in text for text in history["lines"])
    assert not mutate(panel, "project-version", id=key)["available"]
    backup = panel.node("backup-status", {"id": key})
    assert backup["executor"] and backup["installed"]
    print(
        "ok  deploy, instance state, monitored history, app log, version and restic status",
        flush=True,
    )
    blocked = mutate(panel, "remove-instance", expected=400, **removal(panel, current, True))
    assert "enable apps" in str(blocked) and projects(panel)[key]["runtime"]["running"]
    for target in ("server:journal", "panel:arivo"):
        panel.node("log-export", {"target": target, "lines": 500}, 400)
    print("ok  no instance removal or system journals", flush=True)
    name = "foreign-" + uuid.uuid4().hex[:8]
    cid = root(
        "docker",
        "run",
        "-d",
        "--name",
        name,
        "--network",
        "none",
        "--read-only",
        "--cap-drop=ALL",
        "arivo-test:local",
        "/bin/sh",
        "-ec",
        worker("outside"),
    )
    try:
        target = "docker:" + name
        before = root("docker", "inspect", "--format", "{{.Id}}|{{.State.Pid}}", cid)
        identity = {"id": target, "container": cid, "phase": "running"}
        assert not locate(target)["manage"]
        if os.environ.get("ARIVO_LAB_BASIC_BROWSER") == "1":
            subprocess.run(
                ["./node", "tests/lab_basic_browser.cjs", key, source, target],
                check=True,
                timeout=1500,
            )
        else:
            mutate(panel, "service-config", **identity, monitor=True)
        status = locate(target)
        assert status["monitor"] and not status["manage"] and not status["restart"]
        for flag in ["manage", "restart"]:
            denied = mutate(panel, "service-config", 400, **identity, **{flag: True})
            assert "enable services" in str(denied)
        mutate(panel, "service-restart", 400, **identity)
        panel.node("service-log-export", {"target": target, "container": cid, "lines": 500}, 400)
        panel.node("service-log-read", {"id": target, "container": cid, "period": 900}, 400)
        assert root("docker", "inspect", "--format", "{{.Id}}|{{.State.Pid}}", cid) == before
        print("ok  external monitoring without control, journal or PID change", flush=True)
        root("arivo", "settings", "--disable", "monitoring,app-logs")
        mutate(panel, "service-config", 400, **identity, monitor=False)
        panel.node("service-log-export", {"target": source, "lines": 500}, 400)
        assert locate(target)["monitor"]
        root("arivo", "settings", "--profile", "observe")
        assert not panel.node("server-permissions")["enabled"]
        mutate(panel, "service-config", 400, **identity, monitor=False)
        assert projects(panel)[key]["runtime"]["running"]
        print(
            "ok  revocation and explicit observe reject direct writes and preserve history",
            flush=True,
        )
    finally:
        root("docker", "rm", "-f", cid)


if __name__ == "__main__":
    main()
