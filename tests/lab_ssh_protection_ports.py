"""Verify standalone Fail2ban repair on a fresh, offline arivo-lab guest.

Run as the VM lab user on the serial console with ARIVO_LAB_VM=yes. Requires
the standard installed executor and a stock sshd jail on Debian or Ubuntu.
The guest must initially use port 22, with no SSH sessions or pending change.
"""

import hashlib
import subprocess
import tempfile
from pathlib import Path

from lab_services import mutate, root
from lab_ssh_config import MAIN, STATE, fingerprint, guest_only, ssh_options
from lab_ssh_https import https_panel
from lab_ssh_ports import JAIL_FILE, expected_jail, jail_settings


SSH = "/etc/ssh/sshd_config.d/00-arivo-lab-jail.conf"
FILTER = "/etc/fail2ban/jail.d/zz-arivo-lab-filter.local"
PORT = 2227


def exists(file):
    return subprocess.run(["sudo", "-n", "test", "-e", file], check=False).returncode == 0


def activate(socket):
    root("/usr/sbin/sshd", "-t")
    if socket:
        root("systemctl", "daemon-reload")
        root("systemctl", "restart", "ssh.socket", "ssh.service")
    else:
        root("systemctl", "reload", "ssh.service")


def filter_digest(live):
    if live:
        value = root("fail2ban-client", "get", "sshd", "failregex")
    else:
        (value,) = [
            line for line in root("fail2ban-client", "-d").splitlines()
            if "'sshd', 'addfailregex'," in line
        ]
    return hashlib.sha256(value.encode()).digest()


def exercise():
    guest_only()
    for path in (SSH, JAIL_FILE, FILTER, STATE):
        root("test", "!", "-L", path)
        root("test", "!", "-e", path)
    assert "port 22" in ssh_options()
    assert not root("fail2ban-client", "get", "sshd", "banip")
    original = jail_settings()
    action, raw, _ = original
    assert raw in ("ssh", "22")
    expected, legacy = expected_jail(original, PORT)
    main = fingerprint(MAIN)
    active = subprocess.run(["systemctl", "is-active", "--quiet", "ssh.socket"]).returncode == 0
    with tempfile.TemporaryDirectory(prefix="arivo-lab-jail-") as directory:
        work = Path(directory)
        ssh = work / "ssh.conf"
        ssh.write_text(f"# Lab listener\nPort {PORT}\n")
        foreign = work / "foreign.local"
        foreign.write_text("# Owned by the lab administrator\n[sshd]\nport = ssh\n")
        pending_filter = work / "pending.local"
        pending_filter.write_text("[sshd]\nmode = aggressive\n")
        pending_hash = fingerprint(str(pending_filter))
        managed = work / "expected.local"
        managed.write_text(f"# Managed by Arivo. SSH protection.\n[sshd]\nport = {PORT}\n")
        ssh_hash, foreign_hash, owned_hash = (fingerprint(str(p)) for p in (ssh, foreign, managed))
        root("install", "-m", "0600", str(ssh), SSH)
        try:
            activate(active)
            assert f"port {PORT}" in ssh_options()
            pid = root("systemctl", "show", "-p", "MainPID", "--value", "fail2ban.service")
            assert int(pid) > 1
            with https_panel() as panel:
                op = "ssh-protection-plan"
                request = {"action": "sync-port"}
                info = panel.node("ssh-protection")
                view = info["port_sync"]
                assert info["port_status"] == "mismatch" and not info["writable"], (
                    info["port_status"], info["ssh_ports"].get("configured"),
                    info["ssh_ports"].get("listening"), info["ssh_ports"].get("issue"),
                    view.get("labels", {}).get("reason", {}).get("key"),
                    [s for s in ssh_options() if s.startswith("listenaddress ")],
                )
                assert view["preliminary"] and view["available"] and view["can_follow"], view.get("reason")
                assert view["action"] == action and view["current"] == 22
                assert view["target"] == PORT and view["source"] == JAIL_FILE
                assert not exists(JAIL_FILE) and not exists(STATE)
                for key in ("port", "caller", "connected", "actionstart"):
                    panel.node(op, dict(request, **{key: 1234}), expected=400)
                plan = panel.node(op, request)
                assert plan["method"] == action and plan["before"] == 22
                assert plan["port"] == PORT and plan["source"] == JAIL_FILE and plan["impact"]
                assert plan["action"] == "sync-port" and len(plan["plan"]) == 64
                assert not exists(JAIL_FILE) and not exists(STATE) and jail_settings() == original
                print("ok  reviewed standalone SSH protection", action, 22, PORT, flush=True)

                def apply(review, code=200, verified=True):
                    return mutate(
                        panel, "ssh-protection-apply", expected=code, **request,
                        plan=review["plan"], prepared=review["prepared"],
                        confirm=True, verified_access=verified,
                    )

                apply(plan, 400, False)
                assert not exists(STATE) and not exists(JAIL_FILE)
                # The inactive edit must neither be approved by a fresh
                # review nor applied through the previously reviewed one.
                old_disk = filter_digest(False)
                old_live = filter_digest(True)
                root("install", "-m", "0600", str(pending_filter), FILTER)
                try:
                    root("fail2ban-client", "-t")
                    assert filter_digest(False) != old_disk
                    for phase, denied in zip(("review", "apply"), [panel.node(op, request, 400), apply(plan, 400)]):
                        key = denied["presentation"]["key"]
                        assert key == "server.ssh_jail.sync_filter", (phase, key)
                        assert "aggressive" not in str(denied)
                    assert filter_digest(True) == old_live
                    assert jail_settings() == original and not exists(STATE) and not exists(JAIL_FILE)
                finally:
                    root("test", "!", "-L", FILTER)
                    assert root("stat", "-c", "%u:%g:%a:%h", FILTER) == "0:0:600:1"
                    assert fingerprint(FILTER) == pending_hash
                    root("unlink", FILTER)
                assert filter_digest(False) == old_disk
                print("ok  pending filter edit denied before review and before reload", flush=True)
                plan = panel.node(op, request)
                root("install", "-m", "0600", str(foreign), JAIL_FILE)
                apply(plan, 400)
                assert fingerprint(JAIL_FILE) == foreign_hash and not exists(STATE)
                assert jail_settings() == original
                root("unlink", JAIL_FILE)
                plan = panel.node(op, request)
                result = apply(plan)
                assert result["applied"] and result["plan"] == plan["plan"]
                assert not exists(STATE) and fingerprint(JAIL_FILE) == owned_hash
                assert root("stat", "-c", "%u:%g:%a:%h", JAIL_FILE) == "0:0:600:1"
                assert jail_settings() == expected
                assert root("systemctl", "show", "-p", "MainPID", "--value", "fail2ban.service") == pid
                assert fingerprint(MAIN) == main and fingerprint(SSH) == ssh_hash
                assert not root("fail2ban-client", "get", "sshd", "banip")
                root("fail2ban-client", "-t")
                apply(plan, 400)
                after = panel.node("ssh-protection")
                assert after["port_status"] == "match" and not after["port_sync"]["available"]
                assert after["writable"] == (not legacy)
                assert after["rules"]["port"] == PORT
                print("ok  effective jail action, preserved daemon and SSH, stale review denied", flush=True)
        finally:
            if exists(STATE):
                root("test", "-f", STATE + "/jail-only")
                root("arivo", "ssh-config-recover", "--boot")
            assert fingerprint(SSH) == ssh_hash
            root("unlink", SSH)
            activate(active)
            assert fingerprint(MAIN) == main and "port 22" in ssh_options()
            root("test", "!", "-L", JAIL_FILE)
            if exists(JAIL_FILE):
                assert root("stat", "-c", "%u:%g:%a:%h", JAIL_FILE) == "0:0:600:1"
                assert fingerprint(JAIL_FILE) in (foreign_hash, owned_hash)
                root("unlink", JAIL_FILE)
                root("fail2ban-client", "reload", "sshd")
            assert jail_settings() == original and not exists(STATE)
            print("ok  restored guest SSH and Fail2ban settings", flush=True)


if __name__ == "__main__":
    exercise()
