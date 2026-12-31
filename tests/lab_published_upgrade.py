"""Upgrade one signature-verified public release on a fresh hosted CI VM.

Only a verified binary is used from the release. Both versions are delivered
through the VM's own signed file mirror, so no release signing key is needed.
"""
import filecmp
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import secrets
import subprocess
import sys
import tempfile

from control_scenarios import machine, policy
from http_smoke import Panel
from lab_deploy import place
from lab_services import owner_code, mutate, require_guest, root
from lab_upgrade import INSTALLED, login_owner, publish_fixture, publish_preview, version, wait_until

SCHEMAS = {"v0.3.3": 4, "v0.14.0-rc.1": 6}
MAX_BYTES = 64 * 1024 * 1024
PUBLIC_KEY = Path(__file__).resolve().parents[1] / "packaging/release.pub"


def fetch_prior(work, tag, arch):
    """Fail closed on a missing asset, wrong tag/architecture or bad signature."""
    if tag not in SCHEMAS or arch not in {"x86_64", "aarch64"}:
        raise ValueError("Unknown upgrade baseline")
    stem = f"arivo-linux-{arch}"
    url = f"https://github.com/Rabb1tof/arivo/releases/download/{tag}/{stem}"

    def asset(ext, limit):
        dest = work / f"{stem}.{ext}"
        subprocess.run(["curl", "-qfsSL", "--proto", "=https", "--proto-redir", "=https",
                        "--connect-timeout", "10", "--max-time", "180", "--max-redirs", "5",
                        "--retry", "3", "--max-filesize", str(limit),
                        "--output", dest, f"{url}.{ext}"], check=True, timeout=800)
        if not 0 < dest.stat().st_size <= limit:
            raise ValueError("Unexpected release asset size")
        return dest

    manifest = asset("json", 8192)
    signature = asset("sig", 64)
    subprocess.run(["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", PUBLIC_KEY,
                    "-rawin", "-in", manifest, "-sigfile", signature],
                   check=True, stdout=subprocess.DEVNULL)
    metadata = json.loads(manifest.read_bytes())
    size = metadata["bytes"]
    if (metadata["version"] != tag[1:] or metadata["arch"] != arch
            or type(size) is not int or not 0 < size <= MAX_BYTES):
        raise ValueError("Wrong published version, architecture or size")
    archive = asset("gz", MAX_BYTES)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != metadata["archive_sha256"]:
        raise ValueError("Release archive checksum mismatch")
    with gzip.open(archive, "rb") as stream:
        data = stream.read(size + 1)
    if len(data) != size or hashlib.sha256(data).hexdigest() != metadata["sha256"]:
        raise ValueError("Release binary checksum mismatch")
    binary = work / "prior"
    binary.write_bytes(data)
    binary.chmod(0o700)
    print(f"ok  verified official signature, size and both SHA-256 digests for {tag} {arch}")
    return binary

def db_checkpoint():
    # Open read-only, as the same unprivileged user as the panel. Export no
    # credentials, application settings, raw audit text or SQL dumps.
    check = """
import json, sqlite3
db = sqlite3.connect("file:/var/lib/arivo/arivo.sqlite?mode=ro", uri=True)
assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
assert not db.execute("PRAGMA foreign_key_check").fetchall()
version = db.execute("PRAGMA user_version").fetchone()[0]
row = db.execute("SELECT id, ts, kind FROM events WHERE kind='service' ORDER BY id LIMIT 1").fetchone()
assert row
print(json.dumps([version, row]))
"""
    return json.loads(subprocess.check_output(
        ["sudo", "-n", "-u", "arivo", "/usr/bin/python3", "-I", "-c", check], text=True))


def pid(unit):
    result = int(root("systemctl", "show", unit, "-p", "MainPID", "--value"))
    assert result > 0
    return result


def launch(panel, instance, marker):
    app = mutate(panel, "deploy", config=dict(project="published", instance=instance,
                 method="systemd", memory=32, source="published-worker", env={"CHECK_VALUE": marker}))
    unit = app["runtime"]["targets"][0].removeprefix("systemd:")
    assert re.fullmatch(r"arivo-[0-9a-f]{16}\.service", unit)
    return dict(id=app["id"], unit=unit, pid=pid(unit), release=app["runtime"]["release"])


def check_applications(panel, apps, marker):
    rows = {r["id"]: r for r in panel.node("projects")}
    assert rows.keys() == {app["id"] for app in apps}
    for app in apps:
        runtime = rows[app["id"]]["runtime"]
        assert runtime["running"] and runtime["release"] == app["release"]
        assert pid(app["unit"]) == app["pid"]
        directory = app["unit"].removesuffix(".service")
        assert root("cat", f"/var/lib/{directory}/proof") == marker


def create_access(panel):
    grant = policy(targets=[dict(node="local", project="published", instance="prod")],
                   zones=["applications"])
    api = panel.send("panel/api-keys", dict(action="create", name="published-key", policy=grant))
    login = dict(name="published-reader", password=secrets.token_urlsafe(27))
    invitation = panel.send("panel/team", dict(action="invite", name=login["name"],
                                                role="viewer", policy=grant))
    guest = Panel(panel.base)
    guest.token = guest.send("auth/join", login | {"code": invitation["code"]})["token"]
    spec = dict(action="inventory", title="Published upgrade", cron="0 8 * * 1",
                zone="UTC", targets=["local"], paused=True)
    job = panel.send("panel/job-save", {"job": spec})["id"]
    return dict(login=login, guest=guest, member=invitation["member"]["id"], key=api["key"]["id"],
                operations=guest.send("panel/my-access")["policy"]["operations"], token=api["token"], job=job)


def check_access(panel, access, marker):
    guest = access["guest"]
    assert guest.send("panel/my-access")["policy"]["operations"] == access["operations"]
    for rows in [guest.node("projects"), machine(panel, access["token"], "control/nodes/local/projects", {})]:
        assert [row["id"] for row in rows] == ["published:prod"]
        assert marker not in json.dumps(rows)
    guest.node("overview", expected=403)
    machine(panel, access["token"], "control/nodes/local/overview", {}, 403)
    jobs = [job for job in panel.send("panel/jobs")["jobs"] if job["id"] == access["job"]]
    assert len(jobs) == 1 and jobs[0]["paused"] and jobs[0]["cron"] == "0 8 * * 1"


def revoke_access(panel, access):
    panel.send("panel/api-keys", dict(action="revoke", id=access["key"]))
    revoke = dict(action="revoke", id=access["member"])
    preview = panel.send("panel/team", revoke | {"preview": True})
    panel.send("panel/team", revoke | dict(plan=preview["plan"], confirm=True))
    panel.send("panel/job-delete", dict(id=access["job"]))


def check_revoked(panel, access):
    machine(panel, access["token"], "control/nodes/local/projects", {}, 401)
    access["guest"].node("projects", expected=401)
    assert not any(job["id"] == access["job"] for job in panel.send("panel/jobs")["jobs"])


def assert_legacy_permissions(panel, tag):
    permissions = panel.node("server-permissions")
    assert permissions["previous"] == tag[1:] and permissions["review"]
    enabled = set(permissions["enabled"])
    assert {"apps", "logs", "updates", "rollback", "auto-deploy"} <= enabled
    assert enabled.isdisjoint({"clients", "auto-restart", "auto-cleanup", "unlimited-writes"})
    later = {"connections", "packages", "backups", "migration"}
    if tag == "v0.3.3":
        assert enabled.isdisjoint(later)
    else:
        assert later <= enabled
    assert root("stat", "-c", "%u:%a", "/etc/arivo/permissions.json") == "0:600"


def update(panel, tag, target, work, folder, channel):
    # 0.3.3 only has a signed installed channel. 0.14 also knows the
    # explicit prerelease selection and requires separate consent.
    preview = tag == "v0.14.0-rc.1" and "-" in target.split("+")[0]
    if preview:
        publish_preview(work, folder, channel, target)
        track = panel.send("panel/release-track", {"track": "prerelease"})
        assert track["release"]["track"] == "prerelease"
    check = panel.send("panel/check-release")
    assert check["nodes"][0]["update_available"]
    assert check["release"]["current"] == tag[1:] and check["release"]["available"] == target
    # The published reader understands only the unsuffixed, signed document.
    english = (folder / "CHANGELOG.md").read_text(encoding="utf-8")
    top = english.split("\n## v", 2)[1]
    version, *lines = top.splitlines()
    assert version == target and "<!-- arivo-notes-v1 en -->" in english
    changes = [line[2:] for line in lines if line.startswith("- ")]
    assert changes and check["release"]["notes"] == {"version": target, "changes": changes}
    print("ok  earlier_updater_reads_complete_signed_english_release_notes")
    request = dict(ids=["local"], version=target)
    if preview:
        panel.send("panel/start-release", request, 400)
        request.update(track="prerelease", accept_prerelease=True)
    plan = panel.send("panel/start-release", request)["plan"]
    assert plan["steps"][0]["state"] == "waiting"

    def switched():
        status = json.loads(root("arivo", "update", "status"))
        return status["current"] == target and status["last"].get("state") == "done"

    wait_until(switched, timeout=120)


def check_installer_failure(work, old, current, target, schema, event, *, signed_installer=None):
    """The *real* old DB must still open after migration and a failed service start."""
    require_guest()
    before = pid("arivo.service")
    origin = [root("sha256sum", "/etc/arivo/"+name) for name in ("channel","release.pub","panel.env")]
    if signed_installer:
        saved_policy = root("sha256sum", "/etc/arivo/permissions.json")

    def install(flag):
        command = ["sh", str(signed_installer), "panel"] if signed_installer else [str(current), "install"]
        return subprocess.run(["sudo", "-n", *command, flag, "--local", "--proxy", "none"],
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=165)
    mixed = install("--docker")
    assert mixed.returncode and b"--native" in mixed.stderr and b"--docker" in mixed.stderr
    assert before == pid("arivo.service")
    assert filecmp.cmp(old, INSTALLED, shallow=False)
    # This held loopback port makes the new binary exit after Store::open.
    # A host-only service drop-in exists solely for this job on a fresh VM.
    prefix="/run/systemd/system/arivo.service.d"
    dropin=prefix+"/88-arivo-reinstall-ci.conf"
    probe="/run/arivo-reinstall-ci.py"
    seen="/var/lib/arivo/fixture-reinstall-schema"
    local=work/"refuse-start.py"
    local.write_text("""import socket, sqlite3, subprocess, sys
from pathlib import Path
app="/usr/local/bin/arivo"
if subprocess.check_output([app,"--version"],text=True).strip() != "arivo " + sys.argv[1]:
    raise SystemExit(0)
with socket.socket() as busy:
    busy.bind(("127.0.0.1",0))
    busy.listen(1)
    addr="127.0.0.1:"+str(busy.getsockname()[1])
    p=subprocess.run([app,"serve","--listen",addr],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,timeout=12)
    if p.returncode and b"os error 98" in p.stderr:
        with sqlite3.connect('/var/lib/arivo/arivo.sqlite') as db:
            Path('/var/lib/arivo/fixture-reinstall-schema').write_text(str(db.execute('PRAGMA user_version').fetchone()[0]))
raise SystemExit(1)
""")
    assert re.fullmatch(r"[a-zA-Z0-9.\-]+",target)
    unit=work/"reject-unit.conf"
    unit.write_text(f"[Service]\nExecStartPre=/usr/bin/python3 -I -B {probe} {target}\n")
    root("install","-d","-m","0755",prefix)
    root("install","-m","0644",str(local),probe)
    root("install","-m","0644",str(unit),dropin)
    try:
        root("systemctl","daemon-reload")
        failed=install("--native")
        assert failed.returncode and "The previous program, data and service settings were restored" in failed.stderr.decode("utf8","replace"), "Expected compensating reinstall rollback"
        assert root("cat",seen)=="6"
        assert filecmp.cmp(old,INSTALLED,shallow=False)
        assert db_checkpoint()==[schema,event]
        assert [root("sha256sum","/etc/arivo/"+name) for name in ("channel","release.pub","panel.env")]==origin
        if signed_installer:
            assert root("sha256sum", "/etc/arivo/permissions.json") == saved_policy
        else:
            root("test","!","-e","/etc/arivo/permissions.json")
        assert pid("arivo.service")>0
    finally:
        root("rm","-f","--",dropin,probe,seen)
        root("systemctl","daemon-reload")
    print("ok  reinstall migration failed after DB open, restored original schema, credentials and binary")


def check_stale_policy_migration(current):
    """A second CLI cannot create the first policy for a different installation."""
    require_guest()
    policy = "/etc/arivo/permissions.json"
    previous = "/var/lib/arivo-executor/previous"
    root("test", "!", "-e", policy)
    root("test", "!", "-e", previous)
    root("install", "-d", "-m", "0700", previous)
    root("install", "-m", "0755", INSTALLED, previous + "/arivo")
    try:
        shown = subprocess.run(["sudo", "-n", str(current), "settings", "--show"],
                               stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
        assert shown.returncode and b"/usr/local/bin/arivo" in shown.stderr
        root("test", "!", "-e", policy)
    finally:
        root("unlink", previous + "/arivo")
        root("rmdir", previous)
    print("ok  a different CLI cannot create initial permissions on a legacy installation")


def exercise(work, old, current, tag):
    prior = version(old)
    target = version(current)
    assert prior == tag[1:] and target != prior
    key, folder = work / "test.pem", work / "package"
    channel = Path(root("mktemp", "-d", "/opt/arivo-channel.XXXXXXXX"))
    subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)
    publish_fixture(old, key, folder, channel)
    # These published installers predate --profile. Never pre-seed the
    # permissions file: the real upgrade must derive its safe legacy defaults.
    setup = root("sh", str(channel / "install.sh"), "panel", "--native", "--proxy", "none", "--local")
    assert filecmp.cmp(old, INSTALLED, shallow=False)
    root("test", "!", "-e", "/etc/arivo/permissions.json")
    if tag == "v0.14.0-rc.1":
        check_stale_policy_migration(current)
    port = int(re.search(r"http://localhost:(\d+)", setup).group(1))
    panel = Panel(f"http://127.0.0.1:{port}")
    password, secret = panel.enroll(owner_code(setup))
    panel.send("panel/save-settings", {"zone": "staging.example.org"})
    mutate(panel, "save-storage", minutes=5)
    place("published-worker", '#!/bin/sh\nset -eu\nprintf "%s" "$CHECK_VALUE" > "$STATE_DIRECTORY/proof"\nexec /bin/sleep 1200\n')
    marker = secrets.token_urlsafe(18)
    apps = [launch(panel, name, marker) for name in ("prod", "test")]
    check_applications(panel, apps, marker)
    access = None
    if tag != "v0.3.3":
        access = create_access(panel)
        check_access(panel, access, marker)
    schema, event = db_checkpoint()
    assert schema == SCHEMAS[tag]
    restored_login = None
    if tag=="v0.3.3":
        check_installer_failure(work,old,current,target,schema,event)
        panel.token=None
        restored_login = login_owner(panel, password, secret)
        check_applications(panel,apps,marker)
        assert panel.send("panel/settings")["zone"]=="staging.example.org"
        assert panel.node("storage")["minutes"]==5
    publish_fixture(current, key, folder, channel)
    update(panel, tag, target, work, folder, channel)
    assert filecmp.cmp(current, INSTALLED, shallow=False)
    assert root("cat", "/etc/arivo/panel-mode") == "native"
    panel.node("overview", expected=401)
    panel.token = None
    login_owner(panel, password, secret, restored_login)
    wait_until(lambda: panel.send("panel/release")["plan"]["steps"][0]["state"] == "done")
    assert panel.send("panel/settings")["zone"] == "staging.example.org"
    assert panel.node("storage")["minutes"] == 5
    assert db_checkpoint() == [6, event]
    assert_legacy_permissions(panel, tag)
    check_applications(panel, apps, marker)
    if access:
        guest = access["guest"]
        guest.token = None
        guest.token = guest.send("auth/member-login", access["login"])["token"]
    else:
        # API keys, team members and schedules did not exist in 0.3.3.
        access = create_access(panel)
    check_access(panel, access, marker)
    print(f"ok  real upgrade {prior} to {target}, SQLite v{schema} to v6, owner, apps, scoped access and job")

    # An attempted downgrade must leave even changes made *after* migration
    # intact. The old updater wrote no compatibility receipt, including in
    # 0.14 where SQL user_version alone happens to match.
    revoke_access(panel, access)
    check_revoked(panel, access)
    apps.append(launch(panel, "after", marker))
    panel.send("panel/save-settings", {"zone": "changed.example.org"})
    root("arivo", "settings", "--disable", "auto-deploy")
    saved = panel.node("server-permissions")
    assert not saved["review"] and "auto-deploy" not in saved["enabled"]
    previous = Path("/var/lib/arivo-executor/previous")
    root("test", "!", "-e", str(previous / "compatibility.json"))
    assert root("sha256sum", str(previous / "arivo")).split()[0] == hashlib.sha256(old.read_bytes()).hexdigest()
    status = json.loads(root("arivo", "update", "status"))
    assert not status["rollback"] and "Manual rollback is unavailable" in status["rollback_reason"]
    panel_pid = pid("arivo.service")
    denied = subprocess.run(["sudo", "-n", INSTALLED, "rollback"], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=90, text=True)
    assert denied.returncode and "Manual rollback is unavailable" in denied.stderr
    assert pid("arivo.service") == panel_pid and filecmp.cmp(current, INSTALLED, shallow=False)
    assert db_checkpoint() == [6, event]
    assert panel.node("server-permissions") == saved
    assert panel.send("panel/settings")["zone"] == "changed.example.org"
    check_applications(panel, apps, marker)
    check_revoked(panel, access)
    print(f"ok  incompatible rollback to {prior} blocked before shutdown; no credentials or jobs resurrected")
    for app in apps:
        mutate(panel, "lifecycle", id=app["id"], action="stop")
    root("arivo", "uninstall", "--yes")


def main():
    require_guest()
    if (os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.environ.get("ARCH") != platform.machine() or not __debug__):
        raise SystemExit("Use a fresh hosted CI runner with the native architecture and assertions enabled")
    if len(sys.argv) != 3 or sys.argv[2] not in SCHEMAS:
        raise SystemExit("Pass dist/arivo and a supported release tag")
    for path in (INSTALLED, "/etc/arivo", "/var/lib/arivo", "/var/lib/arivo-executor",
                 "/srv/arivo/sources/published-worker"):
        if os.path.lexists(path):
            raise SystemExit("Use a clean VM without an existing Arivo installation")
    current = Path(sys.argv[1]).resolve(strict=True)
    tag = sys.argv[2]
    with tempfile.TemporaryDirectory() as work:
        old = fetch_prior(Path(work), tag, platform.machine())
        exercise(Path(work), old, current, tag)


if __name__ == "__main__":
    main()
