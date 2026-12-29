"""Exercise real upgrades without systemd, a public listener or a privileged socket.

Pass trusted local Linux x86_64 executables in ascending version order. The
first executable should be v0.3.3. A direct jump to the last version works too.
"""
from contextlib import contextmanager
import json
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib import error, request
import uuid

from http_smoke import Panel


@contextmanager
def serve(binary, home):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    addr = f"127.0.0.1:{port}"
    panel = Panel("http://" + addr)
    command = [binary, "--home", home, "serve", "--listen", addr]
    app = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(120):
            if app.poll() is not None:
                raise RuntimeError("Panel exited during migration")
            try:
                with request.urlopen(panel.base + "/healthz", timeout=1) as resp:
                    if resp.read() == b"ok":
                        break
            except error.URLError:
                time.sleep(.05)
        else:
            raise TimeoutError("No health response")
        yield panel
    finally:
        if app.poll() is None:
            app.terminate()
            app.wait(timeout=10)
        assert app.returncode == 0


def exercise(binaries):
    # No settings or credentials from an existing machine are copied.
    with tempfile.TemporaryDirectory(prefix="arivo-upgrades-") as home:
        password = secrets.token_urlsafe(24)
        first = binaries[0]
        code = subprocess.check_output([first, "--home", home, "setup-code"], text=True).strip()
        app_key = job = cleanup = None
        change = {"request_id": str(uuid.uuid4()), "minutes": 5}
        initial = None
        for index, binary in enumerate(binaries):
            version = subprocess.check_output([binary, "--version"], text=True).split()[1]
            major, minor = map(int, version.split(".")[:2])
            assert major == 0 and minor >= 3
            if index == 0:
                assert version == "0.3.3"
            with serve(binary, home) as panel:
                if index == 0:
                    ticket = panel.send("auth/begin", {"name": "admin", "code": code})["ticket"]
                    panel.token = panel.send("auth/activate", {"method": "password",
                        "ticket": ticket, "password": password})["token"]
                    panel.node("save-storage", change)
                    cleanup = panel.node("cleanup-policy")["policy"]
                    cleanup.update(mode="off", days=[22, 32, 12, 35], selected=[True, False, True, False])
                    panel.node("save-cleanup", {"request_id": str(uuid.uuid4()), "policy": cleanup})
                    initial = next(row["message"] for row in panel.node("events") if row["kind"] == "service")
                else:
                    panel.token = panel.send("auth/login", {"name": "admin", "password": password})["token"]
                    # Same UUID and payload must not execute a second write.
                    panel.node("save-storage", change)
                    panel.node("save-storage", change | {"minutes": 1}, 400)
                assert panel.node("storage")["minutes"] == 5
                assert panel.node("cleanup-policy")["policy"] == cleanup
                assert panel.node("overview")["ts"] > 0
                if minor >= 5:
                    from control_scenarios import machine, policy
                    if not app_key:
                        app_key = panel.send("panel/api-keys", {"action": "create", "name": "reader",
                            "policy": policy(zones=["servers"])})["token"]
                    assert machine(panel, app_key, "control/nodes/local/storage", {})["minutes"] == 5
                    machine(panel, app_key, "control/nodes/local/save-storage",
                            {"request_id": str(uuid.uuid4()), "minutes": 1}, 403)
                    assert app_key not in json.dumps(panel.send("panel/api-keys", {"action": "list"}))
                if minor >= 6:
                    if not job:
                        spec = dict(title="Offline check", targets=["local"], cron="0 8 * * 1",
                                    action="inventory", zone="UTC", paused=True)
                        job = panel.send("panel/job-save", {"job": spec})["id"]
                    jobs = [r for r in panel.send("panel/jobs")["jobs"] if r["id"] == job]
                    assert len(jobs) == 1 and jobs[0]["paused"] and jobs[0]["cron"] == "0 8 * * 1"
                if minor >= 9:
                    rows = panel.node("timeline", {})["items"]
                    assert any(row["message"] == initial for row in rows)
                if minor >= 10:
                    assert panel.node("disk-overview")["items"] == []
                    machine(panel, app_key, "control/nodes/local/disk-overview", {}, 403)
                panel.send("auth/logout")
            with sqlite3.connect(Path(home) / "arivo.sqlite") as db:
                assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
                assert not db.execute("PRAGMA foreign_key_check").fetchall()
                assert db.execute("SELECT COUNT(*) FROM events WHERE message=?", (initial,)).fetchone() == (1,)
            print("ok  upgrade", version, flush=True)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        raise SystemExit("Pass at least two verified Arivo executables, starting with v0.3.3")
    exercise([str(Path(p).resolve(strict=True)) for p in sys.argv[1:]])
