"""Run the signed static panel inside Docker on a disposable Linux host."""
import json
import os
import re
import secrets
import subprocess
import sys
import time
from pathlib import Path
from urllib import request, error

from http_smoke import Panel
from lab_deploy import COMPOSE, place
from lab_domains import free_port, fetch_ip
from lab_access import request as site_request
from lab_services import owner_code, require_guest, root, mutate, snapshot_log, stoppable


def run(script):
    require_guest()
    assert not Path("/etc/arivo").exists()
    script = Path(script).resolve()
    assert script.name == "install.sh"
    assert re.fullmatch(r"[a-zA-Z0-9_./-]+", str(script))
    image = "arivo-test:local"
    name = "arivo-panel"
    # A name alone must never authorise taking over another running container.
    foreign = root("docker", "run", "--name", name, "-d", image, "/bin/busybox", "sleep", "1800")
    try:
        conflict = subprocess.run(["sudo", "-n", "sh", script, "--docker", "--local"],
                                  capture_output=True, text=True, timeout=100)
        assert conflict.returncode and not Path("/etc/arivo").exists()
        assert "arivo-panel" in conflict.stderr and "is taken" in conflict.stderr
        assert root("docker", "inspect", "-f", "{{.Id}}", name) == foreign
        print("ok  container_installer_refuses_foreign_panel_name")
    finally:
        root("docker", "rm", "-f", foreign)
    cmd = f"curl -fsSL {script.as_uri()} | sh -s -- --language de"
    result = subprocess.run(["script", "-qec", cmd, "/dev/null"], input="invalid\n2\n1\n2\na\n\n\n",
                            capture_output=True, text=True, timeout=120)
    assert result.returncode == 0, "Interactive Docker installation failed"
    assert "Installationsmodus" in result.stdout and "Oberfläche in Docker" in result.stdout
    assert root("cat", "/etc/arivo/panel-mode") == "docker"
    assert "ARIVO_LAN=" not in root("cat", "/etc/arivo/panel.env")
    code = owner_code(result.stdout)
    origin = re.search(r"http://localhost:\d+", result.stdout).group().replace("localhost", "127.0.0.1")
    panel = Panel(origin)
    begin = panel.send("auth/begin", {"name": "owner", "code": code})
    password = secrets.token_hex(18)
    panel.token = panel.send("auth/activate", {"ticket": begin["ticket"], "method": "password",
                                               "password": password})["token"]

    def login():
        panel.token = None
        panel.token = panel.send("auth/login", {"name": "owner", "password": password})["token"]

    def inspect():
        item = json.loads(root("docker", "inspect", name))[0]
        assert item["State"]["Running"] and item["Config"]["User"].split(":")[0] == root("id", "-u", "arivo")
        assert item["HostConfig"]["ReadonlyRootfs"] and not item["HostConfig"]["Privileged"]
        mounts = {e["Destination"]: e["RW"] for e in item["Mounts"]}
        assert not any("docker.sock" in e["Source"] or e["Source"] == "/" for e in item["Mounts"])
        assert not mounts["/arivo"] and not mounts["/run/arivo-executor.sock"] and mounts["/var/lib/arivo"]
        assert panel.node("usage")["broker"]
        services = panel.node("services", {"refresh": True})
        assert any(s["id"] == "systemd:arivo.service" for s in services["items"])
        assert any(s["id"] == "docker:arivo-panel" and not s["manageable"] for s in services["items"])
        assert panel.node("overview")["host"]["name"] == os.uname().nodename
        return item["Id"]

    initial = inspect()
    assert "arivo" in snapshot_log(panel, "panel:arivo").lower()
    assert snapshot_log(panel, "server:journal")
    print("ok  docker_panel_log_download_uses_host_journal")
    root("sh", str(script), "--local")
    assert inspect() == initial
    print("ok  docker_panel_runs_unprivileged_without_engine_socket_and_preserves_session")
    source = "check-worker"
    place(source, "#!/bin/sh\nexec /bin/sleep 1200\n")
    place("check-app.yaml", COMPOSE)
    common = {"project": "hostapps"}
    systemd = mutate(panel, "deploy", config=common | dict(method="systemd", instance="worker", source=source))
    direct = mutate(panel, "deploy", config=common | dict(method="docker", instance="demo", source=image,
                                                          start=stoppable("/bin/busybox sleep 3600")))
    bundle = mutate(panel, "deploy", config=common | dict(method="compose", instance="prod", source="check-app.yaml",
                                                         port=8900, service="web", health="/ready", publish=free_port()))
    assert fetch_ip(bundle, "/ready") == "ok"

    def pids():
        names = direct["runtime"]["targets"] + bundle["runtime"]["targets"]
        result = [root("docker", "inspect", "-f", "{{.State.Pid}}", target.split(":")[1]) for target in names]
        unit = systemd["runtime"]["targets"][0].split(":")[1]
        result.append(root("systemctl", "show", unit, "-p", "MainPID", "--value"))
        assert len(result) == 4 and all(int(pid) > 0 for pid in result)
        return result

    running = pids()
    names = ["hostapps.arivo.test", "alias.hostapps.arivo.test"]
    bundle = mutate(panel, "bind-domains", id=bundle["id"], domains=names)
    for host in names:
        assert site_request(host, "/ready").strip() == b"ok"
        assert mutate(panel, "domain-check", domain=host)["local"]
    assert fetch_ip(bundle, "/ready") == "ok" and pids() == running
    print("ok  docker_panel_checks_two_https_names_and_preserves_ip_listener")
    root("systemctl", "restart", "arivo.service")
    for _ in range(60):
        try:
            if request.urlopen(origin + "/healthz", timeout=1).status == 200:
                break
        except error.URLError:
            pass
        time.sleep(.25)
    login()
    assert inspect() != initial and pids() == running
    assert len(panel.node("projects")) == 3 and fetch_ip(bundle, "/ready") == "ok"
    print("ok  docker_panel_deploys_systemd_docker_and_compose_on_host_across_recreation")
    root("sh", str(script), "--native", "--local")
    assert root("cat", "/etc/arivo/panel-mode") == "native"
    assert not root("docker", "ps", "-aq", "--filter", "name=^/arivo-panel$")
    assert not root("docker", "image", "ls", "-q", "--filter", "label=io.arivo.panel.owner")
    login()
    assert len(panel.node("projects")) == 3 and pids() == running
    root("sh", str(script), "panel", "--docker", "--local")
    login()
    assert inspect() != initial and pids() == running
    assert all(site_request(host, "/ready").strip() == b"ok" for host in names)
    print("ok  native_docker_roundtrip_keeps_credentials_workloads_and_routes")
    root("arivo", "uninstall", "--keep-apps", "--yes")
    assert pids() == running and fetch_ip(bundle, "/ready") == "ok"
    assert not root("docker", "ps", "-aq", "--filter", "name=^/arivo-panel$")
    assert not root("docker", "image", "ls", "-q", "--filter", "label=io.arivo.panel.owner")
    root("sh", str(script.with_name("uninstall.sh")), "--yes")
    assert not root("docker", "ps", "-aq", "--filter", "label=io.arivo.instance")
    assert root("docker", "info", "--format", "{{.ServerVersion}}")
    print("ok  removing_container_panel_keeps_apps_then_cleans_owned_resources_only")


if __name__ == "__main__":
    run(sys.argv[1])
