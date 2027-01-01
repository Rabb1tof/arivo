"""Check the signed interactive installer on a fresh, offline Arivo lab VM."""

import json
import os
import pwd
import select
import shlex
import socket
import subprocess
import sys
import time
from pathlib import Path

from ci_timing import measure
from http_smoke import Panel
from lab_services import owner_code, require_guest

INSTALL = "./channel/install.sh"
UNINSTALL = "./channel/uninstall.sh"
PROMPT = (
    b"Enable the read-only Traefik Dashboard through Arivo on this server? "
    b"Only users with proxy access can view it. [y/N] "
)
TOOLS = b"Install the core tools together? [y/N] "
STAGE = "offline guest check"


def admin(*args, timeout=15):
    return subprocess.run(
        ["sudo", "-n", *args],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=True,
    ).stdout.strip()


def clean_guest():
    require_guest()
    if (
        not __debug__
        or os.environ.get("ARIVO_LAB_VM") != "yes"
        or not socket.gethostname().startswith("arivo-lab-")
        or os.getuid() != os.geteuid()
        or pwd.getpwuid(os.getuid()).pw_name != "runner"
    ):
        raise SystemExit("Requires an unprivileged runner on a fresh offline lab VM")
    for family in ("-4", "-6"):
        routes = json.loads(admin("ip", "-j", family, "route", "show", "table", "all"))
        assert not any(
            r.get("dst") == "default" or "gateway" in r or "nexthops" in r
            for r in routes
            if r.get("type", "unicast") == "unicast"
        )
    for path in (
        "/etc/arivo",
        "/usr/local/bin/arivo",
        "/var/lib/arivo",
        "/var/lib/arivo-executor",
        "/run/arivo-executor.sock",
    ):
        assert not os.path.lexists(path)
    for unit in (
        "arivo.service",
        "arivo-agent.service",
        "arivo-broker.socket",
        "arivo-broker@.service",
        "arivo-traefik.service",
        "arivo-caddy.service",
    ):
        assert not os.path.lexists(Path("/etc/systemd/system") / unit)
    assert not any(user.pw_name == "arivo" for user in pwd.getpwall())
    assert not admin("ss", "-H", "-ltn", "sport", "=", ":8731")
    for path in (Path(INSTALL), Path(UNINSTALL)):
        assert path.is_file() and not path.is_symlink()
        assert '\npayload="file:///' in path.read_text(encoding="utf-8")


def interactive(engine, answer):
    # The signed bootstrap reopens /dev/tty. script provides a controlling
    # terminal and writes no transcript. Respond only to recognized prompts
    # so a missing Dashboard question cannot accidentally install packages.
    command = shlex.join(
        [
            "sh",
            INSTALL,
            "panel",
            "--native",
            "--local",
            "--profile",
            "all",
            "--proxy",
            engine,
            "--language",
            "en",
        ]
    )
    args = ["sudo", "-n", "timeout", "-k", "10", "120", "script", "-qefc", command, "/dev/null"]
    output = bytearray()
    prompted = tools = False
    with subprocess.Popen(
        args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0
    ) as child:
        deadline = time.monotonic() + 135
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
                raise TimeoutError
            chunk = child.stdout.read(8192)
            if not chunk:
                break
            output.extend(chunk)
            assert len(output) <= 512 * 1024
            if not prompted and PROMPT in output:
                prompted = True
                child.stdin.write(b"yes\n" if answer == "yes" else b"\n")
            if not tools and TOOLS in output:
                tools = True
                child.stdin.write(b"n\n")
        assert child.wait(timeout=10) == 0
    expected = int(answer is not None)
    assert output.count(PROMPT) == expected
    assert output.count(b"Traefik Dashboard") == expected
    assert prompted == bool(expected)
    return output.decode("utf-8").replace("\r", "")


def check(panel, engine, enabled):
    assert admin("cat", "/etc/arivo/panel-mode") == "native"
    assert admin("cat", "/var/lib/arivo-executor/gateway") == engine
    proxy = panel.node("proxy")
    assert proxy["engine"] == engine and proxy["dashboard"] is enabled
    assert proxy["running"] is False
    if engine == "traefik":
        assert panel.node("traefik-routes")["dashboard"] is enabled
        if enabled:
            flag = "/var/lib/arivo-executor/traefik-dashboard"
            assert admin("cat", flag) == "1"
            assert admin("stat", "-c", "%u:%a", flag) == "0:600"
    else:
        admin("test", "!", "-e", "/var/lib/arivo-executor/traefik-dashboard")


def scenario(engine, answer):
    global STAGE
    clean_guest()
    enabled = answer == "yes"
    try:
        STAGE = engine + " interactive installation"
        output = interactive(engine, answer)
        STAGE = engine + " initial settings"
        panel = Panel("http://127.0.0.1:8731")
        panel.enroll(owner_code(output))
        check(panel, engine, enabled)
        if engine == "traefik":
            STAGE = "Traefik reinstall"
            interactive(engine, None)
            check(panel, engine, enabled)
    finally:
        previous = STAGE
        STAGE = engine + " signed cleanup"
        admin("sh", UNINSTALL, "--yes", "--language", "en", timeout=150)
        clean_guest()
        STAGE = previous
    if engine == "traefik":
        choice = "yes enables Dashboard" if enabled else "Enter leaves Dashboard off"
        print(f"ok  Traefik {choice} and reinstall preserves the choice without asking", flush=True)
    else:
        print(f"ok  {engine} installation skips the Dashboard prompt", flush=True)


def main():
    assert len(sys.argv) == 1
    os.umask(0o077)
    os.environ["NO_PROXY"] = os.environ["no_proxy"] = "*"
    with measure("dashboard_install"):
        for engine, answer in (("traefik", ""), ("traefik", "yes"), ("caddy", None), ("none", None)):
            scenario(engine, answer)


if __name__ == "__main__":
    try:
        main()
    except (AssertionError, KeyError, TypeError, ValueError, OSError, subprocess.SubprocessError):
        # Installer output includes a one-time owner code. Never log the
        # terminal, API bodies or an exception that may contain either.
        raise SystemExit("Dashboard installer lab failed during " + STAGE) from None
