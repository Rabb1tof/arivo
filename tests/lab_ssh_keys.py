"""Managed SSH keys and exact SSH session termination on a hosted CI VM.

Only a fresh test account and a separate loopback sshd are used. BindPaths
isolates /etc/ssh for the fixture daemon and the privileged test executor.
No host sshd configuration, socket, or unit is replaced.
"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import selectors
import socket
import subprocess
import tempfile
import time
import uuid

from ci_timing import measure
from control_scenarios import machine, policy
from lab_domains import free_port
from lab_os_access import ssh_public
from lab_services import mutate, root
from lab_ssh_https import https_panel


def confirm(plan):
    return dict(prepared=plan["prepared"], plan=plan["plan"], verified_access=True, confirm=True)


def exercise(panel, user, work, port, base, managed):
    keys = {alias: ssh_public(work, alias) for alias in ("limited", "replacement", "short")}
    common = dict(user=user, recovery=user)

    def status():
        return panel.node("ssh-admin-access", {"user": user})

    def candidate():
        return next((v.get("recovery") for v in panel.node("ssh-users")["users"] if v["user"] == user), None)

    @contextmanager
    def denied(rule):
        # The broker reads a private bind mount. Change only that fixture file,
        # as if an admin edited it between plan and apply. No host reload.
        original = work / "config"
        changed = work / "changed"
        changed.write_text(rule + "\n" + original.read_text())
        path = managed.parents[1] / "sshd_config"
        assert re.fullmatch(r"/opt/arivo-keys\.[A-Za-z0-9]{10}/sshd_config", str(path))
        root("install", "-m", "0600", str(changed), str(path))
        try:
            yield
        finally:
            root("install", "-m", "0600", str(original), str(path))

    def command(alias, source="127.0.0.1"):
        return ["ssh", "-F", "/dev/null", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                "-o", "IdentityAgent=none", "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=3",
                "-o", "UserKnownHostsFile=" + str(work / "known"), "-i", work / alias,
                "-b", source, "-p", str(port), "-tt", user + "@127.0.0.1"]

    def login(alias, source="127.0.0.1"):
        result = subprocess.run([*command(alias, source), "true"], capture_output=True,
                                stdin=subprocess.DEVNULL, timeout=10)
        return result.returncode == 0

    initial = status()
    if not initial["key_management"] or initial["keys"] != []:
        print("SSH fixture availability", {k: initial.get(k) for k in (
            "managed", "key_management", "key_revocable", "reason", "key_reason", "login")},
            "baseline read", isinstance(initial.get("original"), list),
            "inventory read", isinstance(initial.get("keys"), list), "candidate", candidate())
        # Compare only the non-secret options of this isolated daemon. Never
        # emit key material, connection profiles, paths or arbitrary stderr.
        context = f"user={user},host=localhost,addr=127.0.0.1,laddr=127.0.0.1,lport={port}"
        for args in [[], ["-C", context]]:
            read = subprocess.run(["sudo", "-n", "systemd-run", "--quiet", "--collect",
                "--wait", "--pipe", "--property=BindReadOnlyPaths=" + str(managed.parents[1]) + ":/etc/ssh",
                "--", "/usr/sbin/sshd", "-T", *args], capture_output=True, text=True, timeout=10)
            print("SSH fixture effective", "account" if args else "global", read.returncode,
                  [line for line in read.stdout.splitlines() if line.lower().startswith((
                    "port ", "listenaddress ", "pubkeyauthentication ", "permitrootlogin ",
                    "authenticationmethods ", "pubkeyauthoptions ", "permittty "))])
    assert initial["key_management"] and initial["keys"] == []
    assert len(initial["original"]) == 1 and login("baseline") and not login("limited")
    assert not panel.node("ssh-admin-access", {"user": "root"})["key_management"]
    grant = common | dict(action="grant", name="Primary workstation", key=keys["limited"],
                          expires=int(time.time()) + 86400 * 45, sources=["127.0.0.1"])
    short = common | dict(action="grant", key=keys["short"], minutes=30)
    assert candidate()
    before = panel.node("ssh-key-plan", grant)
    temp = panel.node("ssh-plan", short)
    for rule in ["DenyUsers " + user, "DenyGroups " + root("id", "-gn", user)]:
        with denied(rule):
            assert not candidate()
            panel.node("ssh-key-plan", grant, 400)
            panel.node("ssh-plan", short, 400)
            mutate(panel, "ssh-key-apply", expected=400, **(grant | confirm(before)))
            mutate(panel, "ssh-apply", expected=400, **(short | confirm(temp)))
            assert not managed.exists()
    assert candidate()
    for wrong in [
        {"key": base}, {"key": "-----BEGIN OPENSSH PRIVATE KEY-----"},
        {"sources": ["127.0.0.1/24"]}, {"sources": ["!127.0.0.1"]}, {"user": "root"},
        {"key": "no-pty " + keys["limited"]}, {"expires": 1}, {"assignment": str(uuid.uuid4())},
    ]:
        panel.node("ssh-key-plan", grant | wrong, 400)
    token = panel.send("panel/api-keys", dict(action="create", name="ssh-short-only",
        policy=policy(zones=["ssh"], rights=["read", "change"], mode="allow")))
    try:
        for action in ["ssh-admin-access", "ssh-key-plan", "ssh-key-apply", "ssh-session-plan", "ssh-session-apply"]:
            machine(panel, token["token"], "control/nodes/local/" + action, grant, 403)
    finally:
        panel.send("panel/api-keys", {"action": "revoke", "id": token["key"]["id"]})
    fp = subprocess.check_output(["ssh-keygen", "-l", "-E", "sha256", "-f", work / "limited.pub"],
                                 text=True).split()[1]
    profile = panel.send("panel/ssh-identities", dict(action="save", name="CI workstation",
                                                      key=keys["limited"], fingerprint=fp))
    assignment = profile["id"]
    grant.pop("key")
    grant.update(identity_id=assignment, identity_fingerprint=fp)
    plan = panel.node("ssh-key-plan", grant)
    assert not managed.exists() and plan["expires"] == grant["expires"]
    assert plan["sources"] == grant["sources"] and not plan["permanent"]
    mutate(panel, "ssh-key-apply", expected=400, **(grant | confirm(plan) | {"sources": []}))
    # A missing receipt never authorizes a second grant. The owner has
    # independently confirmed that this failed preflight left no key.
    pending = panel.send("panel/ssh-identities", {"action": "assignments"})["pending"]
    attempt = next(v for v in pending if v["assignment"] == assignment)
    assert attempt["user"] == user and attempt["node"] == "local" and attempt["fingerprint"] == fp
    assert status()["keys"] == [] and not managed.exists()
    panel.send("panel/ssh-identity-review", dict(action="dismiss", request_id=attempt["request_id"],
                                               confirm=True, fingerprint=fp))
    first = mutate(panel, "ssh-key-apply", **(grant | confirm(plan)))
    assert first["applied"] and first["assignment"] == assignment
    assert login("limited") and not login("limited", "127.0.0.2")
    panel.node("ssh-key-plan", grant, 400)
    old = common | dict(action="revoke", id=first["id"])
    panel.node("ssh-plan", old, 400)
    assert not panel.node("ssh-access", {"user": user}).get("keys")

    approval = panel.node("ssh-plan", short)
    mutate(panel, "ssh-apply", **(short | confirm(approval)))
    assert login("short") and login("limited")
    assert len(status()["grants"]) == 1
    protection = panel.node("ssh-protection")
    assert isinstance(protection["journal"], bool) and isinstance(protection["installed"], bool)
    sample = panel.node("ssh-protection-sample", {"keys": True})
    assert any(row[0] == user and row[2] == approval["expires"] for row in sample["keys"])
    assert keys["short"].split()[1] not in json.dumps(sample)
    prefs = panel.send("panel/ssh-alerts", {"node": "local"})
    assert not prefs["settings"]["enabled"]
    options = dict(node="local", revision=prefs["revision"], confirm=True,
                   settings=prefs["settings"] | {"enabled": True, "external": False})
    active = panel.send("panel/ssh-alerts-save", options)
    assert active["settings"]["enabled"] and active["checked"]
    panel.send("panel/ssh-alerts-save", options, 400)
    panel.send("panel/ssh-alerts-save", options | {"settings": prefs["settings"], "revision": active["revision"]})

    rotate = common | dict(action="rotate", id=first["id"], name="Replacement",
                           key=keys["replacement"], expires=0, sources=["127.0.0.0/30"])
    plan = panel.node("ssh-key-plan", rotate)
    assert plan["previous"]["fingerprint"] == first["fingerprint"] and plan["permanent"]
    mutate(panel, "ssh-key-apply", expected=400, **(rotate | confirm(plan)))
    second = mutate(panel, "ssh-key-apply", **(rotate | confirm(plan)), confirm_permanent=True)
    assert second["assignment"] == assignment and second["replaces"] == first["id"]
    assert login("limited") and login("replacement", "127.0.0.2") and not login("replacement", "127.0.0.4")
    details = status()
    assert len(details["keys"]) == 2 and details["admin_audit"]
    for raw in keys.values():
        assert raw.split()[1] not in json.dumps(details)
    revoke = old | {"assignment": assignment}
    plan = panel.node("ssh-key-plan", revoke)
    mutate(panel, "ssh-key-apply", **(revoke | confirm(plan)))
    assert not login("limited") and login("replacement") and login("short") and login("baseline")
    raw = root("cat", str(managed))
    assert keys["replacement"].split()[1] in raw and keys["limited"].split()[1] not in raw
    assert raw.count("expiry-time=") == 1 and 'from="127.0.0.0/30"' in raw

    # Two real, simultaneous PAM sessions. Never target by user or PID alone.
    clients = []
    try:
        for alias, addr in [("replacement", "127.0.0.1"), ("baseline", "127.0.0.2")]:
            clients.append(subprocess.Popen([*command(alias, addr), "echo arivo-ready; exec /bin/sleep 120"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0))
        # A session can appear in logind during PAM setup, before the final
        # TTY is assigned. Wait until both test commands are actually running.
        with measure("pam_ready"), selectors.DefaultSelector() as selector:
            for proc in clients:
                selector.register(proc.stdout, selectors.EVENT_READ)
            while selector.get_map():
                ready = selector.select(10)
                assert ready, "SSH clients did not both reach the terminal"
                for key, _ in ready:
                    line = key.fileobj.readline()
                    assert line, "SSH client closed before reaching the terminal"
                    if line.strip() == b"arivo-ready":
                        selector.unregister(key.fileobj)
        previous = None
        for _ in range(25):
            rows = status()["ssh_sessions"]
            current = {r["remote"]: r["identity"] for r in (rows or [])}
            if (rows and len(rows) == 2 and all(r["terminable"] for r in rows)
                    and set(current) == {"127.0.0.1", "127.0.0.2"} and current == previous):
                break
            previous = current
            assert all(proc.poll() is None for proc in clients)
            time.sleep(.2)
        else:
            raise AssertionError("Expected two stable, distinct SSH sessions")
        assert rows and len(rows) == 2 and all(r["terminable"] for r in rows), "Expected two verified logind sessions"
        selected = next(row for row in rows if row["remote"] == "127.0.0.1")
        request = common | dict(session=selected["session"], identity=selected["identity"])
        panel.node("ssh-session-plan", request | {"identity": "0"*64}, 400)
        panel.node("ssh-session-plan", request | {"session": "self"}, 400)
        try:
            review = panel.node("ssh-session-plan", request)
        except AssertionError:
            rows = status()["ssh_sessions"] or []
            print("SSH fixture verification", [(r["session"], r["tty"], r["terminable"],
                  r["identity"] == selected["identity"]) for r in rows])
            raise
        assert review["remote"] == selected["remote"]
        with denied("DenyUsers " + user):
            panel.node("ssh-session-plan", request, 400)
            mutate(panel, "ssh-session-apply", expected=400, **(request | confirm(review)))
        mutate(panel, "ssh-session-apply", expected=400, **(request | confirm(review) | {"verified_access": False}))
        assert all(proc.poll() is None for proc in clients)
        result = mutate(panel, "ssh-session-apply", **(request | confirm(review)))
        assert result["applied"] and result["session"] == selected["session"]
        clients[0].wait(timeout=10)
        assert clients[1].poll() is None
        panel.node("ssh-session-plan", request, 400)
        assert len(status()["ssh_sessions"]) == 1
    finally:
        for proc in clients:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=10)
            proc.stdin.close()
            proc.stdout.close()
    revoke = common | dict(action="revoke", id=second["id"], assignment=assignment)
    plan = panel.node("ssh-key-plan", revoke)
    with denied("DenyUsers " + user):
        panel.node("ssh-key-plan", revoke, 400)
        mutate(panel, "ssh-key-apply", expected=400, **(revoke | confirm(plan)))
        assert status()["keys"][0]["id"] == second["id"]
    unresolved = panel.send("panel/ssh-identities", {"action": "assignments"})["pending"]
    attempt = next(v for v in unresolved if v["action"] == "revoke" and v["assignment"] == assignment)
    assert attempt["fingerprint"] == second["fingerprint"]
    panel.send("panel/ssh-identity-review", dict(action="dismiss", request_id=attempt["request_id"],
                                               confirm=True, fingerprint=attempt["fingerprint"]))
    mutate(panel, "ssh-key-apply", **(revoke | confirm(plan)))
    assert not login("replacement") and login("baseline") and login("short")
    assert not status()["keys"]
    print("ok  SSH owner scope, expiry, CIDR, independent rotation, scoped revoke and one exact PAM session")


def main():
    hosted = os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    guest = os.environ.get("ARIVO_LAB_VM") == "yes" and socket.gethostname().startswith("arivo-lab-")
    if not (__debug__ and (hosted or guest) and os.getuid() != 0):
        raise SystemExit("Use a fresh GitHub-hosted CI runner or an isolated Arivo guest VM")
    with https_panel() as panel:
        run(panel)


def run(panel):
    name = "arvkey" + uuid.uuid4().hex[:8]
    home = Path("/home") / name
    unit = name + ".service"
    dropin = Path("/run/systemd/system/arivo-broker@.service.d") / (name + ".conf")
    assert not home.exists() and not dropin.exists()
    if not dropin.parent.is_dir():
        root("install", "-d", "-m", "0755", str(dropin.parent))
    assert not any(row.startswith(name + ":") for row in Path("/etc/passwd").read_text().splitlines())
    assert Path("/usr/sbin/sshd").is_file()
    if not Path("/run/sshd").is_dir():
        root("install", "-d", "-m", "0755", "/run/sshd")
    location = Path(root("mktemp", "-d", "/opt/arivo-keys.XXXXXXXXXX"))
    assert re.fullmatch(r"/opt/arivo-keys\.[A-Za-z0-9]{10}", str(location))
    port = free_port()
    created = active = False
    with tempfile.TemporaryDirectory(prefix="arivo-keys-local-") as directory:
        work = Path(directory)
        try:
            root("useradd", "--create-home", "--shell", "/bin/sh", "--password", "*", name)
            created = True
            uid = root("id", "-u", name)
            baseline = ssh_public(work, "baseline")
            host = ssh_public(work, "host")
            (work / "known").write_text(f"[127.0.0.1]:{port} {host}\n")
            root("install", "-o", name, "-g", name, "-d", "-m", "0700", str(home/".ssh"))
            normal = str(home / ".ssh/authorized_keys")
            root("install", "-o", name, "-g", name, "-m", "0600", str(work/"baseline.pub"), normal)
            root("chmod", "0755", str(location))
            root("install", "-m", "0600", str(work/"host"), str(location/"ssh_host_ed25519_key"))
            config = f"""Port {port}
ListenAddress 127.0.0.1
HostKey /etc/ssh/ssh_host_ed25519_key
AllowUsers {name}
AllowGroups {root("id", "-gn", name)}
PidFile /etc/ssh/test.pid
UsePAM yes
UseDNS no
PubkeyAuthentication yes
AuthenticationMethods publickey
PermitRootLogin no
AuthorizedKeysFile .ssh/authorized_keys /etc/ssh/arivo-keys/%u-%U
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowTcpForwarding no
AllowAgentForwarding no
X11Forwarding no
Match LocalPort 22
    PubkeyAuthentication no
"""
            (work/"config").write_text(config)
            root("install", "-m", "0600", str(work/"config"), str(location/"sshd_config"))
            bind = f"BindPaths={location}:/etc/ssh"
            (work/"dropin").write_text("[Service]\n"+bind+"\n")
            root("install", "-m", "0644", str(work/"dropin"), str(dropin))
            root("systemctl", "daemon-reload")
            root("systemd-run", "--quiet", "--collect", "--unit=" + unit,
                 "--property=" + bind, "--property=RuntimeMaxSec=300s", "--", "/usr/sbin/sshd", "-D", "-e")
            active = True
            for _ in range(60):
                try:
                    with socket.create_connection(("127.0.0.1",port),timeout=.5):
                        break
                except OSError:
                    time.sleep(.2)
            else:
                raise RuntimeError("The isolated SSH fixture did not start")
            exercise(panel, name, work, port, baseline, location / "arivo-keys" / f"{name}-{uid}")
            assert root("cat", normal) == baseline
        finally:
            if active:
                subprocess.run(["sudo", "-n", "systemctl", "stop", unit], capture_output=True)
            if dropin.exists():
                root("unlink", str(dropin))
                root("systemctl", "daemon-reload")
            if created:
                with measure("pam_cleanup"):
                    for _ in range(25):
                        if subprocess.run(["pgrep", "-u", name], capture_output=True).returncode == 1:
                            break
                        time.sleep(1)
                    root("userdel", "--remove", name)
            root("rm", "-rf", "--one-file-system", "--", str(location))


if __name__ == "__main__":
    main()
