"""Port changes only on a fresh arivo-lab serial-console guest with no NIC.

Set ARIVO_LAB_VM=yes ARIVO_LAB_SSH_ROOT_ONLY=1 and ARIVO_LAB_SSH_PORT_CASE
to main, include or socket, optionally suffixed with -timer. Run as the lab
user via python3 -B tests/lab_ssh_config.py. The socket case needs enabled,
active ssh.socket, sshd-socket-generator and IPv6 loopback on Ubuntu 24.04.
ARIVO_LAB_SSH_SYNC=1 also exercises a running, clean stock Fail2ban sshd jail.
"""

import json
import os
import re
import subprocess
import time
from pathlib import Path

from lab_services import mutate, root
from lab_ssh_config import MAIN, STATE, confirm, fingerprint, login, ssh_options, wait_status, wait_timer
from lab_ssh_https import https_panel

SOCKET_DIR = "/etc/systemd/system/ssh.socket.d"
SOCKET_FILE = SOCKET_DIR + "/zz-lab-dual-stack.conf"
JAIL_FILE = "/etc/fail2ban/jail.d/zz-arivo-sshd.local"


def dual_stack(port):
    return (
        "[Socket]\nListenStream=\nBindIPv6Only=ipv6-only\n"
        f"ListenStream=0.0.0.0:{port}\nListenStream=[::]:{port}\n"
    )


def check_socket(port, expected):
    assert fingerprint(SOCKET_FILE) == expected
    assert root("stat", "-c", "%u:%g:%a", SOCKET_FILE) == "0:0:644"
    assert root("systemctl", "show", "-p", "BindIPv6Only", "--value", "ssh.socket") == "ipv6-only"
    addresses = {
        row.split()[3] for row in root("ss", "-H", "-ltn").splitlines()
        if row.split()[3].endswith(f":{port}")
    }
    assert addresses == {f"0.0.0.0:{port}", f"[::]:{port}"}


def jail_settings():
    action = root("fail2ban-client", "get", "sshd", "actions").splitlines()[-1].strip()
    assert action in {"iptables-multiport", "nftables"}
    get = ["fail2ban-client", "get", "sshd", "action", action]
    return action, root(*get, "port"), root(*get, "actionstart")


def expected_jail(jail, port):
    """Replace only the port argument of each stock actionstart rule."""
    action, old, start = jail
    legacy = action == "iptables-multiport" and start.startswith("<iptables> -N f2b-sshd")
    if action == "nftables":
        rule = "$(echo '{}' | sed s/:/-/g)"
        assert start.count(rule.format(old)) == 1
    else:
        assert action == "iptables-multiport"
        rule = "-m multiport --dports {} -j f2b-sshd"
        commands = ["-I INPUT -p tcp"] if legacy else ["-C INPUT -p $proto", "-I INPUT -p $proto"]
        for command in commands:
            assert start.count(f"<iptables> {command} {rule.format(old)}") == 1
        assert start.count(rule.format(old)) == len(commands)
    revised = start.replace(rule.format(old), rule.format(port))
    assert not re.search(r"\b" + re.escape(old) + r"\b", revised)
    return (action, str(port), revised), legacy


def before_fail2ban():
    before = root("systemctl", "show", "-p", "Before", "--value", "arivo-ssh-config-recover.service")
    return "fail2ban.service" in before.split()


def check_port_change(work, key_file, original_port, sessions):
    from lab_ssh_config import guest_only

    guest_only()
    assert os.environ["ARIVO_LAB_SSH_ROOT_ONLY"] == "1"
    assert all(
        line.split(":")[0].strip() == "lo"
        for line in Path("/proc/net/dev").read_text().splitlines()[2:]
    )
    case = os.environ["ARIVO_LAB_SSH_PORT_CASE"]
    assert case in {"main", "include", "socket", "main-timer", "include-timer", "socket-timer"}
    include = case.startswith("include")
    dual = case.startswith("socket")
    sync = os.environ.get("ARIVO_LAB_SSH_SYNC") == "1"
    active = (
        subprocess.run(["systemctl", "is-active", "--quiet", "ssh.socket"], check=False).returncode
        == 0
    )
    old, new = 2205, 2267
    assert original_port == 22
    created_dir = False
    if dual:
        assert active
        root("test", "!", "-L", SOCKET_DIR)
        root("test", "!", "-L", SOCKET_FILE)
        root("test", "!", "-e", SOCKET_FILE)
        for port in (old, new):
            (work / f"socket-{port}").write_text(dual_stack(port))
        original_socket, next_socket = (fingerprint(str(work / f"socket-{p}")) for p in (old, new))
    if sync:
        root("test", "!", "-L", JAIL_FILE)
        root("test", "!", "-e", JAIL_FILE)
        jail = jail_settings()
        action, raw, _ = jail
        assert raw in {"ssh", "22", str(old)}
        updated, _ = expected_jail(jail, new)
        jail_file = work / "expected-sshd.local"
        jail_file.write_text(f"# Managed by Arivo. SSH protection.\n[sshd]\nport = {new}\n")
        managed = fingerprint(str(jail_file))
    source = "/etc/ssh/sshd_config.d/00-arivo-guest-port.conf" if include else MAIN
    if include:
        root("test", "!", "-e", source)
        root("test", "!", "-L", source)
    current = "" if include else root("cat", MAIN) + "\n"
    configured = f"# Lab port\n  Port  {old}\nAuthenticationMethods publickey\n" + current
    change = work / "port-source"
    change.write_text(configured)
    candidate = work / "expected"
    candidate.write_text(configured.replace(f"Port  {old}", f"Port  {new}"))
    unchanged, proposed = fingerprint(str(change)), fingerprint(str(candidate))
    control_key = fingerprint(str(key_file))
    root("install", "-m", "0600", str(change), source)
    try:
        if dual:
            if not Path(SOCKET_DIR).exists():
                root("mkdir", "-m", "0755", "--", SOCKET_DIR)
                created_dir = True
            assert root("stat", "-c", "%u:%g:%a", SOCKET_DIR) == "0:0:755"
            root("install", "-m", "0644", str(work / f"socket-{old}"), SOCKET_FILE)
        root("/usr/sbin/sshd", "-t")
        assert "port " + str(old) in ssh_options()
        if active:
            root("systemctl", "daemon-reload")
            root("systemctl", "restart", "ssh.socket", "ssh.service")
        else:
            root("systemctl", "reload", "ssh.service")
        key = root("cat", "/etc/ssh/ssh_host_ed25519_key.pub")
        addresses = ["127.0.0.1", "::1"] if dual else ["127.0.0.1"]
        (work / "known").write_text(
            "".join(f"[{addr}]:{port} {key}\n" for addr in addresses for port in (old, new))
        )
        previous = login(sessions, work, "root", old)
        if dual:
            check_socket(old, original_socket)
            login(sessions, work, "root", old, ipv6=True)
        main = fingerprint(MAIN)
        stat = root("stat", "-c", "%u:%g:%a", source)
        with https_panel() as panel:
            view = wait_status(panel, lambda v: v.get("editable"))
            assert view["port_editable"] and view["settings"]["port"] == old, view["port_reason"]
            assert view["port_source"] == source and view["socket"] == active
            print("ok  SSH control confirmed", case, old, "socket", active, flush=True)
            data = {"verify_user": "root", "changes": {"port": new}}
            if sync:
                assert view["port_sync_supported"]
                data["sync_protection"] = True
            plan = panel.node("ssh-config-plan", data)
            expected = {
                "source": source,
                "socket": active,
                "port": new,
                "manual_firewall": True,
            }
            if dual:
                assert view["socket_source"] == SOCKET_FILE
                expected["socket_source"] = SOCKET_FILE
                check_socket(old, original_socket)
            if sync:
                assert jail_settings() == jail
                root("test", "!", "-e", JAIL_FILE)
                expected["protection"] = {
                    "action": action,
                    "before": 22 if raw == "ssh" else int(raw),
                    "port": new,
                    "source": JAIL_FILE,
                }
            assert plan["port_change"] == expected
            assert plan["before"]["port"] == old and plan["after"]["port"] == new
            assert fingerprint(source) == unchanged and fingerprint(MAIN) == main
            assert len(plan["plan"]) == 64
            print("ok  source and network review, original files intact", flush=True)
            started = time.monotonic()
            result = mutate(
                panel,
                "ssh-config-apply",
                **data,
                plan=plan["plan"],
                confirm=True,
                verified_network=True,
            )
            trial = result["pending"]
            assert trial and not trial["verified"] and 0 < trial["seconds_left"] <= 180
            assert result["settings"]["port"] == new
            assert previous.poll() is None
            assert (
                fingerprint(source) == proposed and root("stat", "-c", "%u:%g:%a", source) == stat
            )
            assert not include or fingerprint(MAIN) == main
            assert "port " + str(new) in ssh_options()
            if dual:
                check_socket(new, next_socket)
            if sync:
                assert trial["protection"] == expected["protection"]
                assert jail_settings() == updated
                assert fingerprint(JAIL_FILE) == managed
                assert before_fail2ban()
                print("ok  Fail2ban port and actionstart follow SSH", action, flush=True)
            print("ok  only port numbers changed, first session remains open", flush=True)
            if case.endswith("-timer"):
                root("systemctl", "stop", panel.test_unit, "arivo.service")
                wait_timer()
                assert time.monotonic() - started >= 179
                assert fingerprint(source) == unchanged and fingerprint(MAIN) == main
                assert "port " + str(old) in ssh_options()
                outcome = json.loads(root("cat", "/var/lib/arivo-executor/ssh-config-outcome.json"))
                assert outcome["state"] == "expired"
                if sync:
                    root("test", "!", "-e", JAIL_FILE)
                    assert jail_settings() == jail
                if dual:
                    check_socket(old, original_socket)
                    login(sessions, work, "root", old, ipv6=True)
                login(sessions, work, "root", old)
                print(
                    "ok  independent SSH timer restored the old port and a fresh root login",
                    flush=True,
                )
            else:
                login(sessions, work, "root", new)
                if dual:
                    login(sessions, work, "root", new, ipv6=True)
                finished = confirm(panel, trial["ticket"])
                assert finished["settings"]["port"] == new and fingerprint(source) == proposed
                if dual:
                    check_socket(new, next_socket)
                if sync:
                    assert jail_settings() == updated
                print("ok  fresh root connection confirmed new port", flush=True)
            assert previous.poll() is None and fingerprint(str(key_file)) == control_key
            if sync:
                # The timer retires the journal before housekeeping. Wait
                # for the manager to re-read the legacy-compatible boot unit.
                for _ in range(60):
                    if not before_fail2ban():
                        break
                    time.sleep(0.5)
                assert not before_fail2ban()
    finally:
        if subprocess.run(["sudo", "-n", "test", "-e", STATE], check=False).returncode == 0:
            root("arivo", "ssh-config-recover", "--boot")
        assert fingerprint(source) in (unchanged, proposed)
        if include:
            root("unlink", source)
        if dual:
            if Path(SOCKET_FILE).exists():
                root("test", "!", "-L", SOCKET_FILE)
                assert fingerprint(SOCKET_FILE) in (original_socket, next_socket)
                root("unlink", SOCKET_FILE)
            if created_dir:
                root("rmdir", SOCKET_DIR)
        root("cp", "-p", "--", str(work / Path(MAIN).name), MAIN)
        root("/usr/sbin/sshd", "-t")
        if active:
            root("systemctl", "daemon-reload")
            root("systemctl", "restart", "ssh.socket", "ssh.service")
        else:
            root("systemctl", "reload", "ssh.service")
        assert "port " + str(original_port) in ssh_options()
        if sync:
            root("test", "!", "-L", JAIL_FILE)
            if subprocess.run(["sudo", "-n", "test", "-e", JAIL_FILE], check=False).returncode == 0:
                root("test", "-f", JAIL_FILE)
                assert root("stat", "-c", "%u:%g:%a:%h", JAIL_FILE) == "0:0:600:1"
                assert fingerprint(JAIL_FILE) == managed
                root("unlink", JAIL_FILE)
                root("fail2ban-client", "reload", "sshd")
            assert jail_settings() == jail
