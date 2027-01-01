"""Port changes only on a fresh arivo-lab serial-console guest with no NIC."""

import json
import os
import subprocess
import time
from pathlib import Path

from lab_services import mutate, root
from lab_ssh_config import MAIN, STATE, confirm, fingerprint, login, wait_status, wait_timer
from lab_ssh_https import https_panel


def check_port_change(work, key_file, original_port, sessions):
    from lab_ssh_config import guest_only

    guest_only()
    assert os.environ["ARIVO_LAB_SSH_ROOT_ONLY"] == "1"
    assert all(
        line.split(":")[0].strip() == "lo"
        for line in Path("/proc/net/dev").read_text().splitlines()[2:]
    )
    case = os.environ["ARIVO_LAB_SSH_PORT_CASE"]
    assert case in {"main", "include", "main-timer", "include-timer"}
    include = case.startswith("include")
    active = (
        subprocess.run(["systemctl", "is-active", "--quiet", "ssh.socket"], check=False).returncode
        == 0
    )
    old, new = 2205, 2267
    assert original_port == 22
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
        root("/usr/sbin/sshd", "-t")
        assert "port " + str(old) in root("/usr/sbin/sshd", "-T").splitlines()
        if active:
            root("systemctl", "daemon-reload")
            root("systemctl", "restart", "ssh.socket", "ssh.service")
        else:
            root("systemctl", "reload", "ssh.service")
        key = root("cat", "/etc/ssh/ssh_host_ed25519_key.pub")
        (work / "known").write_text("".join(f"[127.0.0.1]:{port} {key}\n" for port in (old, new)))
        previous = login(sessions, work, "root", old)
        main = fingerprint(MAIN)
        stat = root("stat", "-c", "%u:%g:%a", source)
        with https_panel() as panel:
            view = wait_status(panel, lambda v: v.get("editable"))
            assert view["port_editable"] and view["settings"]["port"] == old, view["port_reason"]
            assert view["port_source"] == source and view["socket"] == active
            print("ok  SSH control confirmed", case, old, "socket", active, flush=True)
            data = {"verify_user": "root", "changes": {"port": new}}
            plan = panel.node("ssh-config-plan", data)
            assert plan["port_change"] == {
                "source": source,
                "socket": active,
                "port": new,
                "manual_firewall": True,
            }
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
            assert "port " + str(new) in root("/usr/sbin/sshd", "-T").splitlines()
            print("ok  one numeric argument changed, first session remains open", flush=True)
            if case.endswith("-timer"):
                root("systemctl", "stop", panel.test_unit, "arivo.service")
                wait_timer()
                assert time.monotonic() - started >= 179
                assert fingerprint(source) == unchanged and fingerprint(MAIN) == main
                assert "port " + str(old) in root("/usr/sbin/sshd", "-T").splitlines()
                outcome = json.loads(root("cat", "/var/lib/arivo-executor/ssh-config-outcome.json"))
                assert outcome["state"] == "expired"
                login(sessions, work, "root", old)
                print(
                    "ok  independent SSH timer restored the old port and a fresh root login",
                    flush=True,
                )
            else:
                login(sessions, work, "root", new)
                finished = confirm(panel, trial["ticket"])
                assert finished["settings"]["port"] == new and fingerprint(source) == proposed
                print("ok  fresh root connection confirmed new port", flush=True)
            assert previous.poll() is None and fingerprint(str(key_file)) == control_key
    finally:
        if subprocess.run(["sudo", "-n", "test", "-e", STATE], check=False).returncode == 0:
            root("arivo", "ssh-config-recover", "--boot")
        assert fingerprint(source) in (unchanged, proposed)
        if include:
            root("unlink", source)
        root("cp", "-p", "--", str(work / Path(MAIN).name), MAIN)
        root("/usr/sbin/sshd", "-t")
        if active:
            root("systemctl", "daemon-reload")
            root("systemctl", "restart", "ssh.socket", "ssh.service")
        else:
            root("systemctl", "reload", "ssh.service")
        assert "port " + str(original_port) in root("/usr/sbin/sshd", "-T").splitlines()
