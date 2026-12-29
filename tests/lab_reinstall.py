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
from lab_upgrade import INSTALLED, login_owner, publish_fixture, version


def status():
    return json.loads(root("arivo", "update", "status"))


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

        root("sh", str(installer), "panel", "--native", "--local", "--proxy", "none")
        assert filecmp.cmp(third, INSTALLED, shallow=False)
        root("test", "!", "-e", proof)
        state = status()
        assert state["current"] == c and not state["rollback"] and not state["rollback_version"]
        assert "Ручной откат недоступен" in state["rollback_reason"]
        before = pid("arivo.service")
        attempt = subprocess.run(["sudo", "-n", INSTALLED, "rollback"],
                                 capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)
        assert attempt.returncode and "Ручной откат недоступен" in attempt.stderr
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
