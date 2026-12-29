"""Verify the integrated SSH client against the disposable VM's own sshd.

The lab uses only a temporary unprivileged user, loopback and an sshd bound
to its own port in a private mount namespace. Never run on a live server.
"""
import base64
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import tempfile
import time
import uuid

from ci_timing import measure
from lab_domains import free_port
from lab_os_access import ssh_public
from lab_services import require_guest, root, mutate
from lab_ssh_https import https_panel


def account(panel, action, name, **kwargs):
    body = dict(action=action, name=name, **kwargs)
    preview = panel.node("linux-account-plan", body)
    body.update(prepared=preview["prepared"], plan=preview["plan"], confirm=True)
    if action.endswith("-delete"):
        body["confirm_name"] = name
    assert mutate(panel, preview["operation"], **body)["applied"]


@contextmanager
def isolated_server(username, work):
    port = free_port()
    name = "arivo-terminal-" + uuid.uuid4().hex[:12]
    service = name + ".service"
    dropin = Path("/run/systemd/system/arivo-broker@.service.d") / (name + ".conf")
    assert not dropin.exists()
    root("install", "-d", "-m", "0755", str(dropin.parent))
    location = Path(root("mktemp", "-d", "/opt/arivo-terminal.XXXXXXXXXX"))
    assert re.fullmatch(r"/opt/arivo-terminal\.[a-zA-Z0-9]{10}", str(location))
    started = False
    try:
        ssh_public(work, "host")
        for suffix, mode in [("", "0600"), (".pub", "0644")]:
            root("install", "-m", mode, str(work / ("host" + suffix)),
                 str(location / ("ssh_host_ed25519_key" + suffix)))
        (work / "config").write_text(f"""Port {port}
ListenAddress 127.0.0.1
HostKey /etc/ssh/ssh_host_ed25519_key
AllowUsers {username}
PidFile /etc/ssh/test.pid
PermitRootLogin no
UsePAM yes
UseDNS no
PasswordAuthentication yes
PermitEmptyPasswords no
PubkeyAuthentication yes
KbdInteractiveAuthentication no
AllowTcpForwarding no
AllowAgentForwarding no
X11Forwarding no
""")
        root("install", "-m", "0600", str(work / "config"), str(location / "sshd_config"))
        bind = f"BindPaths={location}:/etc/ssh"
        (work / "dropin").write_text("[Service]\n" + bind + "\n")
        root("install", "-m", "0644", str(work / "dropin"), str(dropin))
        root("systemctl", "daemon-reload")
        root("systemd-run", "--quiet", "--collect", "--unit=" + service,
             "--property=" + bind, "--property=RuntimeMaxSec=200s", "--", "/usr/sbin/sshd", "-D", "-e")
        started = True
        for _ in range(50):
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=.4):
                    break
            except OSError:
                time.sleep(.25)
        else:
            raise RuntimeError("The SSH test service did not start")
        yield port
    finally:
        if started:
            subprocess.run(["sudo", "-n", "systemctl", "stop", service], capture_output=True)
        if dropin.exists():
            root("unlink", str(dropin))
            root("systemctl", "daemon-reload")
        root("rm", "-rf", "--one-file-system", "--", str(location))


def exercise(panel, user, uid, port):
    panel.node("ssh-password-plan", {"user":"root"}, 400)
    password = ""
    for change in (False, True):
        new = secrets.token_urlsafe(27)
        plan = panel.node("ssh-password-plan", {"user":user})
        assert plan["changing"] == change and plan["uid"] == uid
        request = dict(user=user, confirm_user=user, confirm=True, prepared=plan["prepared"],
                       plan=plan["plan"], password=new)
        mutate(panel, "ssh-password-apply", expected=400, **(request | {"confirm_user":"root"}))
        mutate(panel, "ssh-password-apply", expected=400, **(request | {"password":"short"}))
        result = mutate(panel, "ssh-password-apply", **request)
        assert result["applied"] and new not in json.dumps(result)
        password = new
    assert root("passwd", "-S", user).split()[1] == "P"
    entry = next(v for v in panel.node("linux-accounts")["users"] if v["user"] == user)
    assert entry["writable"] and entry["password_state"] == "P"
    report = panel.node("ssh-diagnose", {"user":user,"address":"127.0.0.1","port":port})
    assert report["password"] and report["port"] == port
    session = str(uuid.uuid4())
    start = dict(session=session, user=user, uid=uid, cols=80, rows=24, confirm=True)
    for bad in [{"confirm":False}, {"uid":0,"user":"root"}, {"address":"example.invalid"}, {"uid":uid+1}]:
        panel.node("ssh-terminal-open", start | bad, 400)
    assert panel.node("ssh-terminal-open", start)["opened"]
    seq = 0

    def exchange(data="", columns=80, rows=24):
        nonlocal seq
        reply = client.node("ssh-terminal-io", dict(session=session, seq=seq, cols=columns, rows=rows,
                           input=base64.b64encode(data.encode()).decode()))
        seq += 1
        if reply.get("closed"):
            raise AssertionError("SSH connection closed before verification")
        return base64.b64decode(reply["output"])

    def until(fragment, data="", columns=80, rows=24):
        deadline = time.monotonic() + 16
        received = exchange(data, columns, rows)
        while fragment not in received and time.monotonic() < deadline:
            received += exchange("", columns, rows)
        assert fragment in received, "expected terminal output did not arrive"
        assert password.encode() not in received

    client = panel
    try:
        until(b"assword:")
        until(b"$ ", password + "\r")
        until(str(uid).encode(), "id -u\r")
        until(b"31 91", "stty size\r", 91, 31)
        panel.node("ssh-terminal-io", {"session":str(uuid.uuid4()), "seq":0,
            "input":"","cols":80,"rows":24}, 400)
    finally:
        panel.node("ssh-terminal-close", {"session":session})
    panel.node("ssh-terminal-io", {"session":session,"seq":seq,"input":"","cols":80,"rows":24},400)

    def shell_running():
        status = subprocess.run(["pgrep", "-x", "-u", str(uid), "bash"], capture_output=True)
        assert status.returncode in (0, 1)
        return status.returncode == 0

    def wait_closed():
        for _ in range(40):
            if not shell_running():
                return
            time.sleep(.25)
        raise AssertionError("SSH shell outlived its owner session")

    wait_closed()
    # No close frame on logout. The hub must end this shell before the
    # transport's longer inactivity timeout, even with no more I/O.
    client = panel.peer
    session = str(uuid.uuid4())
    seq = 0
    assert client.node("ssh-terminal-open", start | {"session":session})["opened"]
    until(b"assword:")
    until(b"$ ", password + "\r")
    until(str(uid).encode(), "id -u\r")
    assert shell_running()
    frame = {"session":session, "seq":seq, "input":"", "cols":80, "rows":24}
    panel.node("ssh-terminal-io", frame, 400)
    assert shell_running()
    client.send("auth/logout")
    client.node("ssh-terminal-io", frame, 401)
    wait_closed()
    print("ok  separate owner sessions are isolated and logout ends the SSH shell")
    public = json.dumps(panel.node("events", {}))
    for value in (password, base64.b64encode((password + "\r").encode()).decode(), "stty size"):
        assert value not in public
    print("ok  SSH terminal runs as the selected ordinary user, pins the host, resizes and closes")


def run():
    require_guest()
    hosted = os.environ.get("GITHUB_ACTIONS")=="true" and os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
    guest = os.environ.get("ARIVO_LAB_VM")=="yes" and socket.gethostname().startswith("arivo-lab-")
    if not (__debug__ and (hosted or guest)):
        raise SystemExit("Use only a disposable VM")
    name = "term" + uuid.uuid4().hex[:8]
    group = name + "group"
    assert not any(line.startswith(name+":") for line in Path("/etc/passwd").read_text().splitlines())
    assert not any(line.startswith(group+":") for line in Path("/etc/group").read_text().splitlines())
    with https_panel(with_peer=True) as panel, tempfile.TemporaryDirectory() as work:
        account(panel, "group-create", group)
        try:
            account(panel, "user-create", name, group=group, label="Terminal", login=True)
            try:
                uid = int(root("id", "-u", name))
                with isolated_server(name, Path(work)) as port:
                    exercise(panel, name, uid, port)
            finally:
                with measure("pam_cleanup"):
                    subprocess.run(["sudo","-n","loginctl","terminate-user",name],capture_output=True,timeout=15)
                    for _ in range(40):
                        if subprocess.run(["pgrep","-u",name],capture_output=True).returncode==1:
                            break
                        time.sleep(.25)
                    account(panel,"user-delete",name)
        finally:
            account(panel,"group-delete",group)


if __name__ == "__main__":
    run()
