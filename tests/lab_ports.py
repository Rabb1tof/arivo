"""Port scenarios for disposable guests only. Never enable UFW or change defaults."""
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

from lab_services import connect, mutate, require_guest, root

SERVER = "192.0.2.7"
PEER = "192.0.2.8"
PORT = 29864
SSH = 29865
DOCKER = 29866
RANGE = "29867-29869"
MARK = "Arivo Ports QA manual"
UNIT = "arivo-qa-ports.service"


def find_rule(p, port, source):
    rows = [r for r in p.node("ports")["rules"]
            if r["port"] == str(port).replace("-", ":") and r["source"] == source]
    assert len(rows) == 1, (port, source, len(rows))
    return rows[0]


def proposal(port, policy="allow", source=PEER, protocol="tcp", old=None):
    return {"action": "edit" if old else "add", "port": str(port), "source": source,
            "policy": policy, "protocol": protocol, "rule": old["id"] if old else ""}


def stage(p, change):
    plan = mutate(p, "ports-preview", change=change)
    assert plan["key"] and plan["summary"]
    request = {"request_id": str(uuid.uuid4()), "change": change, "key": plan["key"], "acknowledged": True}
    state = p.node("ports-apply", request)
    assert p.node("ports-apply", request) == state
    pending = p.node("ports")["pending"]
    assert pending == state["pending"] and pending["kind"] == "ports"
    return pending


def finish(p, change, confirm=True):
    pending = stage(p, change)
    op = "ports-confirm" if confirm else "ports-cancel"
    assert mutate(p, op, ticket=pending["ticket"])["ok"]
    assert p.node("ports")["pending"] is None
    mutate(p, op, ticket=pending["ticket"], expected=400)


def remove(p, rule):
    finish(p, {"action": "delete", "rule": rule["id"]})


def inspect_fixture(p):
    with socket.socket() as tcp, socket.socket(type=socket.SOCK_DGRAM) as udp:
        tcp.bind(("127.0.0.1", PORT))
        tcp.listen()
        udp.bind(("127.0.0.1", PORT))
        rows = [r for r in p.node("ports")["listeners"] if r["port"] == PORT]
        assert {r["protocol"] for r in rows if r["local"]} == {"tcp", "udp"}
        assert all(r["address"] == "127.0.0.1" and r["process"] for r in rows)
        conflict = mutate(p, "port-status", id="port-qa:prod", port=PORT)
        assert not conflict["available"]
        print("ok  tcp_udp_loopback_and_publication_conflict")
    if Path("/usr/sbin/sshd").exists() and shutil.which("ssh-keygen"):
        with tempfile.TemporaryDirectory() as work:
            key = work + "/temporary-host-key"
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
            server = subprocess.Popen([
                "/usr/sbin/sshd", "-D", "-e", "-f", "/dev/null", "-h", key,
                "-o", "ListenAddress=127.0.0.1:" + str(SSH), "-o", "PidFile=" + work + "/pid",
                "-o", "PasswordAuthentication=no", "-o", "DenyUsers=*",
            ])
            try:
                for _ in range(25):
                    assert server.poll() is None
                    if "SSH" in p.node("ports")["apps"].get(str(SSH), []):
                        break
                    time.sleep(.2)
                else:
                    raise AssertionError("Nonstandard SSH listener not detected")
                if p.node("ports")["active"]:
                    plan = mutate(p, "ports-preview", change=proposal(SSH, "deny"))
                    assert any("SSH" in row for row in plan["affected"])
                print("ok  separate_ssh_on_loopback_detected_without_touching_management")
            finally:
                server.terminate()
                server.wait(timeout=10)
    if Path("/var/run/docker.sock").exists() and root("docker", "images", "-q", "arivo-test:local"):
        container = root("docker", "run", "--rm", "-d", "--read-only", "--cap-drop", "ALL",
                         "--security-opt", "no-new-privileges:true",
                         "-p", f"127.0.0.1:{DOCKER}:8080/tcp", "arivo-test:local",
                         "/bin/busybox", "sleep", "120")
        try:
            rows = p.node("ports")["listeners"]
            assert any(r["container"] and r["port"] == DOCKER and r["target"] == 8080 for r in rows)
            print("ok  docker_publication_separate_from_host")
        finally:
            root("docker", "rm", "-f", container)


def autonomous(p, timeout):
    inspect_fixture(p)
    before = p.node("ports")
    assert not before["pending"]
    change = proposal(RANGE, source="198.51.100.0/24", protocol="udp")
    mutate(p, "ports-apply", expected=400, change=change, acknowledged=False, key="x")
    mutate(p, "ports-preview", expected=400, change={**change, "port": "8080; false"})
    if not before["active"]:
        assert before["reason"]
        mutate(p, "ports-preview", expected=400, change=change)
        assert p.node("ports")["rules"] == before["rules"]
        print("ok  inactive_or_missing_ufw_remains_read_only")
        return
    assert not before["reason"], before["reason"]
    assert not any(r["port"] == RANGE.replace("-", ":") for r in before["rules"])
    plan = mutate(p, "ports-preview", change=change)
    assert p.node("ports")["rules"] == before["rules"]
    mutate(p, "ports-apply", expected=400, change=change, acknowledged=True, key="stale")
    mutate(p, "ports-apply", expected=400, change={**change, "policy": "deny"},
           acknowledged=True, key=plan["key"])
    print("ok  preview_only_stale_signature_and_explicit_consent")
    finish(p, change, confirm=False)
    assert p.node("ports")["rules"] == before["rules"]
    print("ok  explicit_rollback_restored_all_prior_rules")
    if timeout:
        pending = stage(p, change)
        # Discard the response, as if the browser stopped receiving packets.
        time.sleep(max(0, pending["deadline"] - time.time() + 2))
        for _ in range(30):
            state = p.node("ports")
            if not state["pending"]:
                break
            time.sleep(1)
        assert not state["pending"] and state["rules"] == before["rules"]
        assert state["outcome"]["confirmed"] is False
        print("ok  unanswered_change_automatically_reverted")
    finish(p, change)
    row = find_rule(p, RANGE, change["source"])
    try:
        assert row["editable"] and row["policy"] == "allow"
        mutate(p, "ports-preview", expected=400, change=change)
        assert p.node("ports", {"check": {"source": "198.51.100.10", "port": 29868,
                                            "protocol": "udp"}})["rule"] == row["id"]
        new_network = "203.0.113.0/24"
        finish(p, {**change, "source": new_network, "action": "edit", "rule": row["id"]})
        row = find_rule(p, RANGE, new_network)
        assert row["source"] == new_network
    finally:
        remove(p, row)
    after = p.node("ports")
    assert before["rules"] == after["rules"] and before["default"] == after["default"]
    assert any("29867" in e["message"] for e in p.node("events", {"kind": "network"}))
    print("ok  udp_range_cidr_edit_replay_delete_and_audit")


def stop_fixture():
    if subprocess.run(["sudo", "-n", "systemctl", "is-active", "--quiet", UNIT], check=False).returncode == 0:
        assert root("systemctl", "show", UNIT, "--property=Description", "--value") == MARK
        root("systemctl", "stop", UNIT)


def after_uninstall():
    assert not Path("/usr/local/bin/arivo").exists()
    before = root("ufw", "status", "verbose").splitlines()
    entries = [line for line in before if line.endswith("# " + MARK)]
    assert len(entries) == 1, "The owner's edited rule did not survive panel removal"
    fields = entries[0].partition("#")[0].split()
    assert fields in [[f"{PORT}/tcp", action, "IN", PEER] for action in ("ALLOW", "DENY")]
    stop_fixture()
    root("ufw", "delete", fields[1].lower(), "in", "proto", "tcp", "from", PEER,
         "to", "any", "port", str(PORT), "comment", MARK)
    assert MARK not in root("ufw", "status", "verbose")
    print("ok  owner_rule_survived_uninstall_and_only_qa_rule_was_removed")


def peer(p, phase):
    state = p.node("ports")
    assert state["active"] and not state["reason"] and not state["pending"]
    if phase == "allow":
        assert not any(r["port"] == str(PORT) for r in state["rules"])
        assert not any(s["port"] == PORT for s in state["listeners"])
        # A fixed one-line reply only, bound to the isolated lab interface.
        server = """import socket
with socket.socket() as sock:
    sock.bind(("192.0.2.7", 29864))
    sock.listen()
    while True:
        conn, _ = sock.accept()
        with conn:
            conn.sendall(b'arivo-ports-qa\\n')
"""
        root("systemd-run", "--quiet", "--collect", "--unit=" + UNIT, "--description=" + MARK,
             "--property=RuntimeMaxSec=900", "--property=DynamicUser=yes",
             "--property=NoNewPrivileges=yes", "/usr/bin/python3", "-c", server)
        root("ufw", "deny", "in", "proto", "tcp", "from", PEER, "to", "any",
             "port", str(PORT), "comment", MARK)
    if phase == "cleanup":
        for row in state["rules"]:
            if row["comment"] == MARK and row["source"] == PEER and row["port"] == str(PORT):
                remove(p, row)
        stop_fixture()
        print("ok  pair_fixture_cleaned")
        return
    row = find_rule(p, PORT, PEER)
    assert row["comment"] == MARK and row["editable"]
    finish(p, proposal(PORT, phase, old=row))
    row = find_rule(p, PORT, PEER)
    assert row["policy"] == phase and row["comment"] == MARK
    assert any(l["port"] == PORT and l["address"] == SERVER for l in p.node("ports")["listeners"])
    assert p.node("ports", {"check": {"source": PEER, "port": PORT, "protocol": "tcp"}})["decision"] == phase
    print("ok  manual_rule_" + phase + "_preserving_comment")


def probe(phase):
    assert phase in ("allow", "deny")
    try:
        conn = socket.create_connection((SERVER, PORT), timeout=4, source_address=(PEER, 0))
    except TimeoutError:
        assert phase == "deny", "Expected connection from second guest"
    else:
        with conn:
            assert phase == "allow" and conn.recv(100) == b"arivo-ports-qa\n"
    print("ok  second_vm_observed_" + phase)


if __name__ == "__main__":
    require_guest()
    mode = sys.argv[1] if len(sys.argv) > 1 else "local"
    if mode in ("local", "timeout"):
        autonomous(connect(), mode == "timeout")
    elif not socket.gethostname().startswith("arivo-lab-"):
        raise SystemExit("Peer scenarios require two dedicated arivo-lab-* guests")
    elif mode == "probe" and len(sys.argv) == 4 and sys.argv[2] == SERVER:
        probe(sys.argv[3])
    elif mode == "after-uninstall":
        after_uninstall()
    elif mode in ("allow", "deny", "cleanup"):
        peer(connect(), mode)
    else:
        raise SystemExit("Expected local, timeout, allow, deny, cleanup, after-uninstall, or probe 192.0.2.7 allow|deny")
