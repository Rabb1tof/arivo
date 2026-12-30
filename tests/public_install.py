"""Install, verify and remove the public release on a fresh hosted runner."""

import filecmp
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import time
import uuid
from pathlib import Path
from urllib import request

from http_smoke import Panel
from lab_services import BASIC, require_guest, root


def check_download(url, expected):
    assert re.fullmatch(r"[a-f0-9]{64}", expected)
    # Allow for propagation on GitHub's CDN. Refuse an older "latest" link.
    for _ in range(16):
        probe = subprocess.run(
            [
                "curl",
                "-qfsSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-time",
                "25",
                "--max-filesize",
                "622592",
                url,
            ],
            capture_output=True,
            check=False,
        )
        if probe.returncode == 0 and hashlib.sha256(probe.stdout).hexdigest() == expected:
            return probe.stdout
        time.sleep(4)
    else:
        raise AssertionError("The published installer did not match the release job")


def documented(command, channel):
    stable = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/releases/latest/download"
    return command in Path("README.md").read_text().replace(stable, channel)


def uninstall(channel, role):
    url = channel + "/uninstall.sh"
    check_download(url, os.environ["UNINSTALL_HASH"])
    command = f"curl -fsSL {url} | sh -s -- "
    assert documented(command + "--dry-run", channel)
    for flag in ["--dry-run", "--yes"]:
        proc = subprocess.run(
            ["bash", "-o", "pipefail", "-c", command + flag],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=False,
            timeout=300,
        )
        assert proc.returncode == 0, "Signed uninstallation failed at " + flag
        if flag == "--dry-run":
            assert root("cat", "/etc/arivo/role") == ("agent" if role == "agent" else "panel")
            assert root("systemctl", "is-active", "arivo-broker.socket") == "active"
    for path in [
        "/etc/arivo",
        "/usr/local/bin/arivo",
        "/var/lib/arivo",
        "/var/lib/arivo-executor",
        "/etc/systemd/system/arivo-broker.socket",
        "/etc/systemd/system/arivo.service",
        "/etc/systemd/system/arivo-agent.service",
    ]:
        assert not Path(path).exists(), path
    print("ok  public_curl_preview_and_uninstall", role, platform.machine())


def main():
    require_guest()
    assert os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    assert not Path("/etc/arivo").exists()
    binary, expected, role = sys.argv[1:4]
    assert role in ("panel", "agent", "docker")
    repo = os.environ["GITHUB_REPOSITORY"]
    assert re.fullmatch(r"[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+", repo)
    tag = os.environ["GITHUB_REF_NAME"]
    assert re.fullmatch(r"v\d+\.\d+\.\d+(-[A-Za-z0-9.-]+)?", tag)
    channel = (f"https://github.com/{repo}/releases/download/{tag}" if "-" in tag
               else f"https://github.com/{repo}/releases/latest/download")
    url = channel + "/install.sh"
    check_download(url, expected)
    command = f"curl -fsSL {url} | sh" + {"panel": "", "agent": " -s -- agent",
                                        "docker": " -s -- --docker"}[role]
    assert documented(command, channel)
    # The setup code belongs to this disposable machine. Never put it in job logs.
    proc = subprocess.run(
        ["bash", "-o", "pipefail", "-c", command],
        input="",
        text=True,
        capture_output=True,
        check=False,
        timeout=300,
    )
    assert proc.returncode == 0, "Installer failed: " + proc.stderr[-550:]
    assert filecmp.cmp(binary, "/usr/local/bin/arivo", shallow=False)
    assert root("cat", "/etc/arivo/role") == ("agent" if role == "agent" else "panel")
    if role == "docker":
        assert root("cat", "/etc/arivo/panel-mode") == "docker"
        assert root("docker", "exec", "arivo-panel", "/arivo", "--version") == root("arivo", "--version")
        print("ok  public_docker_panel_runs_signed_binary", platform.machine())
    assert root("cat", "/etc/arivo/channel") == channel
    assert root("cmp", "-s", "/etc/arivo/release.pub", "packaging/release.pub") == ""
    assert root("systemctl", "is-active", "arivo-broker.socket") == "active"
    print("ok  public_curl_installed_exact_ci_binary", role, platform.machine())
    grants = set(json.loads(root("cat", "/etc/arivo/permissions.json"))["enabled"])
    if role == "agent":
        assert not grants
        assert "arivo join" in proc.stdout
        assert not Path("/etc/systemd/system/arivo.service").exists()
        print("ok  public_agent_install_awaits_invitation")
        uninstall(channel, role)
        return
    url = re.search(r"http://localhost:\d+", proc.stdout).group()
    code = re.search(r"Код владельца\s+(\S+)", proc.stdout).group(1)
    assert code not in url and "ssh -N" in proc.stdout
    with request.urlopen(url + "/", timeout=10) as response:
        assert b"/app.js" in response.read()
    panel = Panel(url)
    assert panel.send("auth/status")["activation"]
    panel.enroll(code)
    assert grants == BASIC and set(panel.node("server-permissions")["enabled"]) == BASIC
    print("ok  public_panel_starts_with_exact_basic_permissions")
    root("arivo","settings","--profile","all")
    assert "clients" in panel.node("server-permissions")["enabled"]
    signed = json.loads(check_download(channel + "/arivo-catalog.json", os.environ["CATALOG_HASH"]))
    before = panel.node("projects")
    check = panel.node("catalog-check", {"package": signed, "request_id": str(uuid.uuid4())})
    assert check["available"] and check["label"] == tag
    candidate = panel.node("catalog-status")["available"]
    assert candidate["count"] >= 22
    assert panel.node("catalog-apply", {"hash": candidate["hash"], "request_id": str(uuid.uuid4())})["applied"]
    for old in json.loads(signed["payload"])["entries"]:
        assert json.loads(old["payload"])["id"] not in {"headscale", "adguard-home"}
    signed = json.loads(check_download(channel + "/arivo-catalog-network.json", os.environ["CATALOG_NETWORK_HASH"]))
    richer = panel.node("catalog-check", {"package": signed, "request_id": str(uuid.uuid4())})
    assert richer["available"] and richer["label"] == tag
    extended = panel.node("catalog-status")["available"]
    assert extended["count"] == candidate["count"] + 2 and extended["revision"] > candidate["revision"]
    assert panel.node("catalog-apply", {"hash": extended["hash"], "request_id": str(uuid.uuid4())})["applied"]
    updated = {r["id"] for r in panel.node("templates") if r.get("catalog") == tag}
    assert {"headscale", "adguard-home"} <= updated
    signed["payload"] += " "
    panel.node("catalog-check", {"package": signed, "request_id": str(uuid.uuid4())}, 400)
    assert panel.node("catalog-status")["active"]["label"] == tag
    assert any(t.get("catalog") == tag for t in panel.node("templates"))
    assert panel.node("projects") == before
    print("ok  public_catalog_independent_activation_and_tamper_rejection", platform.machine())
    access = panel.send("panel/access")
    if access["lan"]:
        assert "https://" + access["lan"]["address"] in proc.stdout
        assert access["lan"]["fingerprint"] in proc.stdout
        print("ok  public_private_link_and_fingerprint", platform.machine())
    assert panel.node("overview")["host"]["cores"] > 0
    if role == "docker":
        assert panel.node("usage")["broker"]
        rows = panel.node("services", {"refresh":True})["items"]
        assert any(row["id"] == "systemd:arivo.service" for row in rows)
        assert any(row["id"] == "docker:arivo-panel" for row in rows)
        print("ok  public_docker_panel_uses_host_executor")
    status = panel.send("panel/check-release")["release"]
    assert status["configured"] and status["available"] == status["current"]
    assert "v" + status["current"] == os.environ["GITHUB_REF_NAME"]
    assert status["official"] and status["prerelease_supported"] and status["track"]=="installed"
    assert status["prerelease"] == status["available_prerelease"] == ("-" in status["current"].split("+")[0])
    if status["prerelease"]:
        assert status["pinned"]
        assert panel.send("panel/release-track",{"track":"stable"})["release"]["available"] is None
        assert panel.send("panel/release-track",{"track":"prerelease"})["release"]["available"] is None
        assert panel.send("panel/release-track",{"track":"installed"})["release"]["available"]==status["current"]
    print("ok  public_curl_ui_owner_activation_and_signed_updates", platform.machine())
    uninstall(channel, role)


if __name__ == "__main__":
    main()
