"""Real journalctl selection on an offline disposable systemd VM.

Install Arivo with SSH protection and SSH administration enabled. The
fixture creates its own short-lived unit and writes synthetic TEST-NET
events. No SSH connections, host configuration edits or journal erasure.
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import uuid

from lab_migration import peer
from lab_services import require_guest, root
from lab_ssh_https import https_panel


# journald supplies trusted _PID, _BOOT_ID, _COMM, _SYSTEMD_UNIT and times.
# Use a dedicated test instance even on Ubuntu versions shipping ssh@.service.
WRITER = r"""
import ctypes
import socket
import sys
import time
assert ctypes.CDLL(None).prctl(15, b"sshd", 0, 0, 0) == 0
with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sender:
    sender.connect("/run/systemd/journal/socket")
    def write(line):
        sender.send(("SYSLOG_IDENTIFIER=arivo-journal-fixture\nMESSAGE=" + line + "\n").encode())
    if "other" in sys.argv:
        for i in range(1100):
            write("Accepted publickey for root from 192.0.2.17 port 43003 ssh2")
            if i % 100 == 99:
                time.sleep(.025)
        time.sleep(.5)
        sys.exit(0)
    for i in range(1100):
        write(f"Failed password for root from 192.0.2.17 port {30000+i} ssh2")
        if i % 100 == 99:
            time.sleep(.025)
    for port in range(42000, 42005):
        write(f"Invalid user fixture-invalid from 198.51.100.27 port {port}")
        write(f"Connection closed by invalid user fixture-invalid 198.51.100.27 port {port} [preauth]")
    write("Accepted password for root from 192.0.2.17 port 43001 ssh2")
    write("Accepted publickey for root from 192.0.2.17 port 43002 ssh2")
    # Keep the process available until journald consumes its final datagrams.
    time.sleep(1)
"""


def publish():
    name = "ssh@arivo-lab-" + uuid.uuid4().hex + ".service"
    unit = "/run/systemd/system/" + name
    start = int(time.time())
    assert not Path(unit).exists()
    with tempfile.TemporaryDirectory(prefix="arivo-journal-") as work:
        script = Path(work) / "writer.py"
        script.write_text(WRITER)
        path = "/run/" + name + ".py"
        config = Path(work) / "test.service"
        config.write_text(f"""[Unit]
Description=Arivo synthetic OpenSSH journal fixture
[Service]
Type=oneshot
User=nobody
NoNewPrivileges=yes
ProtectHome=yes
ProtectSystem=strict
PrivateTmp=yes
RestrictAddressFamilies=AF_UNIX
TimeoutStartSec=30
ExecStart=/usr/bin/python3 -I -B {path}
""")
        try:
            root("install", "-m", "0644", str(script), path)
            root("install", "-m", "0644", str(config), unit)
            root("systemctl", "daemon-reload")
            assert root("systemctl", "show", "-p", "FragmentPath", "--value", name) == unit
            root("systemctl", "start", name)
            # A matching process name in a different unit is not an SSH login.
            unrelated = "arivo-lab-journal-" + uuid.uuid4().hex + ".service"
            root("systemd-run", "--quiet", "--wait", "--collect", "--unit=" + unrelated,
                 "--uid=nobody", "/usr/bin/python3", "-I", "-B", path, "other")
            root("journalctl", "--sync")
            noise = root("journalctl", "--no-pager", "-o", "cat",
                         "_SYSTEMD_UNIT=" + unrelated, "_COMM=sshd")
            assert noise.count("port 43003") == 1100
            end = int(time.time())
            print("journal fixture interval", start, end, flush=True)
            def sample(label, limit, *args):
                raw = root("journalctl", "--no-pager", "--reverse", "--output=json",
                           "--lines=" + str(limit), *args, "--output-fields=MESSAGE,_COMM,_PID,_BOOT_ID")
                rows = [json.loads(line) for line in raw.splitlines() if line.startswith("{")]
                times = [int(row["__REALTIME_TIMESTAMP"]) for row in rows]
                counts = {kind: sum(row.get("MESSAGE", "").startswith(kind + " ") for row in rows)
                          for kind in ("Accepted", "Failed", "Invalid", "Connection")}
                messages = sum("MESSAGE" in row for row in rows if row.get("_COMM") == "sshd")
                print("journal", label, "limit", limit, "returned", len(rows), counts,
                      "newest_us", times[:1], "oldest_us", times[-1:],
                      "daemon", sum(row.get("_COMM") == "sshd" for row in rows),
                      "messages", messages, "ordered", times == sorted(times, reverse=True), flush=True)
                if label == "whole unit":
                    assert messages == 1112, messages
                    assert counts == {"Accepted":2, "Failed":1100, "Invalid":5, "Connection":5}, counts
                return len(rows), counts["Accepted"], times == sorted(times, reverse=True)

            fixed = ["--unit=" + name, "--since=@" + str(start), "--until=@" + str(end)]
            sample("whole unit", 1500, "--unit=" + name)
            sources = ["_SYSTEMD_UNIT=ssh.service", "_SYSTEMD_UNIT=sshd.service",
                       "+", "_SYSTEMD_SLICE=system-ssh.slice",
                       "+", "_COMM=sshd", "_COMM=sshd-session", "_COMM=sshd-auth"]
            sample("unfiltered security candidates", 120, "--since", "-24h", *sources)
            sample("unfiltered alert candidates", 1025, "--since", "@" + str(start), *sources)
            selected = root("journalctl", "--no-pager", "--reverse", "--output=json",
                            "--output-fields=MESSAGE,_SYSTEMD_UNIT", "--lines=1220",
                            "--since", "@" + str(start), *sources)
            print("journal newest 1220 candidates including unrelated rows",
                  len(selected.encode()), "bytes", flush=True)
            checks = [(n,sample("fixed", n, *fixed)) for n in (120,240,500,1025,1500)]
            for limit,(size,accepted,ordered) in checks:
                assert (size == limit if limit <= 1025 else 1112 <= size <= limit), (limit,size)
                assert accepted == 2 and ordered, (limit,accepted,ordered)
        finally:
            root("rm", "-f", "--", unit, path)
            root("systemctl", "daemon-reload")
    return start


def check(panel, node, start):
    def call(method, **params):
        return panel.send("nodes/" + node + "/" + method, params)

    rows = call("security")["items"]
    ports = [row["port"] for row in rows if row.get("kind") == "ssh"
             and row.get("ip") == "192.0.2.17" and row.get("outcome") == "accepted"]
    assert ports == [43002, 43001], "Recent successful SSH logins are missing or out of order"
    history = call("ssh-access", user="root")["history"]
    diagnosis = call("ssh-diagnose", user="root", address="192.0.2.17", port=22)["events"]
    for events, count in ((history, 24), (diagnosis, 10)):
        assert len(events) == count
        assert [row["outcome"] for row in events[:3]] == ["accepted", "accepted", "denied"]
        assert events[0]["labels"]["method"]["key"] == "server.trace.ssh_key"
        assert events[0]["method"].startswith("SSH · ")
    request = dict(since=start, journal=True, keys=False, login_names=True)
    observed = call("ssh-protection-sample", **request, failure_details=True, auth_method=True)
    # 1024 trusted rows, with five pairs of records each describing one event.
    assert observed["partial"] and len(observed["journal"]) == 1019
    assert sum(v["accepted"] for v in observed["journal"]) == 2
    assert [v.get("method") for v in observed["journal"] if v["accepted"]] == ["password", "publickey"]
    assert all("method" not in v for v in observed["journal"] if not v["accepted"])
    assert sum(v.get("invalid", False) for v in observed["journal"]) == 5
    assert "fixture-invalid" not in json.dumps(observed)
    again = call("ssh-protection-sample", **request)
    assert again["journal"] == [{k: v for k, v in e.items() if k not in ("invalid", "method")}
                                for e in observed["journal"]]
    previous = call("ssh-protection-sample", **request, failure_details=True, auth_method=False)
    assert previous["journal"] == [{k: v for k, v in e.items() if k != "method"}
                                   for e in observed["journal"]]


def main():
    require_guest()
    if not (__debug__ and os.environ.get("ARIVO_LAB_VM") == "yes"
            and socket.gethostname().startswith("arivo-lab-")
            and {p.name for p in Path("/sys/class/net").iterdir()} == {"lo"}):
        raise SystemExit("Use a new offline arivo-lab-* VM with loopback only")
    version = subprocess.check_output(["journalctl", "--version"], text=True).splitlines()[0]
    # A stock Ubuntu guest may have activated only ssh.socket. The fixture
    # needs sshd -T but does not open a connection or start a listener.
    runtime = Path("/run/sshd")
    if not runtime.exists():
        assert not runtime.is_symlink()
        root("install", "-d", "-m", "0755", str(runtime))
    with https_panel() as panel, tempfile.TemporaryDirectory() as home, peer(panel, Path(home)) as (agent, _):
        start = publish()
        for node in ("local", agent):
            check(panel, node, start)
    print("ok  newest_SSH_journal_local_and_mTLS_agent", version)


if __name__ == "__main__":
    main()
