"""Temporary account and isolated OpenSSH service on a disposable Actions worker.

The test server listens on loopback. A private mount namespace binds only
the fixture's /etc/ssh into the two test units. No host SSH config or service
is edited or reloaded. Do not execute this script on a user's machine.
"""
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import time
import uuid

from ci_timing import measure
from control_scenarios import machine, policy
from lab_domains import free_port
from lab_services import connect, mutate, root


def ssh_public(work, name):
    key = work / name
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture",
                    "-f", key], capture_output=True, check=True)
    return key.with_suffix(".pub").read_text().strip()


def run():
    assert os.environ.get("GITHUB_ACTIONS") == "true"
    assert os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    panel = connect()
    name = "arvcheck" + uuid.uuid4().hex[:8]
    unit = name + ".service"
    account_home = Path("/home") / name
    assert not account_home.exists()
    assert not any(row.startswith(name + ":") for row in Path("/etc/passwd").read_text().splitlines())
    dropin = Path("/run/systemd/system/arivo-broker@.service.d") / (name + ".conf")
    assert not dropin.exists() and dropin.parent.is_dir()
    if not Path("/usr/sbin/sshd").exists():
        # Require the package only on hosted images without the OpenSSH daemon.
        root("env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y",
             "--no-install-recommends", "openssh-server")
    ssh_run = Path("/run/sshd")
    if not ssh_run.exists():
        root("install", "-d", "-m", "0755", str(ssh_run))
    location = Path(root("mktemp", "-d", "/opt/arivo-ssh.XXXXXXXXXX"))
    assert re.fullmatch(r"/opt/arivo-ssh\.[A-Za-z0-9]{10}", str(location))
    port = free_port()
    created = active = False
    with tempfile.TemporaryDirectory(prefix="arivo-ssh-local-") as directory:
        work = Path(directory)
        try:
            root("useradd", "--create-home", "--shell", "/bin/sh", "--password", "*", name)
            created = True
            main = ssh_public(work, "baseline")
            temporary = ssh_public(work, "temporary")
            host = ssh_public(work, "host")
            (work / "known").write_text(f"[127.0.0.1]:{port} {host}\n")
            root("install", "-o", name, "-g", name, "-d", "-m", "0700", str(account_home / ".ssh"))
            normal = str(account_home / ".ssh" / "authorized_keys")
            root("install", "-o", name, "-g", name, "-m", "0600", str(work / "baseline.pub"), normal)
            root("chmod", "0755", str(location))
            root("install", "-m", "0600", str(work / "host"), str(location / "ssh_host_ed25519_key"))
            config = f"""Port {port}
ListenAddress 127.0.0.1
HostKey /etc/ssh/ssh_host_ed25519_key
AllowUsers {name}
PidFile /etc/ssh/test.pid
UsePAM no
PubkeyAuthentication yes
PermitRootLogin no
AuthorizedKeysFile .ssh/authorized_keys /etc/ssh/arivo-keys/%u-%U
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowTcpForwarding no
"""
            (work / "config").write_text(config)
            root("install", "-m", "0600", str(work / "config"), str(location / "sshd_config"))
            mount = f"BindPaths={location}:/etc/ssh"
            (work / "dropin").write_text("[Service]\n" + mount + "\n")
            root("install", "-m", "0644", str(work / "dropin"), str(dropin))
            root("systemctl", "daemon-reload")
            root("systemd-run", "--quiet", "--collect", "--unit=" + unit,
                 "--property=" + mount, "--property=RuntimeMaxSec=200s",
                 "--", "/usr/sbin/sshd", "-D", "-e")
            active = True
            for _ in range(60):
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.4):
                        break
                except OSError:
                    time.sleep(.2)

            def login(key):
                return subprocess.run(
                    ["ssh", "-F", "/dev/null", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                     "-o", "IdentityAgent=none", "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=3",
                     "-o", "UserKnownHostsFile=" + str(work / "known"), "-i", work / key,
                     "-p", str(port), name + "@127.0.0.1", "true"],
                    capture_output=True, timeout=8).returncode == 0

            def inspect():
                return panel.node("ssh-access", {"user": name})

            assert login("baseline") and not login("temporary")
            users = panel.node("ssh-users")
            assert any(row["user"] == name for row in users["users"])
            details = inspect()
            assert details["managed"], details["reason"]
            assert len(details["original"]) == 1 and not details["grants"]
            request = dict(user=name, recovery=name, action="grant", minutes=120, key=temporary)
            panel.node("ssh-plan", request | {"key": main}, 400)
            panel.node("ssh-plan", request | {"key": "command=no " + temporary}, 400)
            plan = panel.node("ssh-plan", request)
            assert plan["expires"] - plan["prepared"] == 7200
            assert not login("temporary")
            change = request | dict(prepared=plan["prepared"], plan=plan["plan"], verified_access=True, confirm=True)
            mutate(panel, "ssh-apply", expected=400, **(change | {"plan": "stale"}))
            agent = panel.send("panel/api-keys", dict(action="create", name="sshreview",
                policy=policy(zones=["ssh"], rights=["read", "change"], mode="allow")))
            try:
                payload = change | dict(request_id=str(uuid.uuid4()))
                pending = machine(panel, agent["token"], "control/nodes/local/ssh-apply", payload, 202)
                assert pending["state"] == "pending" and not login("temporary")
                assert temporary.split()[1] not in json.dumps(pending)
                panel.send("panel/decision", dict(id=pending["operation_id"], approve=True))
            finally:
                panel.send("panel/api-keys", dict(action="revoke", id=agent["key"]["id"]))
            assert login("temporary") and login("baseline")
            data = inspect()
            assert len(data["grants"]) == 1 and data["grants"][0]["fingerprint"] == plan["fingerprint"]
            assert data["audit"][0]["login"] == "sshreview" and "UTC" in data["audit"][0]["message"]
            assert temporary.split()[1] not in json.dumps(data)
            revoke = dict(user=name, recovery=name, action="revoke", id=data["grants"][0]["id"])
            plan = panel.node("ssh-plan", revoke)
            mutate(panel, "ssh-apply", **revoke, plan=plan["plan"], prepared=plan["prepared"],
                   verified_access=True, confirm=True)
            assert not login("temporary") and login("baseline")
            assert root("cat", normal) == main
            # Reproduce an almost expired review without speeding up SSH's own
            # clock. No Arivo endpoint runs between the two login attempts.
            request.update(minutes=15, prepared=int(time.time()) - 814)
            plan = panel.node("ssh-plan", request)
            mutate(panel, "ssh-apply", **request, plan=plan["plan"], verified_access=True, confirm=True)
            assert login("temporary")
            remaining = plan["expires"] - time.time()
            assert 0 < remaining <= 88
            with measure("ssh_expiry"):
                time.sleep(remaining + 1)
            assert not login("temporary") and login("baseline")
            assert inspect()["grants"][0]["expired"]
            assert root("cat", normal) == main
            print("ok  live OpenSSH issue, human approval, revocation, native offline expiry and unchanged permanent key")
        finally:
            if active:
                subprocess.run(["sudo", "-n", "systemctl", "stop", unit], capture_output=True)
            if dropin.exists():
                root("unlink", str(dropin))
                root("systemctl", "daemon-reload")
            if created:
                root("userdel", "--remove", name)
            root("rm", "-rf", "--", str(location))


if __name__ == "__main__":
    run()
