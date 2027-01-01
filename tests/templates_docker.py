"""Opt-in local checks for the rendered recipes. See tests/README.md.

Run only against fixtures produced from this checkout, on a disposable Docker
engine. Never use a deployment directory. No host ports are published.
"""
import argparse
from contextlib import ExitStack
from network_clients import NetworkFixture
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile
import time

PROBE = "busybox:1.37.0"
VPN = {"wg-easy", "amneziawg"}


def diagnosis(stderr):
    # Print only known engine diagnostics. Even the last raw error line can
    # contain an expanded environment value, a private path or a registry URL.
    markers = ("read-only file system", "read-only service", "cannot create config", "read-only rootfs",
               "permission denied", "operation not permitted",
               "no such file", "file exists", "not a directory", "executable file not found",
               "failed to create task", "oci runtime", "error mounting", "mount source", "failed to start",
               "no matching manifest", "pull access denied", "toomanyrequests", "unauthorized",
               "manifest unknown", "failed to resolve", "unexpected status", "timeout",
               "conflicting options", "network mode", "network namespace", "namespace of",
               "is not running", "not found", "no such container", "is unhealthy", "dependency failed",
               "address already in use", "port is already allocated", "no space left", "exit code",
               "cannot join network", "cannot share", "cannot set", "cannot start", "no such network",
               "listen tcp", "listen udp", "failed to bind", "parse error", "unknown directive",
               "failed to load", "plugin/acl", "failed to read", "no files matching")
    lower = stderr.lower()
    return ", ".join(m for m in markers if m in lower) or "unclassified engine error"


def docker(*args, cwd=None, timeout=180, stdin=None):
    # Avoid logging command arguments, keys and container output on failures.
    result = subprocess.run(["docker", *args], cwd=cwd, input=stdin, capture_output=True,
                            timeout=timeout, encoding="utf-8", errors="replace")
    if result.returncode:
        raise RuntimeError(f"docker {args[0]} failed with status {result.returncode}: {diagnosis(result.stderr)}")
    return result.stdout.strip()


def fixture_image(ref):
    # Keep the published recipe untouched. On hosted runners the shared
    # Docker Hub quota can be exhausted even after the manifest check.
    # Docker verifies the same immutable index on either download path.
    pin = re.fullmatch(r"valkey/valkey:[\w.-]+@(sha256:[0-9a-f]{64})", ref)
    if not pin or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        return ref
    image = "valkey/valkey@" + pin[1]
    try:
        docker("pull", image)
        return ref
    except RuntimeError as err:
        if "toomanyrequests" not in str(err):
            raise
    mirror = "mirror.gcr.io/" + image
    print("Docker Hub rate limit. Checking the same pinned Valkey image from mirror.gcr.io", flush=True)
    docker("pull", mirror)
    return mirror


def check_ready(compose, recipe, count):
    name = recipe["id"]
    primary = compose("ps", "--all", "--quiet", "app")
    targets = compose("ps", "--all", "--quiet").splitlines()
    assert primary in targets and len(targets) == count
    deadline = time.monotonic() + 125
    fmt = "{{.State.Status}} {{.RestartCount}} {{if .State.Health}}{{.State.Health.Status}}{{end}}"
    while time.monotonic() < deadline:
        status = docker("inspect", "-f", fmt, *targets).splitlines()
        if any(s.strip() not in ("running 0", "running 0 healthy", "running 0 starting")
               for s in status):
            raise RuntimeError(f"{name} container status {status}")
        if all("starting" not in s for s in status):
            network = compose("ps", "--all", "--quiet", "dns") if name == "adguard-home" else primary
            listeners = docker("run", "--rm", "--pull", "never", "--cap-drop", "ALL",
                               "--network", "container:" + network, "--security-opt",
                               "no-new-privileges", PROBE, "netstat", "-ln")
            expected = []
            if recipe["port"]:
                expected.append(("tcp", recipe["port"]))
            if name == "adguard-home":
                expected.extend([("tcp", 1053), ("udp", 1053), ("tcp", 5353), ("udp", 5353)])
            elif name == "outline":
                expected.append(("tcp", 9091))
            elif name != "3x-ui":  # An inbound is created later by the owner.
                expected.extend((p["protocol"], p["target"]) for p in recipe["ports"])
            if all(re.search(rf"^{proto}\w*\s+\d+\s+\d+\s+\S+:{port}\s", listeners, re.M)
                   for proto, port in expected):
                if name == "outline":
                    # The test API secret is passed only inside the container.
                    cmd = (r"""printf 'url = "https://127.0.0.1:9091/%s/access-keys"\n' "$SB_API_PREFIX" """
                           '| curl --config - -fsS --cacert /run/outline.crt --max-time 5 -X POST')
                    key = json.loads(docker("exec", primary, "sh", "-ec", cmd))
                    assert key["port"] == recipe["ports"][0]["target"]
                    assert key["accessUrl"].startswith("ss://")
                return
        time.sleep(2)
    raise RuntimeError(f"{name} readiness timeout")


def run(directory, recipe, plainstats):
    name = recipe["id"]
    print("Checking isolated Docker fixture", name, flush=True)
    project = "arivo-test-" + secrets.token_hex(8)
    model = json.loads((directory / "compose.json").read_text())
    model["networks"] = {"default": {"internal": True}}
    if name == "plainstats":
        model["services"]["app"]["image"] = plainstats
    for component, service in model["services"].items():
        assert not any(key in service for key in ("privileged", "build", "networks"))
        if name == "adguard-home" and component == "app":
            assert service["network_mode"] == "service:dns" and "ports" not in service
        else:
            assert "network_mode" not in service
        assert all(mount.split(":")[0] in model["volumes"] for mount in service.get("volumes", []))
        if name == "adguard-home" and component == "dns":
            assert service["image"].startswith("coredns/coredns:")
            assert service["cap_drop"] == ["ALL"] and service["cap_add"] == ["NET_BIND_SERVICE"]
            assert service["read_only"] and service["security_opt"] == ["no-new-privileges:true"]
        else:
            assert service.get("cap_add", []) == (["NET_ADMIN"] if name in VPN else [])
        assert service.get("devices", []) == (["/dev/net/tun:/dev/net/tun"] if name == "amneziawg" else [])
        if name in VPN | {"headscale", "adguard-home"}:
            assert "@sha256:" in service["image"]
        service.pop("ports", None)
        service["restart"] = "no"  # Catch first-boot crashes instead of retrying.
        if name == "immich" and component == "redis":
            service["image"] = fixture_image(service["image"])
    with tempfile.TemporaryDirectory(prefix="arivo-test-") as tmp, ExitStack() as stack:
        work = Path(tmp)
        network = (NetworkFixture(stack, docker, project, name, model, directory, work)
                   if name in {"headscale", "adguard-home"} else None)
        for file in ("env", "outline.key", "outline.crt"):
            if (directory / file).exists():
                shutil.copyfile(directory / file, work / file)
        (work / "compose.json").write_text(json.dumps(model))

        def compose(*args):
            try:
                return docker("compose", "--project-name", project, "--env-file", "env",
                              "-f", "compose.json", *args, cwd=work, timeout=900)
            except RuntimeError as err:
                # Only classify known diagnostics of the isolated DNS gate.
                # Neither messages nor Compose config go into the report.
                if name == "adguard-home" and args[0] == "up":
                    gate = compose("ps", "--all", "--quiet", "dns")
                    if re.fullmatch(r"[a-f0-9]{12,64}", gate):
                        state = json.loads(docker("inspect", "-f", "{{json .State}}", gate))
                        if state.get("Status") in {"created","running","paused","exited","dead","restarting"}:
                            print("DNS gate", state["Status"], int(state["ExitCode"]),
                                  diagnosis(state["Error"]), flush=True)
                        out = subprocess.run(["docker", "logs", "--tail", "10", gate],
                                             timeout=15, capture_output=True, encoding="utf-8", errors="replace")
                        print("DNS process diagnostics", diagnosis(out.stdout + out.stderr), flush=True)
                raise RuntimeError(f"{name} · compose {args[0]} · {err}") from err

        try:
            if network:
                network.prepare(compose)
            compose("up", "--detach", "--no-build", "--pull", "never" if name == "plainstats" else "missing")
            check_ready(compose, recipe, len(model["services"]))
            if network:
                network.verify(compose, second=False)
            # Stop cleanly, seed a unique marker in each local volume, then
            # recreate the stack without deleting persistent storage.
            compose("down", "--timeout", "25")
            marker = secrets.token_hex(18)
            volumes = []
            for key in model.get("volumes", {}):
                if not re.fullmatch(r"[a-z0-9_-]+", key):
                    raise ValueError("Invalid fixture volume")
                volume = f"{project}_{key}"
                info = json.loads(docker("volume", "inspect", volume))[0]
                assert info["Driver"] == "local" and not info.get("Options")
                assert info["Labels"]["com.docker.compose.project"] == project
                volumes.append(volume)
                docker("run", "--rm", "--network", "none", "--cap-drop", "ALL",
                       "--cap-add", "DAC_OVERRIDE", "-v", volume + ":/data", PROBE,
                       "sh", "-ec", 'echo "$1" > /data/.arivo-test', "check", marker)
            compose("up", "--detach", "--no-build", "--pull", "never")
            check_ready(compose, recipe, len(model["services"]))
            if network:
                network.verify(compose, second=True)
            for volume in volumes:
                saved = docker("run", "--rm", "--network", "none", "--cap-drop", "ALL",
                               "--cap-add", "DAC_OVERRIDE", "-v", volume + ":/data:ro", PROBE,
                               "cat", "/data/.arivo-test")
                if saved != marker:
                    raise RuntimeError("Stored data not preserved after container recreation")
            print("ok ", name, "installation, readiness, recreation, verified volumes", len(volumes), flush=True)
        finally:
            compose("down", "--volumes", "--timeout", "6")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("names", nargs="+", help="explicit template ids")
    parser.add_argument("--vpn", action="store_true", help="allow NET_ADMIN and the TUN device for VPN recipes")
    parser.add_argument("--plainstats-image", help="local image built from the pinned Plainstats commit")
    args = parser.parse_args()
    records = json.loads((args.fixtures / "catalog.json").read_text(encoding="utf-8"))
    catalog = {row["id"]: row for row in records}
    instance, = (args.fixtures / "instances").glob("arivo-*")
    for template in args.names:
        if template not in catalog or not re.fullmatch("[a-z0-9-]+", template):
            parser.error("unknown template")
        if template in VPN and not args.vpn:
            parser.error("explicit --vpn required")
        if template == "plainstats" and not args.plainstats_image:
            parser.error("provide --plainstats-image for a local build")
    if not docker("image", "ls", "-q", PROBE):
        docker("pull", PROBE)
    for template in args.names:
        run(instance / template, catalog[template], args.plainstats_image)
