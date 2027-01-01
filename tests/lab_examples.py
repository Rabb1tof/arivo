"""Two real Compose deployments from disposable HTTPS Git origins."""

import argparse
import json
import os
import secrets
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import uuid
from http.client import HTTPSConnection
from http.server import ThreadingHTTPServer
from pathlib import Path

from ci_timing import measure
from lab_git import GitEndpoint, run
from lab_domains import assert_closed, fetch_ip, free_port
from lab_proxy_wire import eventually
from lab_services import connect, mutate, require_guest, root
from lab_deploy import build_command, hold_build

SINGLE = """services:
  collector:
    build: .
    init: true
    environment:
      SAMPLE_NAME: ${SAMPLE_NAME:-demo}
      SAMPLE_PASSWORD: ${SAMPLE_PASSWORD:?required}
    volumes: [store:/data]
    expose: [8080]
    read_only: true
    cap_drop: [ALL]
    security_opt: ['no-new-privileges:true']
    stop_grace_period: 1s
volumes:
  store:
"""
MULTI = """services:
  db:
    image: arivo-test:local
    init: true
    environment:
      DB: ${POSTGRES_DB}
      PASSWORD: ${POSTGRES_PASSWORD}
    command: ['/bin/busybox','sleep','1500']
    stop_grace_period: 1s
  api:
    image: arivo-test:${IMAGE_TAG:-local}
    init: true
    pull_policy: never
    environment:
      ASPNETCORE_URLS: http://+:5000
      Public: ${PUBLIC_URL}
      Signing: ${JWT_SECRET}
    command: ['/bin/sh','-ec','/bin/busybox mkdir -p /tmp/api /tmp/hubs; echo upstream >/tmp/api/status; echo chat >/tmp/hubs/ping; exec /bin/busybox httpd -f -p 5000 -h /tmp']
    depends_on: [db]
    stop_grace_period: 1s
  frontend:
    image: arivo-test:local
    init: true
    depends_on: [api]
    expose: ['80']
    environment: {PUBLIC_LABEL: frontend}
    command: ['/bin/sh','-ec','/bin/busybox mkdir -p /tmp; echo frontend >/tmp/index.html; echo exact >/tmp/apix; exec /bin/busybox httpd -f -p 80 -h /tmp']
    stop_grace_period: 1s
"""


def repo(folder, files):
    folder.mkdir()
    run(folder, "git", "init", "-b", "main")
    run(folder, "git", "config", "user.email", "sample@example.invalid")
    run(folder, "git", "config", "user.name", "Sample")
    for name, data in files.items():
        dest = folder / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(data)
    run(folder, "git", "add", "-f", ".")
    run(folder, "git", "commit", "-m", "fixture")


def connect_gateway(host, context):
    # Reload returns before Caddy has issued the internal certificate for a
    # fresh .test name. Retry that handshake only, never verification errors.
    address = ("127.0.0.1", int(os.environ.get("TEST_HTTPS", "443")))
    deadline = time.monotonic() + 10
    while True:
        try:
            with socket.create_connection(address, timeout=3) as sock:
                return context.wrap_socket(sock, server_hostname=host)
        except (ConnectionRefusedError, ssl.SSLError) as exc:
            if isinstance(exc, ssl.SSLError) and exc.reason != "TLSV1_ALERT_INTERNAL_ERROR":
                raise
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.25)


def domain_get(host, path):
    ca = root("cat", "/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local/root.crt")
    context = ssl.create_default_context(cadata=ca)
    connection = HTTPSConnection(host, context=context)
    connection.sock = connect_gateway(host, context)
    try:
        connection.request("GET", path)
        response = connection.getresponse()
        assert response.status == 200, (path, response.status)
        return response.read().decode().strip()
    finally:
        connection.close()


def rotate_addresses(item, domain):
    """Force an IP change without recreating the app. A new process must repair both routes."""
    services = [s.split(":", 1)[1] for s in item["runtime"]["targets"] if "-db-" not in s]
    original = root("docker", "inspect", "-f",
                    "{{range $n, $_ := .NetworkSettings.Networks}}{{$n}}{{end}}", services[0])
    assert original.startswith("arivo-") and len(services) == 2
    before = [root("docker", "inspect", "-f", "{{.State.Pid}}", s) for s in services]

    def restart_and_check(previous):
        root("systemctl", "restart", "arivo")

        def routes_ready():
            assert fetch_ip(item, "/") == "frontend"
            assert fetch_ip(item, "/api/status") == "upstream"
            assert domain_get(domain, "/") == "frontend"
            assert domain_get(domain, "/hubs/ping") == "chat"

        eventually(routes_ready)
        panel = connect()

        def addresses_saved():
            current = next(d for d in panel.node("projects") if d["id"] == item["id"])
            for key in ("endpoint", "path_targets"):
                assert current["runtime"][key] != previous["runtime"][key]
            return current

        current = eventually(addresses_saved)
        assert current["runtime"]["release"] == item["runtime"]["release"]
        assert [root("docker", "inspect", "-f", "{{.State.Pid}}", s) for s in services] == before
        return panel, current

    network = "move-" + uuid.uuid4().hex[:8]
    attached, moved = [], []
    root("docker", "network", "create", network)
    try:
        for service in services:
            root("docker", "network", "connect", network, service)
            attached.append(service)
            root("docker", "network", "disconnect", original, service)
            moved.append(service)
        _, moved_item = restart_and_check(item)
    finally:
        for service in moved:
            root("docker", "network", "connect", original, service)
        for service in attached:
            root("docker", "network", "disconnect", network, service)
        root("docker", "network", "rm", network)
    # Moving the containers back invalidates both routes again. Finish that
    # reconciliation before the next lifecycle operation takes deployment.lock.
    panel, _ = restart_and_check(moved_item)
    print("ok  restart_repairs_stale_frontend_and_api_addresses_without_redeployment")
    return panel


def lifecycle(p, base):
    project = "detect" + uuid.uuid4().hex[:6]
    common = {"repo": base + "/collector.git", "branch": "main"}
    detection = mutate(p, "detect", **common)
    assert detection["recommended"] == "compose.yaml"
    hints = detection["compose"]["compose.yaml"]
    assert hints["services"] == {"collector": [8080]} and hints["primary"] == "collector"
    config = dict(
        **common,
        project=project,
        instance="prod",
        method="compose",
        source="compose.yaml",
        port=8080,
    )
    preview = mutate(p, "preview", config=config)
    assert preview["missing"] == ["SAMPLE_PASSWORD"] and preview["service"] == "collector"
    mutate(p, "deploy", config=config, preview=preview["hash"], expected=400)
    assert not any(row["project"] == project for row in p.node("projects"))
    secret = "test $value #1 " + secrets.token_hex(10)
    single = mutate(
        p, "deploy", config=config | {"env": {"SAMPLE_PASSWORD": secret, "SAMPLE_NAME": "old",
                                            "COMMENT": "preserve", "DROP_ME": "obsolete"}},
        preview=preview["hash"]
    )
    assert single["service"] == "collector"
    target = single["runtime"]["targets"][0].split(":")[1]
    assert root("docker", "inspect", "-f", "{{.HostConfig.ReadonlyRootfs}}", target) == "true"
    assert "ALL" in root("docker", "inspect", "-f", "{{.HostConfig.CapDrop}}", target)
    assert "no-new-privileges" in root(
        "docker", "inspect", "-f", "{{.HostConfig.SecurityOpt}}", target
    )
    env = json.loads(root("docker", "inspect", "-f", "{{json .Config.Env}}", target))
    assert "SAMPLE_PASSWORD=" + secret in env
    root("docker", "exec", target, "/bin/sh", "-ec", "echo persistent >/data/demo")
    exposed = mutate(p, "bind-domains", id=single["id"], publish=free_port())
    assert fetch_ip(exposed, "/demo") == "persistent"
    missing = mutate(p, "preview", config=config, edit=True, merge_env=True,
                     remove_env=["SAMPLE_PASSWORD"])
    assert missing["missing"] == ["SAMPLE_PASSWORD"]
    replacement = "new $value = #2 " + secrets.token_hex(8)
    edit = dict(edit=True, merge_env=True, remove_env=["DROP_ME"],
                config=config | {"env": {"SAMPLE_PASSWORD": replacement, "ADDED": "yes"}})
    checked = mutate(p, "preview", **edit)
    assert not checked["missing"]
    again = mutate(p, "deploy", **edit, preview=checked["hash"])
    assert again["publish"] == exposed["publish"] and fetch_ip(again, "/demo") == "persistent"
    assert set(again["variables"]) == {"SAMPLE_PASSWORD", "SAMPLE_NAME", "COMMENT", "ADDED"}
    env = json.loads(root("docker", "inspect", "-f", "{{json .Config.Env}}", target))
    assert "SAMPLE_PASSWORD=" + replacement in env and "SAMPLE_NAME=old" in env
    assert "COMMENT=preserve" in env and "ADDED=yes" in env
    assert not any(v.startswith("DROP_ME=") or secret in v for v in env)
    assert replacement not in json.dumps([checked, again, p.node("projects"), p.node("events")])
    print("ok  partial_env_edit_updates_container_preserves_other_keys_and_hides_secrets")
    assert again["runtime"]["previous"] == single["runtime"]["release"]
    assert root("docker", "exec", target, "/bin/busybox", "cat", "/data/demo") == "persistent"
    assert secret not in json.dumps([detection, preview, single, again, p.node("events")])
    mutate(p, "lifecycle", id=single["id"], action="stop")
    assert_closed(exposed["publish"])
    restored = mutate(p, "lifecycle", id=single["id"], action="start")
    assert fetch_ip(restored, "/demo") == "persistent"
    mutate(p, "bind-domains", id=single["id"], publish=0)
    rolled_back = mutate(p, "lifecycle", id=single["id"], action="rollback")
    assert rolled_back["publish"] == 0
    assert_closed(exposed["publish"])
    mutate(p, "lifecycle", id=single["id"], action="stop")
    print("ok  compose_stop_start_and_rollback_respect_closed_ports")
    print("ok  single_compose_detect_password_hardening_and_persistence")

    common = {"repo": base + "/portal.git", "branch": "main"}
    detected = mutate(p, "detect", **common)
    source = detected["recommended"]
    assert source == "docker-compose.registry.yml"
    plan = detected["compose"][source]
    assert plan["services"]["api"] == [5000] and plan["services"]["frontend"] == [80]
    assert plan["primary"] == "frontend"
    assert {r["prefix"] for r in plan["paths"]} == {"/api", "/hubs"}
    assert plan["defaults"] == {"POSTGRES_DB": "demo"}
    assert "hidden-sample" not in json.dumps(detected)
    domain = project + ".test"
    options = dict(
        **common,
        project=project,
        instance="bundle",
        method="compose",
        source=source,
        port=80,
        service=plan["primary"],
        paths=plan["paths"],
        domains=[domain],
        publish=free_port(),
    )
    preview = mutate(p, "preview", config=options)
    assert set(preview["missing"]) == {"POSTGRES_PASSWORD", "JWT_SECRET"}
    values = {
        "POSTGRES_PASSWORD": secret,
        "JWT_SECRET": secrets.token_hex(32),
        "POSTGRES_DB": "demo",
        "PUBLIC_URL": "https://" + domain,
    }
    item = mutate(p, "deploy", config=options | {"env": values}, preview=preview["hash"])
    assert len(item["runtime"]["targets"]) == 3
    for target in item["runtime"]["targets"]:
        name = target.split(":")[1]
        assert root("docker", "inspect", "-f", "{{len .HostConfig.PortBindings}}", name) == "0"
        env = json.loads(root("docker", "inspect", "-f", "{{json .Config.Env}}", name))
        if "-frontend-" in name:
            assert "PUBLIC_LABEL=frontend" in env
            assert not any(secret in v or values["JWT_SECRET"] in v for v in env)
        if "-db-" in name:
            assert "PASSWORD=" + secret in env
    assert "-frontend-" in item["runtime"]["primary"]
    for path, want in (("/", "frontend"), ("/api/status?from=ip", "upstream"),
                       ("/hubs/ping", "chat"), ("/apix", "exact")):
        assert fetch_ip(item, path) == want
    assert all(not d["host"].startswith(":") for d in p.node("domains"))
    print("ok  compose_ip_and_port_route_site_api_and_exact_prefixes")
    assert domain_get(domain, "/") == "frontend"
    assert domain_get(domain, "/api/status?from=main") == "upstream"
    assert domain_get(domain, "/hubs/ping") == "chat"
    assert domain_get(domain, "/apix") == "exact"
    assert secret not in json.dumps([item, p.node("domains"), p.node("events")])
    p = rotate_addresses(item, domain)
    mutate(p, "lifecycle", id=item["id"], action="stop")
    assert_closed(item["publish"])
    assert not next(r for r in p.node("domains") if r["host"] == domain)["enabled"]
    mutate(p, "lifecycle", id=item["id"], action="remove")
    assert not any(r for r in p.node("domains") if r["host"] == domain)
    print("ok  registry_stack_routes_frontend_and_api_without_database_exposure")


def run_scenarios(panel, url, mode):
    if mode in ("all", "compose"):
        with measure("git_compose"):
            lifecycle(panel, url)
    if mode == "browser" or (mode == "all" and os.environ.get("ARIVO_INSTALLED_UI") == "yes"):
        with hold_build() as marker, measure("playwright"):
            subprocess.run(
                ["node", "tests/installed_browser.cjs"],
                env=os.environ | {"ARIVO_EXAMPLES": url, "ARIVO_TEST_PORT": str(free_port()),
                                  "ARIVO_BUILD_COMMAND": build_command(marker),
                                  "ARIVO_BUILD_HOLD": str(marker)},
                check=True,
                timeout=360,
            )


def main(mode="all"):
    require_guest()
    panel = connect()
    with tempfile.TemporaryDirectory() as loc:
        base = Path(loc)
        repo(
            base / "collector.git",
            {
                "compose.yaml": SINGLE,
                "compose.port.yaml": "services: {collector: {ports: ['9000:8080']}}",
                "Dockerfile": 'FROM arivo-test:local\nCMD ["/bin/sh", "-ec", "echo collector-ready >/data/index.html; exec /bin/busybox httpd -f -p 8080 -h /data"]\n',
            },
        )
        repo(
            base / "portal.git",
            {
                "docker-compose.yml": "services: {db: {image: postgres:16, env_file: .env}}",
                "docker-compose.local.yml": "services: {frontend: {ports: ['3000:80']}}",
                "docker-compose.prod.yml": "services: {proxy: {image: nginx, env_file: .env}}",
                "docker-compose.registry.yml": MULTI,
                "frontend/nginx.conf": "location /hubs/ {\nproxy_pass http://api:5000/hubs/;\n}\n",
                ".env.example": "POSTGRES_DB=demo\nJWT_SECRET=hidden-sample\n",
            },
        )
        run(
            base,
            "openssl",
            "req",
            "-x509",
            "-nodes",
            "-days",
            "1",
            "-newkey",
            "rsa:2048",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
            "-keyout",
            "lab.key",
            "-out",
            "lab.crt",
        )
        ca = "/usr/local/share/ca-certificates/arivo-examples-" + uuid.uuid4().hex + ".crt"
        root("install", "-m", "0644", str(base / "lab.crt"), ca)
        try:
            root("update-ca-certificates")
            with ThreadingHTTPServer(("127.0.0.1", 0), GitEndpoint) as server:
                server.base = loc
                ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                ctx.load_cert_chain(base / "lab.crt", base / "lab.key")
                server.socket = ctx.wrap_socket(server.socket, server_side=True)
                worker = threading.Thread(target=server.serve_forever, daemon=True)
                worker.start()
                try:
                    url = f"https://localhost:{server.server_port}"
                    run_scenarios(panel, url, mode)
                finally:
                    server.shutdown()
                    worker.join()
        finally:
            root("unlink", ca)
            root("update-ca-certificates")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", nargs="?", choices=("all", "browser", "compose"), default="all")
    main(parser.parse_args().mode)
