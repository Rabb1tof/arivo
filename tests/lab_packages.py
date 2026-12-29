"""Offline Ubuntu VM only. Exercise the installed broker, real APT and dpkg.

The guest is disposable. It must have no network device except loopback.
Only generated packages are installed. The SUID file contains no program.
"""
import contextlib
from email.utils import formatdate
import hashlib
import http.server
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
import uuid

from lab_migration import peer
from lab_services import connect, root


def guest():
    if not (os.getuid() and os.environ.get("ARIVO_LAB_VM") == "yes"
            and socket.gethostname().startswith("arivo-lab-")
            and os.listdir("/sys/class/net") == ["lo"]
            and Path("/run/systemd/system").is_dir()):
        raise SystemExit("Use an offline disposable arivo-lab-* VM, not the host")
    assert root("dpkg", "--audit") == ""
    assert "packages" in json.loads(root("cat", "/etc/arivo/permissions.json"))["enabled"]
    assert "RestrictSUIDSGID=true" in root("systemctl", "cat", "arivo-broker@.service")


@contextlib.contextmanager
def locked():
    script = """import fcntl, sys
with open('/var/lib/dpkg/lock-frontend', 'r+b') as handle:
    fcntl.lockf(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    print('held', flush=True)
    sys.stdin.readline()
"""
    with subprocess.Popen(["sudo", "-n", "/usr/bin/python3", "-I", "-B", "-c", script],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            assert proc.stdout.readline() == b"held\n"
            yield
        finally:
            proc.stdin.close()
            proc.wait(timeout=5)


def build(base, package, version, arch, role, marker):
    source = base / (package + "-" + version)
    control = source / "DEBIAN"
    control.mkdir(parents=True)
    control.chmod(0o755)
    fields = (f"Package: {package}\nArchitecture: {arch}\nVersion: {version}\n"
              "Maintainer: Arivo <qa@example.invalid>\nDescription: Disposable Arivo package\n")
    (control / "control").write_text(fields)
    path = source / "usr/share" / package
    path.mkdir(parents=True)
    if role in ("suid", "mixed", "remote"):
        # A zero-byte fixture, never a shell or executable payload.
        data = path / "empty"
        data.touch()
        data.chmod(0o4755 if version == "2" else 0o644)
    if role == "failure":
        service = source / "usr/lib/systemd/system" / (package + ".service")
        service.parent.mkdir(parents=True)
        service.write_text("[Unit]\nDescription=Test only\n[Service]\nType=oneshot\nExecStart=/bin/true\n")
        script = control / "postinst"
        script.write_text("#!/bin/sh\nif [ -e " + marker + " ]; then echo fixture-private >&2; exit 1; fi\nexit 0\n")
        script.chmod(0o755)
    if role == "handler":
        (control / "triggers").write_text("interest-noawait " + package + "-trigger\n")
        script = control / "postinst"
        script.write_text("#!/bin/sh\nexit 0\n")
        script.chmod(0o755)
    if role == "pending" and version == "2":
        handler = package.removesuffix("pending") + "handler"
        (control / "triggers").write_text("activate-noawait " + handler + "-trigger\n")
    deb = base / (source.name + ".deb")
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", source, deb],
                   check=True, stdout=subprocess.DEVNULL)
    body = deb.read_bytes()
    return deb, (fields + f"Filename: ./{deb.name}\nSize: {len(body)}\n"
                 f"SHA256: {hashlib.sha256(body).hexdigest()}\n\n")


@contextlib.contextmanager
def repository(base, packages, arch, name):
    keys = base / "keys"
    keys.mkdir(mode=0o700)
    gpg = ["gpg", "--homedir", str(keys), "--batch", "--quiet"]
    subprocess.run(gpg + ["--pinentry-mode", "loopback", "--passphrase", "",
                           "--quick-generate-key", "Arivo fixture <qa@example.invalid>", "ed25519", "sign", "0"],
                   check=True)
    pub = base / "key.gpg"
    pub.write_bytes(subprocess.check_output(gpg + ["--export"]))
    index = "".join(entry for _, entry in packages.values()).encode()
    release = (f"Origin: Arivo\nLabel: Arivo\nDate: {formatdate(usegmt=True)}\nArchitectures: {arch}\n"
               f"SHA256:\n {hashlib.sha256(index).hexdigest()} {len(index)} Packages\n")
    signed = subprocess.check_output(gpg + ["--clearsign", "--output", "-"], input=release.encode())
    subprocess.run(["gpgconf", "--homedir", str(keys), "--kill", "gpg-agent"], check=True)
    files = {"InRelease": signed, "Packages": index}
    files.update({deb.name: deb.read_bytes() for deb, _ in packages.values()})

    class Files(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            body = files.get(self.path.removeprefix("/").removeprefix("./"))
            if body is None:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Files) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        key = "/run/" + name + ".gpg"
        source = "/etc/apt/sources.list.d/" + name + ".list"
        line = f"deb [signed-by={key}] http://127.0.0.1:{server.server_port}/ ./\n"
        (base / "source").write_text(line)
        try:
            root("install", "-m", "0644", str(pub), key)
            root("install", "-m", "0644", str(base / "source"), source)
            root("apt-get", "-o", "Dir::Etc::sourcelist=" + source, "-o", "Dir::Etc::sourceparts=-",
                 "-o", "APT::Get::List-Cleanup=false", "-o", "Acquire::Languages=none",
                 "-o", "Acquire::Retries=0", "-o", "APT::Update::Error-Mode=any", "update")
            yield source
        finally:
            server.shutdown()
            thread.join(timeout=5)
            root("rm", "-f", "--", source, key)


def run(panel, base):
    name = "arivo-package-" + uuid.uuid4().hex[:8]
    marker = "/run/" + name + ".fail"
    arch = root("dpkg", "--print-architecture")
    roles = ("suid", "mixed", "client", "failure", "other", "extra", "handler", "pending", "remote")
    names = {role: name + "-" + role for role in roles}
    ids = {role: package + ":" + arch for role, package in names.items()}
    old = [str(build(base, package, "1", arch, role, marker)[0]) for role, package in names.items()]
    new = {role: build(base, package, "2", arch, role, marker) for role, package in names.items()}
    root("dpkg", "--install", *old)

    def status(role):
        return root("dpkg-query", "-W", "-f=$" + "{db:Status-Abbrev} $" + "{Version}", names[role]).split()

    def checked(role):
        assert status(role) == ["ii", "2"]
        path = "/usr/share/" + names[role] + "/empty"
        assert root("stat", "-c", "%u %g %a %s", path) == "0 0 4755 0"

    def review(*selected, node="local", later=False):
        prefix = "nodes/" + node + "/package-"
        action = "upgrade" if selected else "configure"
        payload = {"packages": [ids[k] for k in selected]} if selected else {}
        if later:
            start = int(time.time()) + 3600
            payload.update(start=start, end=start + 1800)
        plan = panel.send(prefix + action + "-plan", payload)
        assert plan["changes"] and not plan["blocked"], plan["blocked"]
        if selected:
            assert sorted(p["id"] for p in plan["changes"]) == sorted(payload["packages"])
        request = payload | {key: plan[key] for key in ("plan", "transaction", "start", "end")}

        def commit(expected=200, **extra):
            query = dict(request, confirm=True, impact=True, request_id=str(uuid.uuid4())) | extra
            return panel.send(prefix + action, query, expected)

        return plan, commit

    with repository(base, new, arch, name) as source:
        _, commit = review("suid")
        _, schedule = review("suid", later=True)
        # Withdraw only the disposable source. Installed v1 is now APT's
        # sole candidate. An empty resolution cannot confirm v2.
        root("mv", "--", source, source + ".disabled")
        try:
            assert ids["suid"] not in [p["id"] for p in panel.node("package-list")["updates"]]
            commit(400)
            schedule(400)
            assert not panel.node("package-list")["pending"]
            assert status("suid") == ["ii", "1"]
        finally:
            root("mv", "--", source + ".disabled", source)
        with locked():
            assert "занят" in commit(400)["error"]
        assert status("suid") == ["ii", "1"]
        root("arivo", "settings", "--disable", "packages")
        try:
            assert "packages" in commit(400)["error"]
        finally:
            root("arivo", "settings", "--enable", "packages")
        assert status("suid") == ["ii", "1"]
        assert commit()["applied"]
        checked("suid")
        repeated = commit()
        assert repeated["unchanged"] and not repeated.get("applied")
        assert "apt_approval" not in repeated["system"]["last"]
        _, commit = review("mixed", "client")
        commit(400, packages=[ids["mixed"]])
        assert status("mixed") == status("client") == ["ii", "1"]
        assert commit()["applied"]
        checked("mixed")
        assert status("client") == ["ii", "2"]
        print("ok  isolated signed APT, local permissions, contention, stale set, SUID and mixed upgrade")

        _, commit = review("failure", "other")
        root("touch", marker)
        try:
            error = commit(400)
            assert "fixture-private" not in json.dumps(error)
            assert names["failure"] in error["error"], error["error"]
        finally:
            root("rm", "-f", "--", marker)
        assert status("failure") == ["iF", "2"]
        current = panel.node("package-list")
        assert current["recovery"]["count"] and current["activity"]["state"] == "failed"
        assert any(p["id"] == ids["failure"] and p["state"] == "configure" for p in current["package_states"])
        assert panel.node("package-upgrade-plan", {"packages": [ids["remote"]]})["blocked"]
        plan, obsolete = review()
        assert names["failure"] + ".service" in plan["services"]
        root("dpkg", "--no-triggers", "--unpack", str(new["extra"][0]), str(new["pending"][0]))
        obsolete(400)
        assert status("failure") == ["iF", "2"] and status("extra") == ["iU", "2"]
        assert status("handler") == ["it", "1"]
        print("ok  partial result, old dpkg changes, pending trigger and changed recovery plan")

        with tempfile.TemporaryDirectory(prefix="arivo-package-peer-") as home:
            with peer(panel, Path(home)) as (node, broker):
                # This agent is on the same VM and manages the same dpkg database.
                broker.directory = "/var/lib/arivo-executor"
                plan, repair = review(node=node)
                assert {ids[k] for k in ("extra", "pending", "failure", "handler")} <= {
                    row["id"] for row in plan["changes"]}
                matches = {row["id"]: row["matches_plan"] for row in plan["changes"]}
                assert matches[ids["failure"]] is True
                assert all(matches[ids[k]] is False for k in ("extra", "pending", "handler"))
                repair(400, confirm=False)
                repair(400, packages=[ids["extra"]])
                with locked():
                    assert "занят" in repair(400)["error"]
                root("arivo", "settings", "--disable", "packages")
                try:
                    assert "packages" in repair(400)["error"]
                finally:
                    root("arivo", "settings", "--enable", "packages")
                root("arivo", "settings", "--disable", "dpkg-recovery")
                try:
                    assert "dpkg-recovery" in repair(400)["error"]
                    assert "dpkg-recovery" in panel.send(
                        "nodes/" + node + "/package-configure-plan", {}, 400)["error"]
                    assert panel.send("nodes/" + node + "/package-list")["recovery"]["count"]
                finally:
                    root("arivo", "settings", "--enable", "dpkg-recovery")
                assert status("failure") == ["iF", "2"]
                assert repair()["applied"]
                assert status("handler") == ["ii", "1"]
                assert all(status(k) == ["ii", "2"] for k in ("extra", "pending", "failure", "other"))
                assert status("remote") == ["ii", "1"]
                assert root("dpkg", "--audit") == ""
                _, apply = review("remote", node=node)
                assert apply()["applied"]
                checked("remote")
                assert not panel.send("nodes/" + node + "/package-list")["recovery"]["count"]
        print("ok  mTLS agent, reviewed dpkg recovery, triggers, final versions, no implicit upgrade")


if __name__ == "__main__":
    guest()
    with tempfile.TemporaryDirectory(prefix="arivo-package-lab-") as tmp:
        os.environ["RUNNER_TEMP"] = tmp
        run(connect(), Path(tmp))
