"""Download from the public GitHub URL and install on a fresh hosted runner."""
import filecmp
import hashlib
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import time
from urllib import request

from http_smoke import Panel
from lab_services import require_guest, root


def main():
    require_guest()
    assert os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    assert not Path("/etc/arivo").exists()
    binary, expected, role = sys.argv[1:4]
    assert role in ("panel", "agent")
    assert re.fullmatch(r"[a-f0-9]{64}", expected)
    repo = os.environ["GITHUB_REPOSITORY"]
    channel = f"https://github.com/{repo}/releases/latest/download"
    url = channel + "/install.sh"
    # Allow for propagation on GitHub's CDN. Refuse an older "latest" link.
    for _ in range(16):
        probe = subprocess.run(["curl", "-qfsSL", "--proto", "=https", "--proto-redir", "=https",
                                "--max-time", "25", "--max-filesize", "65536", url],
                               capture_output=True)
        if probe.returncode == 0 and hashlib.sha256(probe.stdout).hexdigest() == expected:
            break
        time.sleep(4)
    else:
        raise AssertionError("The published installer did not match the release job")
    command = f"curl -fsSL {url} | sh" + (" -s -- agent" if role == "agent" else "")
    assert command in Path("README.md").read_text()
    # The setup code belongs to this disposable machine. Never put it in job logs.
    proc = subprocess.run(["bash", "-o", "pipefail", "-c", command], input="",
                          text=True, capture_output=True, timeout=300)
    assert proc.returncode == 0, "Installer failed: " + proc.stderr[-550:]
    assert filecmp.cmp(binary, "/usr/local/bin/arivo", shallow=False)
    assert root("cat", "/etc/arivo/role") == role
    assert root("cat", "/etc/arivo/channel") == channel
    assert root("cmp", "-s", "/etc/arivo/release.pub", "packaging/release.pub") == ""
    assert root("systemctl", "is-active", "arivo-broker.socket") == "active"
    print("ok  public_curl_installed_exact_ci_binary", role, platform.machine())
    if role == "agent":
        assert "arivo join" in proc.stdout
        assert not Path("/etc/systemd/system/arivo.service").exists()
        print("ok  public_agent_install_awaits_invitation")
        return
    url = re.search(r"http://localhost:\d+", proc.stdout).group()
    code = re.search(r"Код владельца\s+(\S+)", proc.stdout).group(1)
    assert code not in url and "ssh -N" in proc.stdout
    with request.urlopen(url + "/", timeout=10) as response:
        assert b"/app.js" in response.read()
    panel = Panel(url)
    assert panel.send("auth/status")["activation"]
    panel.enroll(code)
    assert panel.node("overview")["host"]["cores"] > 0
    status = panel.send("panel/check-release")["release"]
    assert status["configured"] and status["available"] == status["current"]
    assert "v" + status["current"] == os.environ["GITHUB_REF_NAME"]
    print("ok  public_curl_ui_owner_activation_and_signed_updates", platform.machine())


if __name__ == "__main__":
    main()
