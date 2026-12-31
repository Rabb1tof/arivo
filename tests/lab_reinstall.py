"""A signed A → B update followed by a failed and a successful C reinstall.

Only on a new offline VM. Local test keys and all installations die with
the guest. A, B and C must use the same compatible database format.
"""
import filecmp
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile

from http_smoke import Panel
from lab_deploy import place
from lab_published_upgrade import check_installer_failure, db_checkpoint, pid
from lab_services import mutate, require_guest, root
from lab_upgrade import INSTALLED, login_owner, publish_fixture, version, wait_until


def status():
    return json.loads(root("arivo", "update", "status"))


def interrupted_return(work, installer, old, current, version_c):
    """Stop a test-only installer at a barrier and retain a later admin decision."""
    policy = "/etc/arivo/permissions.json"
    backup = "/run/arivo-reinstall-policy.json"
    ready = "/var/lib/arivo/fixture-before-failure"
    release = "/var/lib/arivo/fixture-release-failure"
    hold = "/run/arivo-reinstall-barrier.py"
    dropin = "/run/systemd/system/arivo.service.d/88-arivo-reinstall-barrier.conf"
    guard = "/etc/systemd/system/arivo.service.d/99-arivo-reinstall.conf"
    for path in (backup, ready, release, hold, dropin, guard):
        root("test", "!", "-e", path)
    assert re.fullmatch(r"[a-zA-Z0-9.\-]+", version_c)
    barrier = work / "barrier.py"
    barrier.write_text(f"""from pathlib import Path
import subprocess, sys, time
if subprocess.check_output(["/usr/local/bin/arivo","--version"],text=True).strip()=="arivo "+sys.argv[1]:
    Path({ready!r}).touch()
    for _ in range(600):
        if Path({release!r}).exists():
            break
        time.sleep(.05)
    raise SystemExit(1)
""")
    config = work / "barrier.conf"
    config.write_text(f"[Service]\nRestart=no\nExecStartPre=/usr/bin/python3 -I -B {hold} {version_c}\n")
    root("install", "-m", "0600", policy, backup)
    root("install", "-m", "0644", str(barrier), hold)
    root("install", "-d", "-m", "0755", str(Path(dropin).parent))
    root("install", "-m", "0644", str(config), dropin)
    root("systemctl", "daemon-reload")
    with subprocess.Popen(["sudo", "-n", "sh", str(installer), "panel", "--native", "--local", "--proxy", "none"],
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as command:
        try:
            def at_barrier():
                assert command.poll() is None
                return not subprocess.run(["sudo", "-n", "test", "-f", ready], check=False).returncode
            wait_until(at_barrier)
            root("arivo", "settings", "--disable", "requests")
            changed = root("sha256sum", policy)
            assert changed.split()[0] != root("sha256sum", backup).split()[0]
        finally:
            root("touch", release)
        _, failure = command.communicate(timeout=150)
        assert command.returncode and b"recover-reinstall" in failure
    assert status()["switch_pending"] and filecmp.cmp(current, INSTALLED, shallow=False)
    root("test", "-f", guard)
    root("unlink", dropin)
    root("systemctl", "daemon-reload")
    # With the fixture removed, the application's own condition must block boot.
    root("systemctl", "start", "arivo.service")
    assert root("systemctl", "show", "-p", "MainPID", "--value", "arivo.service") == "0"
    assert root("systemctl", "show", "-p", "ConditionResult", "--value", "arivo.service") == "no"
    refused = subprocess.run(["sudo", "-n", "arivo", "recover-reinstall"], capture_output=True, timeout=90)
    assert refused.returncode and b"permissions.json" in refused.stderr
    assert root("sha256sum", policy) == changed
    assert filecmp.cmp(current, INSTALLED, shallow=False)
    root("install", "-m", "0600", backup, policy)
    root("arivo", "recover-reinstall")
    root("test", "!", "-e", guard)
    assert not status().get("switch_pending") and filecmp.cmp(old, INSTALLED, shallow=False)
    assert pid("arivo.service") > 0
    print("ok  interrupted reinstall blocks start, preserves policy changes and resumes only with matching files")


def run():
    require_guest()
    if not (__debug__ and os.environ.get("ARIVO_LAB_VM") == "yes"
            and socket.gethostname().startswith("arivo-lab-")
            and subprocess.check_output(["systemd-detect-virt", "--vm"], text=True).strip() in {"qemu", "kvm"}
            and not subprocess.check_output(["ip", "route", "show", "default"])):
        raise SystemExit("Use a disposable offline VM")
    assert not Path("/etc/arivo").exists() and not Path(INSTALLED).exists()
    first, second, third = (Path(f).resolve(strict=True) for f in sys.argv[1:])
    a, b, c = map(version, [first, second, third])
    assert len({a, b, c}) == 3
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        key = work / "test.pem"
        channel = Path(root("mktemp", "-d", "/opt/arivo-channel.XXXXXXXX"))
        installer = channel / "install.sh"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)

        publish_fixture(first, key, work / "first", channel)
        setup = root("sh", str(installer), "panel", "--native", "--local", "--proxy", "none", "--profile", "all")
        assert filecmp.cmp(first, INSTALLED, shallow=False)
        port = int(re.search(r"http://localhost:(\d+)", setup).group(1))
        panel = Panel(f"http://127.0.0.1:{port}")
        password, secret = panel.enroll(re.search(r"Код владельца\s+(\S+)", setup).group(1))
        place("qa-reinstall", "#!/bin/sh\nexec /bin/sleep 1200\n")
        app = mutate(panel, "deploy", config=dict(project="native", instance="check",
                     method="systemd", memory=32, source="qa-reinstall"))
        unit = app["runtime"]["targets"][0].removeprefix("systemd:")
        original = pid(unit)
        publish_fixture(second, key, work / "second", channel)
        root("arivo", "update", "apply", "--expected", b)
        assert filecmp.cmp(second, INSTALLED, shallow=False)
        state = status()
        assert state["current"] == b and state["rollback"] and state["rollback_version"] == a
        panel.token = None
        used = login_owner(panel, password, secret)
        panel.send("panel/save-settings", {"zone": "reinstall.example.org"})
        # The checkpoint tracks the service audit row produced by this change.
        mutate(panel, "save-storage", minutes=5)
        proof = "/var/lib/arivo-executor/previous/compatibility.json"
        previous = root("sha256sum", proof)
        schema, event = db_checkpoint()
        print("ok  signed update offers the immediately preceding version")

        publish_fixture(third, key, work / "third", channel)
        check_installer_failure(work, second, third, c, schema, event, signed_installer=installer)
        assert root("sha256sum", proof) == previous
        state = status()
        assert state["current"] == b and state["rollback"] and state["rollback_version"] == a
        assert pid(unit) == original
        print("ok  failed reinstall restored the previous rollback receipt")

        interrupted_return(work, installer, second, third, c)
        assert root("sha256sum", proof) == previous
        assert db_checkpoint() == [schema, event]
        assert pid(unit) == original

        root("sh", str(installer), "panel", "--native", "--local", "--proxy", "none")
        assert filecmp.cmp(third, INSTALLED, shallow=False)
        root("test", "!", "-e", proof)
        state = status()
        assert state["current"] == c and not state["rollback"] and not state["rollback_version"]
        assert "Manual rollback is unavailable" in state["rollback_reason"]
        before = pid("arivo.service")
        attempt = subprocess.run(["sudo", "-n", INSTALLED, "rollback"],
                                 capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)
        assert attempt.returncode and "Manual rollback is unavailable" in attempt.stderr
        assert pid("arivo.service") == before and pid(unit) == original
        assert db_checkpoint() == [schema, event]
        panel.token = None
        login_owner(panel, password, secret, used)
        assert panel.send("panel/settings")["zone"] == "reinstall.example.org"
        assert panel.node("storage")["minutes"] == 5
        assert not panel.send("panel/release")["release"]["rollback"]
        print("ok  signed reinstall retained settings and apps and blocked a two-version rollback")


if __name__ == "__main__":
    run()
