"""Exercise binary-only rollback with a synthetic compatible predecessor.

Both builds use the same source. The earlier one has only its package version
changed in a temporary directory. No test hooks, external signing or release.
"""
import filecmp
import json
import os
from pathlib import Path
import platform
import re
import socket
import subprocess
import sys
import tempfile
import time

from http_smoke import Panel, code_for
from lab_deploy import place
from lab_services import owner_code, require_guest, root, mutate

INSTALLED = "/usr/local/bin/arivo"


def version(binary):
    return subprocess.check_output([binary, "--version"], text=True).split()[1]


def login_owner(panel, password, secret, previous=None):
    """Keep replay protection across a binary switch and use a fresh TOTP step."""
    data = {"name": "owner", "password": password}
    if previous is not None:
        used, step = previous
        panel.send("auth/login", data | {"otp": used}, 400)
        # A quick rollback can complete in the same 30-second step. Only
        # wait for the remaining part, including a small scheduling margin.
        delay = (step + 1) * 30 + .1 - time.time()
        if delay > 0:
            time.sleep(delay)
    otp = code_for(secret)
    panel.token = panel.send("auth/login", data | {"otp": otp})["token"]
    return otp, int(time.time()) // 30


def wait_until(check, timeout=70):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(1)
    raise AssertionError("Timed out waiting for " + check.__name__)


def reject_invalid_mode_before_shutdown(binary):
    """A broken installation marker must never interrupt the current panel."""
    mode = "/etc/arivo/panel-mode"
    assert root("cat", mode) == "native"
    before = root("systemctl", "show", "-p", "MainPID", "--value", "arivo.service")
    assert int(before) > 0
    try:
        root("truncate", "-s", "0", mode)
        refused = subprocess.run(["sudo", "-n", INSTALLED, "rollback"],
                                 capture_output=True, timeout=80)
        assert refused.returncode and b"panel-mode" in refused.stderr
        assert filecmp.cmp(binary, INSTALLED, shallow=False)
        assert root("systemctl", "show", "-p", "MainPID", "--value", "arivo.service") == before
    finally:
        subprocess.run(["sudo", "-n", "tee", mode], input=b"native\n",
                       stdout=subprocess.DEVNULL, check=True)
    print("ok  invalid_install_mode_keeps_the_original_panel_running")


def reject_stale_commands(binary):
    """The other build must not rewrite grants or replace a rollback snapshot."""
    files = ["/etc/arivo/permissions.json", "/var/lib/arivo-executor/previous/compatibility.json",
             "/var/lib/arivo-executor/previous/arivo", INSTALLED]
    before = root("sha256sum", *files)
    pid = root("systemctl", "show", "-p", "MainPID", "--value", "arivo.service")
    assert int(pid) > 0
    for args in [("settings", "--profile", "basic"), ("rollback",)]:
        result = subprocess.run(["sudo", "-n", binary, *args], stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=30)
        assert result.returncode and b"/usr/local/bin/arivo" in result.stderr
        assert root("sha256sum", *files) == before
        assert root("systemctl", "show", "-p", "MainPID", "--value", "arivo.service") == pid
    print("ok  stale commands preserve permissions, predecessor and running service")


def publish_fixture(binary, key, folder, channel):
    """Sign for the VM's temporary file mirror without production credentials."""
    subprocess.run(["sh", "packaging/package.sh", binary, key, folder,
                    channel.as_uri()], stdout=subprocess.DEVNULL, check=True)
    for item in folder.iterdir():
        root("install", "-m", "0600", str(item), str(channel / item.name))


def publish_preview(work, folder, channel, target):
    """Expose the exact current payload through the real prerelease selector."""
    releases = [dict(tag_name="v"+target, prerelease=True, draft=False, assets=[
        dict(name="arivo-linux-"+platform.machine()+"."+ext, state="uploaded")
        for ext in ["json", "sig", "gz"]])]
    index = Path(work) / "prereleases.json"
    index.write_text(json.dumps(releases))
    root("install", "-m", "0600", str(index), str(channel/index.name))
    preview = channel / "previews" / ("v"+target)
    root("install", "-d", "-m", "0700", str(preview))
    for item in folder.iterdir():
        root("install", "-m", "0600", str(item), str(preview/item.name))


def main():
    require_guest()
    assert not Path("/etc/arivo").exists() and not Path(INSTALLED).exists()
    previous, current = (str(Path(x).resolve()) for x in sys.argv[1:3])
    prior, target = version(previous), version(current)
    assert prior != target
    assert os.access(previous, os.X_OK) and os.access(current, os.X_OK)
    if os.environ.get("ARIVO_LAB_VM") == "yes":
        assert not Path("/var/run/docker.sock").exists() and not Path("/usr/bin/docker").exists()
    with tempfile.TemporaryDirectory() as work:
        key = Path(work) / "key.pem"
        folder = Path(work) / "package"
        # The broker has a private /tmp, so use a separate root-owned test mirror.
        channel = Path(root("mktemp", "-d", "/opt/arivo-channel.XXXXXXXX"))
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)

        publish_fixture(previous, key, folder, channel)
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 8731))
            busy.listen()
            setup = root("sh", str(channel / "install.sh"), "panel", "--local", "--profile", "all")
            port = int(re.search(r"http://localhost:(\d+)", setup).group(1))
            assert 8731 < port <= 8831
            assert f"127.0.0.1:{port}:127.0.0.1:{port}" in setup
            assert busy.getsockname()[1] == 8731
            panel = Panel(f"http://127.0.0.1:{port}")
            code = owner_code(setup)
            assert code not in panel.base
            password, secret = panel.enroll(code)
            print("ok  busy_panel_port_preserves_listener_and_reports_working_tunnel")
        assert filecmp.cmp(previous, INSTALLED, shallow=False)
        reader, writer = os.pipe()
        os.close(reader)
        try:
            closed = subprocess.run(["sudo", "-n", "arivo", "update", "status"], stdout=writer,
                                    stderr=subprocess.PIPE, timeout=10)
        finally:
            os.close(writer)
        assert closed.returncode == 0 and b"panicked" not in closed.stderr
        assert json.loads(root("arivo", "update", "status"))["current"] == prior
        print("ok  status_cli_survives_closed_stdout_and_returns_valid_json_next_time")
        assert panel.send("auth/status")["session"]["language"] == "en"
        panel.send("auth/language", {"language": "ru"})
        # The test destination has no routes. Never send a test message here.
        panel.send("panel/channel-set", {"channel": "webhook", "config": {
            "enabled": True, "secret": "https://localhost:1/fixture", "language": "de"
        }})
        initial = panel.send("panel/channels")["channels"]["webhook"]
        assert initial["language"] == "de" and initial["has_secret"]
        assert "fixture" not in json.dumps(initial)
        panel.send("panel/save-settings", {"zone": "staging.example.org"})
        from control_scenarios import machine, policy
        access = panel.send("panel/api-keys", dict(action="create", name="before-upgrade", policy=policy(zones=["servers"])))
        team = panel.send("panel/team",dict(action="group-create",name="Prior",role="operator",
            policy=policy(zones=["servers"],rights=["read","change"],mode="allow")))["group"]
        job = panel.send("panel/job-save",dict(job=dict(action="inventory",targets=["local"],cron="0 8 * * 1",
            zone="UTC",paused=True,title="Before upgrade")))["id"]
        place("qa-native", "#!/bin/sh\nexec /bin/sleep 1200\n")
        app = mutate(panel, "deploy", config=dict(project="native", instance="prod",
                    method="systemd", memory=32, cpu=0.25, source="qa-native"))
        native = app["runtime"]["targets"][0].removeprefix("systemd:")

        def pid():
            return int(root("systemctl", "show", "-p", "MainPID", "--value", native))

        original_pid = pid()
        assert original_pid
        assert root("systemctl", "show", native, "-p", "User", "--value").startswith("arivo-")
        assert root("systemctl", "show", native, "-p", "MemoryMax", "--value") == str(32 * 1024**2)
        publish_fixture(current, key, folder, channel)
        is_preview = "-" in target.split("+")[0]
        if is_preview:
            publish_preview(work, folder, channel, target)
            panel.send("panel/release-track",{"track":"https://other.invalid"},400)
            panel.send("panel/release-track",{"track":"stable"},400)
            selected=panel.send("panel/release-track",{"track":"prerelease"})["release"]
            assert selected["track"]=="prerelease" and not selected.get("available")
            assert version(INSTALLED)==prior
        check = panel.send("panel/check-release")
        assert check["nodes"][0]["update_available"]
        status = check["release"]
        assert status["current"] == prior and status["available"] == target
        assert status["notes"]["version"] == target and status["notes"]["changes"]
        notes = status["notes"]
        assert notes["language"] == "en"
        for tag in ("de", "ru"):
            translated = notes["translations"][tag]
            assert translated["language"] == tag and translated["version"] == target
            assert len(translated["changes"]) == len(notes["changes"])
        print("ok  verified_changelog_for_available_release")
        panel.send("panel/start-release", {"ids": ["local"], "version": "0.0.0"}, expected=400)
        assert version(INSTALLED) == prior
        request={"ids":["local"],"version":target}
        if is_preview:
            assert status["available_prerelease"] and status["track"]=="prerelease"
            panel.send("panel/start-release",request,400)
            panel.send("panel/start-release",request|dict(accept_prerelease=True,track="installed"),400)
            request.update(accept_prerelease=True,track="prerelease")
        plan=panel.send("panel/start-release",request)
        if is_preview:
            assert plan["plan"]["track"]=="prerelease"
            assert root("cat","/etc/arivo/channel")==channel.as_uri()
            print("ok  explicit signed prerelease channel selection and consent, installer source unchanged")
        assert plan["plan"]["steps"][0]["state"] == "waiting"

        def upgraded():
            result = json.loads(root("arivo", "update", "status"))
            return result["current"] == target and result["last"].get("state") == "done"

        def check_owner(zone="staging.example.org", previous_login=None):
            panel.node("overview", expected=401)
            panel.token = None
            used = login_owner(panel, password, secret, previous_login)
            assert panel.send("panel/settings")["zone"] == zone
            assert panel.send("auth/status")["session"]["language"] == "ru"
            assert panel.send("panel/channels")["channels"]["webhook"] == initial
            assert not panel.send("panel/deliveries")
            first = next(row for row in panel.node("projects") if row["id"] == app["id"])
            assert first["runtime"]["running"] and first["runtime"]["release"] == app["runtime"]["release"]
            assert pid() == original_pid
            return used

        wait_until(upgraded)
        assert filecmp.cmp(current, INSTALLED, shallow=False)
        first_login = check_owner()
        print("ok  first_project_list_after_upgrade_reports_live_instance")
        assert not panel.send("panel/release")["nodes"][0]["update_available"]
        wait_until(lambda: panel.send("panel/release")["plan"]["steps"][0]["state"] == "done")
        completed = panel.send("panel/release")
        latest = completed["release"]["history"][0]
        assert latest["version"] == target and latest["changes"] == notes["changes"]
        for tag in ("de", "ru"):
            assert latest["translations"][tag] == notes["translations"][tag]
        print("ok  installed_history_matches_the_previous_verified_offer_in_three_languages")
        if is_preview:
            assert completed["release"]["track"]=="prerelease" and completed["release"]["prerelease"]
            assert panel.send("panel/release-track",{"track":"installed"})["release"]["available"] is None
        attempt = completed["plan"]["steps"][0]["request_id"]
        assert attempt and completed["release"]["last"]["request_id"] == attempt
        print(f"ok  real_upgrade_{platform.machine()} {prior} -> {target} with the same app PID")
        # A manual rollback must retain changes made after the switch.
        extra = mutate(panel, "deploy", config=dict(project="native", instance="after-upgrade",
                       method="systemd", memory=32, source="qa-native"))
        extra_unit = extra["runtime"]["targets"][0].removeprefix("systemd:")
        extra_pid = root("systemctl", "show", "-p", "MainPID", "--value", extra_unit)
        assert int(extra_pid) > 0
        panel.send("panel/save-settings", {"zone": "changed.example.org"})
        panel.send("panel/api-keys",dict(action="revoke",id=access["key"]["id"]))
        edit=dict(action="group-edit",id=team["id"],name="Prior",role="viewer",policy=policy(zones=["servers"]))
        review=panel.send("panel/team",edit | dict(preview=True))
        panel.send("panel/team",edit | dict(plan=review["plan"],confirm=True))
        panel.send("panel/job-delete",dict(id=job))
        reject_invalid_mode_before_shutdown(current)
        root("arivo", "rollback")
        assert filecmp.cmp(previous, INSTALLED, shallow=False)
        assert json.loads(root("arivo", "update", "status"))["last"]["state"] == "rolled_back"
        check_owner("changed.example.org", first_login)
        print("ok  rollback rejects a previously used code and accepts a fresh owner login")
        print("ok  account_and_destination_languages_survive_upgrade_and_supported_rollback")
        machine(panel,access["token"],"control/nodes/local/storage",{},401)
        assert next(row for row in panel.send("panel/team",dict(action="list"))["groups"] if row["id"]==team["id"])["role"]=="viewer"
        assert not any(row["id"]==job for row in panel.send("panel/jobs")["jobs"])
        def extra_recovered():
            return any(row["id"] == extra["id"]
                       and row["runtime"]["release"] == extra["runtime"]["release"]
                       and row["runtime"]["running"] for row in panel.node("projects"))

        wait_until(extra_recovered)
        assert root("systemctl", "show", "-p", "MainPID", "--value", extra_unit) == extra_pid
        mutate(panel, "lifecycle", id=extra["id"], action="stop")
        print("ok  rollback_recovers_post_snapshot_deployment_without_restart")
        mutate(panel, "lifecycle", id=app["id"], action="stop")
        print("ok  manual rollback retained revoked access, role changes, current settings and removed schedule")
        reject_stale_commands(current)


if __name__ == "__main__":
    main()
