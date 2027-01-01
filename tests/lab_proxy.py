"""Installed Arivo acceptance. Invoke only from ci_proxy.sh in a disposable guest."""

import argparse
import json
import os
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
import uuid
from contextlib import closing
from http.client import HTTPConnection
from pathlib import Path

from ci_timing import measure
from http_smoke import Panel
from lab_deploy import place
from lab_domains import assert_closed, fetch_ip, free_port
from lab_proxy_bench import exercise, measure_switch
from lab_proxy_wire import (
    ALIAS,
    HTTP,
    HTTPS,
    LOOPBACK,
    PANEL,
    PANEL_ALIAS,
    PUBLISH,
    SITE,
    STACK,
    TCP,
    Backend,
    Gateway,
    eventually,
    wait_stream_end,
)
from lab_services import mutate, require_guest, root, snapshot_log

LOCAL = "http://127.0.0.1:8731"


def pid(unit):
    value = int(root("systemctl", "show", unit, "-p", "MainPID", "--value"))
    assert value > 0, unit
    return value


def pids(item):
    def target_pid(target):
        kind, name = target.split(":", 1)
        if kind == "systemd":
            return pid(name)
        return int(root("docker", "inspect", "-f", "{{.State.Pid}}", name))

    values = {target: target_pid(target) for target in item["runtime"]["targets"]}
    assert values and all(values.values())
    return values


def listeners():
    for row in root("ss", "-H", "-ltunp").splitlines():
        fields = row.split()
        yield fields[0], fields[4], int(fields[4].rsplit(":", 1)[1]), row


def check_engine(panel, mode, running):
    state = panel.node("proxy")
    assert state["engine"] == mode and state["running"] is running
    assert not state.get("pending") and "PRIVATE KEY" not in json.dumps(state)
    for engine in ("caddy", "traefik"):
        service = "arivo-" + engine
        code = subprocess.run(["systemctl", "is-active", "--quiet", service], check=False).returncode
        assert code in (0, 3, 4) and (code == 0) == (running and mode == engine), service
    if not running:
        assert not any(port in (HTTP, HTTPS, PUBLISH) for _, _, port, _ in listeners())
        return
    assert state["version"]
    owner = pid("arivo-" + mode)
    bound = list(listeners())
    ports = {(proto, port) for proto, address, port, row in bound
             if f"pid={owner}," in row and not address.startswith("127.0.0.1:")}
    assert {("tcp", HTTP), ("tcp", HTTPS), ("udp", HTTPS)} <= ports, ports
    assert ports <= {("tcp", HTTP), ("tcp", HTTPS), ("udp", HTTPS), ("tcp", PUBLISH)}, ports
    if mode == "traefik":
        internal = {addr for _, addr, port, _ in bound if port in (28731, 28732)}
        assert internal == {"127.0.0.1:28731", "127.0.0.1:28732"}, internal
    return owner


def login(panel, credentials):
    panel.token = None
    panel.token = panel.send("auth/login", credentials)["token"]
    assert panel.send("auth/status")["session"]["owner"] == credentials["name"]
    def host_ready():
        assert panel.node("overview")["host"]["cores"] > 0

    eventually(host_ready)


def owner(options):
    panel = Panel(LOCAL)
    panel.node("proxy", expected=401)
    panel.node("proxy-ca", expected=401)
    mutate(panel, "proxy-apply", expected=401, engine="traefik", acknowledged=True, key="unused")
    assert not panel.send("auth/status")["registered"]
    credentials = {"name": "lab-owner", "password": secrets.token_urlsafe(24)}
    setup = panel.send("auth/begin", {"name": credentials["name"], "code": root("arivo", "setup-code")})
    panel.token = panel.send("auth/activate", {
        "ticket": setup["ticket"], "password": credentials["password"], "method": "password",
    })["token"]
    panel.send("auth/logout")
    panel.node("overview", expected=401)
    login(panel, credentials)
    check_engine(panel, options.mode, False)
    for engine in ("caddy", "traefik"):
        root("test", "!", "-e", "/usr/local/lib/arivo/" + engine)
    forwarded = Panel("http://localhost:8731")
    login(forwarded, credentials)
    forwarded.node("overview", expected=401, Authorization="Bearer " + panel.token)
    assert forwarded.send("auth/status")["session"]["owner"] == credentials["name"]
    if options.local_only:
        with socket.socket() as sock:
            sock.settimeout(3)
            assert sock.connect_ex((options.local_only, 8731)) != 0
        assert all(address == "127.0.0.1:8731" for _, address, port, _ in listeners() if port == 8731)
        print("ok  localhost access without implicit HTTP on the private IP")
    if options.http_ip:
        with socket.socket() as verify:
            verify.bind((options.http_ip, 0))
        remote = Panel(f"http://{options.http_ip}:8731")
        remote.send("auth/status", expected=403, Origin="http://untrusted.test")
        remote.send("auth/status", expected=403, Host="127.0.0.1:8731", Origin=LOCAL)
        remote.node("overview", expected=401, Authorization="Bearer " + panel.token)
        login(remote, credentials)
        assert {address for _, address, port, _ in listeners() if port == 8731} == {
            "127.0.0.1:8731", f"{options.http_ip}:8731",
        }
        panel = remote
        if os.environ.get("ARIVO_INSTALLED_UI") == "yes" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted":
            subprocess.run(["node", "tests/http_ip_browser.cjs"],
                           input=json.dumps(credentials | {"origin": remote.base}),
                           text=True, timeout=100, check=True)
        print("ok  opt-in HTTP on one private IP, localhost remains accessible, origins isolated")
    return panel, credentials


def common(panel, project):
    """Same worker, service journal, cgroup metrics and lifecycle on all three engines."""
    place(project, "#!/bin/sh\necho 'INFO proxy-worker started'\nexec /bin/sleep 1800\n")
    config = dict(project=project, method="systemd", source=project)
    main = mutate(panel, "deploy", config=config | {"instance": "prod"})
    sibling = pids(main)
    job = mutate(panel, "deploy", config=config | {"instance": "job"})
    key, target = job["id"], job["runtime"]["primary"]
    first = pids(job)
    assert job["runtime"]["running"]
    mutate(panel, "lifecycle", id=key, action="remove", expected=400)
    restarted = mutate(panel, "lifecycle", id=key, action="restart")
    assert restarted["runtime"]["release"] == job["runtime"]["release"]
    assert pids(restarted) != first and pids(main) == sibling
    services = {row["id"]: row for row in panel.node("services", {"refresh": True})["items"]}
    assert services[target]["monitor"] and services[target]["managed_by"] == key
    assert "proxy-worker started" in snapshot_log(panel, target)

    def metrics():
        sample = panel.node("overview")["services"].get(target, {})
        assert sample.get("cpu") is not None and sample["ram"] > 0

    eventually(metrics, 24)
    assert any(row["outcome"] == "done" for row in panel.node("events", {"target": key}))
    stop_remove(panel, job)
    assert pids(main) == sibling
    print("ok  activation, login, deploy, restart, service log, live CPU/RAM, removal and sibling PID")
    return main


def stop_remove(panel, item):
    key = item["id"]
    stopped = mutate(panel, "lifecycle", id=key, action="stop")
    assert not stopped["runtime"]["running"]
    assert mutate(panel, "lifecycle", id=key, action="remove")["removed"]
    assert key not in {row["id"] for row in panel.node("projects")}


def serve(marker):
    # A shell with a TERM handler exits promptly as PID 1 on docker stop.
    return (f"/bin/busybox mkdir -p /tmp/site; echo {marker} >/tmp/site/ready; "
            f"trap 'exit 0' TERM; /bin/busybox httpd -f -p {PUBLISH} -h /tmp/site & wait")


def place_direct_compose(source):
    place(source, json.dumps({"services": {"web": {
        "image": "arivo-test:local", "pull_policy": "never", "stop_grace_period": "1s",
        "command": ["/bin/sh", "-ec", serve("compose")],
        # A port in the original file is not consent to external publication.
        "ports": [f"{PUBLISH}:{PUBLISH}"],
    }}}))


def direct_configs(project):
    """Only serve a one-word marker, even during explicit network publication."""
    place(project + ".web", """#!/bin/sh
set -eu
mkdir -p "$STATE_DIRECTORY/site"
echo systemd >"$STATE_DIRECTORY/site/ready"
exec /usr/bin/python3 -m http.server "$PORT" --bind "$HOST" --directory "$STATE_DIRECTORY/site"
""")

    place_direct_compose(project + ".yaml")
    common = dict(project=project, port=PUBLISH, bind=0, publish=0, health="/ready")
    return [
        dict(**common, instance="native", method="systemd", source=project + ".web"),
        dict(**common, instance="container", method="docker", source="arivo-test:local", start=serve("docker")),
        dict(**common, instance="stack", method="compose", source=project + ".yaml", service="web"),
    ]


def check_listener(method, guest_ip, port, public):
    for host in (LOOPBACK, "localhost", guest_ip):
        if host == guest_ip and not public:
            with socket.socket() as sock:
                sock.settimeout(2)
                assert sock.connect_ex((guest_ip, port)) != 0, (method, "unexpected IP access", port)
            continue
        with closing(HTTPConnection(host, port, timeout=4)) as conn:
            conn.request("GET", "/ready")
            response = conn.getresponse()
            assert response.status == 200 and response.read().strip() == method.encode(), (method, host, port)


def direct_access(app, guest_ip, *, published=0, port=PUBLISH):
    assert app["runtime"]["running"] and app["port"] == PUBLISH
    assert app["publish"] == published and bool(app.get("direct_public")) == bool(published)
    assert app["local_port"] == port and app["runtime"]["endpoint"] == f"{LOOPBACK}:{port}"
    expected = {port: LOOPBACK}
    if published:
        expected[published] = "0.0.0.0"
    check_bindings(app, guest_ip, expected)


def check_bindings(app, guest_ip, expected):
    method = app["method"]
    sockets = list(listeners())
    for number, address in expected.items():
        check_listener(method, guest_ip, number, address == "0.0.0.0")
        bound = {addr for proto, addr, p, _ in sockets if proto == "tcp" and p == number}
        # Docker without docker-proxy can implement the mapping with NAT only.
        assert bound == {f"{address}:{number}"} or (method != "systemd" and not bound), bound
    if method != "systemd":
        name = app["runtime"]["primary"].removeprefix("docker:")
        ports = json.loads(root("docker", "inspect", "-f", "{{json .NetworkSettings.Ports}}", name))
        assert [k for k, v in ports.items() if v] == [f"{PUBLISH}/tcp"], ports
        mappings = sorted((v["HostIp"], int(v["HostPort"])) for v in ports[f"{PUBLISH}/tcp"])
        assert mappings == sorted((address, number) for number, address in expected.items()), ports


def direct_plan(panel, key, published):
    for engine in ("caddy", "traefik"):
        plan = mutate(panel, "proxy-preview", engine=engine)
        assert plan["from"] == "none"
        if published:
            assert any(key in reason and str(published) in reason for reason in plan["blockers"])
        else:
            assert not plan["blockers"] and not plan["restart"]


def native_access_errors(panel, app, config, guest_ip):
    before = pids(app)
    other = free_port()
    mutate(panel, "bind-domains", id=app["id"], publish=other, direct_public=True, expected=400)
    assert pids(app) == before
    assert_closed(other)
    # No HTTP health check. Both listeners appear after the initial 650 ms
    # process check. An empty socket list must not count as a private listener.
    delayed = config | {"port": other, "health": ""}
    wrong = delayed | {"instance": "wronghost", "start": "sleep 1.5; exec /usr/bin/env HOST=0.0.0.0 ./app"}
    error = mutate(panel, "deploy", config=wrong, expected=400)["error"]
    assert str(other) in error and "localhost" in error
    assert_closed(other)
    assert not any(row["instance"] == "wronghost" for row in panel.node("projects"))
    slow = mutate(panel, "deploy", config=delayed | {"instance": "slow", "start": "sleep 1.5; exec ./app"})
    try:
        # Check immediately after the API returns, without client-side polling.
        check_listener("systemd", guest_ip, other, False)
        mutate(panel, "bind-domains", id=slow["id"], publish=other, direct_public=True)
        check_listener("systemd", guest_ip, other, True)
    finally:
        stop_remove(panel, slow)
    assert_closed(other)
    print("ok  delayed native startup without health, wrong port and late wildcard rejected")


def change_idle_engine(panel, target):
    plan = mutate(panel, "proxy-preview", engine=target)
    assert not plan["routes"] and not plan["restart"] and not plan["blockers"]
    change = mutate(panel, "proxy-apply", engine=target, key=plan["key"], acknowledged=True)
    ticket = change["pending"]["ticket"]
    try:
        assert not panel.node("proxy")["running"]
        mutate(panel, "proxy-confirm", ticket=ticket)
    finally:
        if (panel.node("proxy").get("pending") or {}).get("ticket") == ticket:
            mutate(panel, "proxy-cancel", ticket=ticket)
    state = panel.node("proxy")
    assert state["engine"] == target and not state["running"] and not state["pending"]


def existing_native_port(panel, config, guest_ip):
    change_idle_engine(panel, "caddy")
    app = mutate(panel, "deploy", config=config | {"instance": "prior", "env": {"HOST": LOOPBACK}})
    key, original = app["id"], pids(app)
    try:
        assert not app.get("direct")
        check_listener("systemd", guest_ip, PUBLISH, False)
        change_idle_engine(panel, "none")
        assert pids(app) == original
        # Match the port-status request the browser sends before bind-domains.
        args = dict(port=PUBLISH, preferred=PUBLISH, local=0)
        assert mutate(panel, "port-status", id=key, **args)["available"]
        assert not mutate(panel, "port-status", id=config["project"] + ":prod", **args)["available"]
        public = mutate(panel, "bind-domains", id=key, publish=PUBLISH, direct_public=True)
        direct_access(public, guest_ip, published=PUBLISH)
        local = mutate(panel, "bind-domains", id=key, publish=0)
        assert local["runtime"]["release"] == app["runtime"]["release"]
        direct_access(local, guest_ip)
    finally:
        stop_remove(panel, app)
    assert_closed(PUBLISH)
    print("ok  existing systemd port available to its owner only after switching to none")


def closed_compose_port(panel, project, gateway):
    source = project + "-handoff.yaml"
    host = "handoff.proxy.test"
    change_idle_engine(panel, "none")
    place_direct_compose(source)
    app = None
    try:
        config = dict(project=project, instance="handoff", method="compose", service="web",
                      source=source, port=PUBLISH, publish=PUBLISH, direct_public=True, health="/ready")
        app = mutate(panel, "deploy", config=config)
        key, guest_ip = app["id"], app["server_ip"]
        assert guest_ip and guest_ip != LOOPBACK
        with socket.socket() as verify:
            verify.bind((guest_ip, 0))
        direct_access(app, guest_ip, published=PUBLISH)
        mutate(panel, "lifecycle", id=key, action="stop")
        assert_closed(PUBLISH)
        closed = mutate(panel, "bind-domains", id=key, publish=0)
        assert not closed["runtime"]["running"] and not closed.get("direct_public")
        # Do not restart between unpublishing and switching. The stored Compose
        # file can still contain the original wildcard mapping at this point.
        change_idle_engine(panel, "caddy")
        bound = mutate(panel, "bind-domains", id=key, domains=[host])
        assert not bound["runtime"]["running"] and not bound.get("direct") and bound["bind"] == PUBLISH
        started = mutate(panel, "lifecycle", id=key, action="start")
        assert started["runtime"]["release"] == app["runtime"]["release"] and started["publish"] == 0
        check_bindings(started, guest_ip, {PUBLISH: LOOPBACK})
        assert eventually(lambda: gateway.request(host, "/ready"))[1].strip() == b"compose"
        print("ok  closed Compose publication stayed private across none to Caddy and HTTPS startup")
    finally:
        if app:
            stop_remove(panel, app)
        root("unlink", "/srv/arivo/sources/" + source)
    assert_closed(PUBLISH)
    eventually(lambda: check_engine(panel, "caddy", False))
    assert not panel.node("domains")


def direct_conflict(panel, rival):
    result = mutate(panel, "deploy", config=rival, expected=400)
    assert str(PUBLISH) in result["error"], result["error"]
    key = rival["project"] + ":" + rival["instance"]
    assert key not in {row["id"] for row in panel.node("projects")}


def no_proxy(panel, main, project, guest_ip):
    configs = direct_configs(project)
    sibling = pids(main)
    panel.send("panel/access-stage", {"domain": PANEL}, expected=400)
    for index, config in enumerate(configs):
        rival = configs[(index + 1) % len(configs)]
        mutate(panel, "deploy", config=config | {"publish": PUBLISH}, expected=400)
        app = mutate(panel, "deploy", config=config)
        key, release = app["id"], app["runtime"]["release"]
        initial = pids(app)
        direct_access(app, guest_ip)
        direct_conflict(panel, rival)
        for change in ({"domains": [SITE]}, {"publish": PUBLISH}):
            mutate(panel, "bind-domains", id=key, **change, expected=400)
            refused=mutate(panel, "deploy", config=config | change, edit=True,
                           expected_config=app["config_version"], expected=400)
            assert refused["error"] and refused.get("presentation", {}).get("key") != "server.deploy.stale"
        if config["method"] == "systemd":
            native_access_errors(panel, app, config, guest_ip)
            mutate(panel, "route-save", host=TCP, kind="tcp", target=key, port=PUBLISH,
                   enabled=True, previous="", expected=400)
            # The explicit bind wins even while the default host port is taken.
            for other in configs[1:]:
                alternate = free_port()
                explicit = mutate(panel, "deploy", config=other | {"bind": alternate})
                direct_access(explicit, guest_ip, port=alternate)
                direct_access(app, guest_ip)
                stop_remove(panel, explicit)
                assert_closed(alternate)
        assert pids(app) == initial
        direct_access(app, guest_ip)
        assert not mutate(panel, "lifecycle", id=key, action="stop")["runtime"]["running"]
        assert_closed(PUBLISH)
        # There is no process holding the socket now. Arivo must still reserve it.
        direct_conflict(panel, rival)
        started = mutate(panel, "lifecycle", id=key, action="start")
        direct_access(started, guest_ip)
        before = pids(started)
        restarted = mutate(panel, "lifecycle", id=key, action="restart")
        running = pids(restarted)
        assert restarted["runtime"]["release"] == release and running != before
        direct_access(restarted, guest_ip)
        published = mutate(panel, "bind-domains", id=key, publish=PUBLISH, direct_public=True)
        external = PUBLISH
        try:
            assert published["runtime"]["release"] == release
            exposed = pids(published)
            assert exposed != running
            first = next(v for v in panel.node("projects") if v["id"] == key)
            assert first["runtime"]["running"] and not first["runtime"].get("unknown")
            assert first["config_version"] == published["config_version"]
            direct_access(published, guest_ip, published=PUBLISH)
            # Inspect only. Do not send a UFW confirmation from this suite.
            firewall = mutate(panel, "route-firewall", target=key)
            if config["method"] == "systemd":
                assert firewall["state"] in ("private", "inactive", "permissive", "active")
                assert set(firewall.get("ports", [])) <= {PUBLISH}
            else:
                assert firewall["state"] == "unmanaged"
                external = free_port()
                moved = mutate(panel, "bind-domains", id=key, publish=external, direct_public=True)
                moved_pids = pids(moved)
                assert moved["runtime"]["release"] == release and moved_pids != exposed
                exposed = moved_pids
                direct_access(moved, guest_ip, published=external)
                direct_conflict(panel, rival)
            direct_plan(panel, key, external)
        finally:
            local = mutate(panel, "bind-domains", id=key, publish=0)
        assert local["runtime"]["release"] == release and pids(local) != exposed
        direct_access(local, guest_ip)
        if external != PUBLISH:
            assert_closed(external)
        direct_plan(panel, key, 0)
        stop_remove(panel, local)
        assert_closed(PUBLISH)
        # Exercise the separate create path with explicit opt-in as well.
        created = mutate(panel, "deploy", config=config | {"publish": PUBLISH, "direct_public": True})
        try:
            direct_access(created, guest_ip, published=PUBLISH)
        finally:
            stopped = mutate(panel, "lifecycle", id=key, action="stop")
        assert not stopped["runtime"]["running"] and stopped["direct_public"]
        assert_closed(PUBLISH)
        direct_plan(panel, key, PUBLISH)
        local = mutate(panel, "bind-domains", id=key, publish=0)
        assert not local["runtime"]["running"] and not local.get("direct_public")
        assert local["publish"] == 0 and local["local_port"] == PUBLISH
        assert_closed(PUBLISH)
        direct_plan(panel, key, 0)
        resumed = mutate(panel, "lifecycle", id=key, action="start")
        assert resumed["runtime"]["release"] == created["runtime"]["release"]
        direct_access(resumed, guest_ip)
        stop_remove(panel, resumed)
        assert_closed(PUBLISH)
        print(f"ok  none {config['method']} localhost:18080, reservation across stop, restart, opt-in and withdrawal")
    existing_native_port(panel, configs[0], guest_ip)
    assert not panel.node("domains") and not panel.node("proxy")["routes"]
    assert pids(main) == sibling
    check_engine(panel, "none", False)
    for engine in ("caddy", "traefik"):
        root("test", "!", "-e", "/usr/local/lib/arivo/" + engine)
    print("ok  explicit container bind wins, domains and SNI remain disabled, neither proxy installed")


def add_panel(panel, gateway, credentials):
    for name in (PANEL, PANEL_ALIAS):
        staged = panel.send("panel/access-stage", {"domain": name})
        assert not staged["external"]
        eventually(lambda name=name: gateway.panel(name), 25)
        token = gateway.api(name, "auth/handoff", {"code": staged["code"]})[0]["token"]
        gateway.api(name, "panel/access-confirm", headers={"Authorization": "Bearer " + token})
    session = gateway.login(PANEL, credentials)
    gateway.api(PANEL_ALIAS, "nodes/local/overview", headers=session, status=401)
    gateway.api(PANEL, "panel/access-domain",
                {"domain": PANEL, "action": "redirect", "enabled": True}, session)
    return session


def deploy_stack(panel, project):
    def http(command):
        return {"image": "arivo-test:local", "pull_policy": "never", "init": True, "stop_grace_period": "1s",
                "command": ["/bin/sh", "-ec", command + "; exec /bin/busybox httpd -f -p 8088 -h /tmp"]}

    place(project + ".yaml", json.dumps({"services": {
        "front": http("echo web >/tmp/index.html; echo web >/tmp/apix"),
        "api": http("echo api >/tmp/api; /bin/busybox mkdir -p /tmp/assets; echo asset >/tmp/assets/logo.svg"),
        "next": http("/bin/busybox mkdir -p /tmp/api; echo v2 >/tmp/api/v2"),
    }}))
    config = dict(project=project, instance="stack", method="compose", service="front", port=8088,
                  health="/", source=project + ".yaml", domains=[STACK], paths=[
                      {"prefix": "/api", "service": "api", "port": 8088},
                      {"prefix": "/api/v2", "service": "next", "port": 8088},
                      {"prefix": "/assets", "service": "api", "port": 8088},
                  ])
    review = mutate(panel, "preview", config=config)
    stack = mutate(panel, "deploy", config=config, preview=review["hash"])
    for target in stack["runtime"]["targets"]:
        assert not root("docker", "port", target.removeprefix("docker:"))
    return stack


def rotate(panel, credentials, stack, gateway):
    names = [target.removeprefix("docker:") for target in stack["runtime"]["targets"]]
    original = root("docker", "inspect", "-f",
                    "{{range $n, $_ := .NetworkSettings.Networks}}{{$n}}{{end}}", names[0])
    assert original.startswith("arivo-")
    network = "probe-" + uuid.uuid4().hex[:8]
    before, during = [], []
    initial = pids(stack)

    def restart(expected_network):
        # The broker switches the proxy before it returns the new leases for
        # persistence by the panel. Wait for BOTH observations, and compare
        # every destination with Docker in both directions.
        addresses = {}
        for record in json.loads(root("docker", "inspect", *names)):
            service = record["Config"]["Labels"]["com.docker.compose.service"]
            lease = record["NetworkSettings"]["Networks"][expected_network]["IPAddress"]
            assert lease
            addresses[service] = lease
        expected = f'{addresses[stack["service"]]}:{stack["port"]}'
        paths = {r["prefix"]: f'{addresses[r["service"]]}:{r["port"]}' for r in stack["paths"]}

        def synchronized():
            current = next(r for r in panel.node("projects") if r["id"] == stack["id"])["runtime"]
            assert current["endpoint"] == expected, (current["endpoint"], expected)
            assert current["path_targets"] == paths, (current["path_targets"], paths)
            assert current["release"] == stack["runtime"]["release"]
            return current

        root("systemctl", "restart", "arivo")
        eventually(lambda: panel.send("auth/status"))
        login(panel, credentials)
        eventually(gateway.stack, 30)
        current = eventually(synchronized, 20)
        assert pids(stack) == initial
        return current

    root("docker", "network", "create", network)
    try:
        for name in names:
            root("docker", "network", "connect", network, name)
            before.append(name)
            root("docker", "network", "disconnect", original, name)
            during.append(name)
        current = restart(network)
        assert current["endpoint"] != stack["runtime"]["endpoint"]
        for path, dest in stack["runtime"]["path_targets"].items():
            assert current["path_targets"][path] != dest
    finally:
        for name in during:
            root("docker", "network", "connect", original, name)
        for name in before:
            root("docker", "network", "disconnect", network, name)
        root("docker", "network", "rm", network)
    assert restart(original)["release"] == stack["runtime"]["release"]
    print("ok  changed Compose addresses, repaired frontend and API routes, same container PIDs")


def external(panel, gateway, project):
    with tempfile.TemporaryDirectory() as work:
        name = project + "-external"
        file = Path(work) / "compose.yaml"
        file.write_text(json.dumps({"services": {"external": {
            "image": "arivo-test:local", "container_name": name, "init": True, "expose": ["8090", "8092/udp"],
            "cap_drop": ["ALL"], "security_opt": ["no-new-privileges:true"],
            "command": ["/bin/sh", "-ec",
                        "echo external >/tmp/index.html; exec /bin/busybox httpd -f -p 8090 -h /tmp"],
        }}}))
        compose = ["docker", "compose", "-p", name, "-f", str(file)]
        try:
            root(*compose, "up", "-d", "--pull", "never")
            check_external(panel, gateway, name)
        finally:
            root(*compose, "down", "-t", "1")


def check_external(panel, gateway, name):
    host = "external.proxy.test"
    target = "docker:" + name
    rule = dict(host=host, kind="http", target=target, port=8090, enabled=True, previous="")
    declarations = json.loads(root("docker", "inspect", "-f", "{{json .Config.ExposedPorts}}", name))
    assert "8090/tcp" in declarations or "8090" in declarations
    assert "8092/udp" in declarations
    print("ok  docker_exposure_format", root("docker", "version", "--format", "{{.Server.Version}}"), sorted(declarations))
    assert not root("docker", "port", name)
    items = panel.node("services", {"refresh": True})["items"]
    assert next(item["stack"] for item in items if item["id"] == target) == name
    mutate(panel, "route-save", **rule, expected=400)
    mutate(panel, "service-config", id=target, manage=True, monitor=False, restart=False)
    for change in ({"port": 8091}, {"port": 8092}, {"port": 8731}, {"target": "systemd:arivo.service"},
                   {"target": "127.0.0.1"}, {"target": "169.254.169.254"}, {"target": "[::1]"}):
        mutate(panel, "route-save", **(rule | change), expected=400)
    mutate(panel, "route-save", **rule)
    checked = mutate(panel, "route-check", host=host)
    assert checked["reachable"] and checked["target"] == target
    assert eventually(lambda: gateway.request(host, "/"))[1].strip() == b"external"
    update = rule | {"previous": host}
    mutate(panel, "service-config", id=target, manage=False, monitor=False, restart=False)
    paused(panel, rule)
    eventually(lambda: gateway.detached(host, b"external"))
    mutate(panel, "route-save", **update, expected=400)
    mutate(panel, "service-config", id=target, manage=True, monitor=False, restart=False)
    paused(panel, rule)
    gateway.detached(host, b"external")
    mutate(panel, "route-save", **update)
    assert eventually(lambda: gateway.request(host, "/"))[1].strip() == b"external"
    mutate(panel, "route-delete", host=host)
    assert all(r["host"] != host for r in panel.node("proxy")["routes"])
    eventually(lambda: gateway.detached(host, b"external"))
    mutate(panel, "service-config", id=target, manage=False, monitor=False, restart=False)
    mutate(panel, "route-save", **rule, expected=400)
    print("ok  external Compose grant, revoke, no implicit re-enable, explicit restore and delete")


def deploy_site(panel, project, mode):
    source = project + ".py"
    place(source, Path(__file__).with_name("lab_proxy_service.py").read_text())
    config = dict(project=project, instance="web", method="systemd", port=free_port(),
                  source=source, version="v1", env={"LABEL": "v1"}, health="/ready")
    app = mutate(panel, "deploy", config=config)
    key, initial = app["id"], pids(app)
    with socket.socket() as busy:
        busy.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        busy.bind((LOOPBACK, HTTPS))
        busy.listen()
        mutate(panel, "bind-domains", id=key, domains=[SITE])
        assert next(row for row in panel.node("domains") if row["host"] == SITE)["external"]
        assert str(HTTPS) in json.dumps(panel.node("proxy")["conflicts"])
        mutate(panel, "bind-domains", id=key, domains=[])
        with socket.create_connection((LOOPBACK, HTTPS), timeout=2) as caller:
            busy.settimeout(2)
            client, _ = busy.accept()
            caller.shutdown(socket.SHUT_WR)
            with client:
                client.settimeout(2)
                assert client.recv(1) == b""
    check_engine(panel, mode, False)
    site = mutate(panel, "bind-domains", id=key, domains=[SITE], publish=PUBLISH)
    ca = eventually(lambda: panel.node("proxy-ca")["pem"], 25)
    gateway = Gateway(ca)
    eventually(gateway.site, 25)
    if mode == "traefik":
        gateway.request(LOOPBACK, "/api/rawdata", 404, port=28732)
        gateway.request(LOOPBACK, "/dashboard/", 404, port=28732)
        gateway.request(LOOPBACK, "/cookies/invalid", 404, port=28731)
    assert site["server_ip"]
    with socket.socket() as local:
        local.bind((site["server_ip"], 0))
    assert json.loads(fetch_ip(site, "/ready"))["version"] == "v1"
    other = free_port()
    mutate(panel, "bind-domains", id=key, publish=other)
    assert_closed(PUBLISH)
    eventually(lambda: gateway.site(port=other))
    mutate(panel, "bind-domains", id=key, publish=PUBLISH)
    assert_closed(other)
    proxy = check_engine(panel, mode, True)
    for reserved in (8731, HTTP, HTTPS):
        mutate(panel, "bind-domains", id=key, publish=reserved, expected=400)
    with socket.socket() as busy:
        busy.bind((LOOPBACK, 0))
        busy.listen()
        mutate(panel, "bind-domains", id=key, publish=busy.getsockname()[1], expected=400)
    mutate(panel, "bind-domains", id=key, domains=[SITE, ALIAS])
    assert eventually(lambda: gateway.request(ALIAS, "/ready"))[1]
    mutate(panel, "bind-domains", id=key, domains=[ALIAS, SITE], previous_domains=[SITE], expected=400)
    routed = mutate(panel, "bind-domains", id=key, redirect_aliases=True)
    assert check_engine(panel, mode, True) == proxy
    assert pids(site) == initial
    gateway.site()
    gateway.protocols()
    for name in (SITE, ALIAS):
        info = mutate(panel, "domain-check", domain=name)
        assert info["local"] and info["tls"] and info["http_status"] < 500
    config.update(domains=[SITE, ALIAS], redirect_aliases=True, publish=PUBLISH)
    changed = mutate(panel, "deploy", edit=True, replace_env=True, expected_config=routed["config_version"],
                     config=config | {"version": "v2", "env": {"LABEL": "v2"}})
    assert changed["runtime"]["previous"] == site["runtime"]["release"]
    eventually(lambda: gateway.site(version="v2"))
    restored = mutate(panel, "lifecycle", id=key, action="rollback")
    assert restored["runtime"]["release"] == site["runtime"]["release"]
    assert restored["domains"] == [SITE, ALIAS] and restored["redirect_aliases"]
    eventually(gateway.site)
    print("ok  foreign listener, managed TLS, dynamic aliases, busy port, cookies, WebSocket, SSE and rollback")
    return restored, gateway


def deploy_tcp(panel, project):
    config = dict(project=project, instance="echo", source=project + ".py", method="systemd",
                  port=free_port(), env={"LABEL": "echo"})
    app = mutate(panel, "deploy", config=config)
    unit = app["runtime"]["primary"].removeprefix("systemd:")
    cert = root("cat", "/var/lib/" + unit.removesuffix(".service") + "/echo.crt")
    backend = Backend(config["port"], cert)
    eventually(lambda: backend.probe(direct=True))
    assert [addr for _, addr, port, _ in listeners() if port == backend.port] == [f"{LOOPBACK}:{backend.port}"]
    rule = dict(host=TCP, kind="tcp", target=app["id"], port=backend.port, enabled=True, previous="")
    return app, unit, backend, rule


def tcp_cases(panel, gateway, stack, unit, backend, rule, benchmark):
    engine = check_engine(panel, "traefik", True)
    for invalid in (PANEL, PANEL_ALIAS, SITE, ALIAS, STACK, ALIAS.upper() + ".", "*.proxy.test", "*"):
        mutate(panel, "route-save", **(rule | {"host": invalid}), expected=400)
    mutate(panel, "route-save", **(rule | {"port": 8731}), expected=400)
    saved = mutate(panel, "route-save", **(rule | {"host": TCP.upper() + "."}))
    assert saved["host"] == TCP
    checked = mutate(panel, "route-check", host=TCP)
    assert checked["reachable"] and checked["enabled"] and checked["target"] == rule["target"]
    assert checked["host"] == TCP
    root("test", "!", "-e", "/var/lib/arivo-executor/gateway-local/" + TCP)
    eventually(backend.probe)
    backend.excluded("other." + TCP)
    panel.send("panel/access-stage", {"domain": TCP}, expected=400)
    mutate(panel, "bind-domains", id=stack["id"], domains=[STACK, TCP], expected=400)
    mutate(panel, "deploy", config={
        "project": stack["project"], "instance": "collision", "method": "systemd",
        "source": stack["project"] + ".py", "port": free_port(), "domains": [TCP],
    }, expected=400)
    plan = mutate(panel, "proxy-preview", engine="caddy")
    assert plan["blockers"] and TCP in json.dumps(plan["blockers"])
    mutate(panel, "proxy-apply", engine="caddy", key=plan["key"], acknowledged=True, expected=400)
    assert check_engine(panel, "traefik", True) == engine
    backend.probe()
    gateway.panel()
    gateway.site()
    gateway.stack()
    if benchmark:
        counters = {"proxy": engine, "backend": pid(unit)}
        exercise("traefik", "tcp-direct", counters, backend)
        exercise("traefik", "tcp-passthrough", counters, backend)
    root("systemctl", "stop", unit)
    try:
        assert not mutate(panel, "route-check", host=TCP)["reachable"]
        backend.excluded(gateway_ca=gateway.ca)
        gateway.panel()
        gateway.site()
        gateway.stack()
    finally:
        root("systemctl", "start", unit)
    eventually(backend.probe)
    assert check_engine(panel, "traefik", True) == engine
    print("ok  exact HostSNI, pinned backend cert, direct peer 127.0.0.2, proxy peer 127.0.0.1, stop and recovery")


def paused(panel, rule):
    row = next(item for item in panel.node("proxy")["routes"] if item["host"] == rule["host"])
    assert not row["enabled"]
    assert all(row[field] == rule[field] for field in ("kind", "target", "port"))


def verify_snapshot(panel, gateway, initial, session):
    for app, old_pids in initial:
        current = next(r for r in panel.node("projects") if r["id"] == app["id"])
        assert current["runtime"]["release"] == app["runtime"]["release"]
        assert current["domains"] == app["domains"] and current["publish"] == app["publish"]
        assert pids(current) == old_pids
    assert Gateway(panel.node("proxy-ca")["pem"]).ca == gateway.ca
    eventually(gateway.panel, 25)
    gateway.api(PANEL, "nodes/local/overview", headers=session)
    gateway.site(cookie=session["Cookie"])
    gateway.stack()
    gateway.redirects()


def domain_transition(gateway, session, action, **args):
    """Submit exactly once. Only status reads may retry during the listener handoff."""
    request_id = str(uuid.uuid4())
    with gateway.panel_stream(session) as stream:
        started = time.monotonic()
        accepted, _ = gateway.api(PANEL, "nodes/local/" + action,
                                  dict(**args, background=True, request_id=request_id), session)
        elapsed = time.monotonic() - started
        assert accepted["accepted"] is True and accepted["request_id"] == request_id
        assert elapsed < 5, (action, "slow acceptance", elapsed)
        print(f"ok  HTTPS {action} accepted in {elapsed:.3f}s with an active SSE subscription")
        wait_stream_end(stream)

    def completed():
        try:
            state = gateway.api(PANEL, "nodes/local/proxy", headers=session)[0]
        except ssl.SSLCertVerificationError as error:
            raise RuntimeError("The replacement gateway presented an invalid panel certificate") from error
        transition = state.get("transition") or {}
        assert transition.get("request_id") == request_id, "Waiting for this transition"
        if transition["state"] == "failed":
            raise RuntimeError(f"Background {action} failed after acceptance")
        assert transition["state"] == "done", "Proxy transition still running"
        return state

    state = eventually(completed, 90)
    assert state["transition"]["action"] == action
    if action == "proxy-apply":
        assert state["transition"]["engine"] == args["engine"]
        assert state["pending"]["verified_request"] == request_id
        assert state["pending"]["kind"] == "proxy" and state["pending"]["deadline"] > state["time"]
    else:
        assert not state["pending"] and not state["trial"]
    # No new login or CA fetch. The completed operation must already serve the
    # original browser session and a new stream through the same verified name.
    gateway.api(PANEL, "nodes/local/overview", headers=session)
    with gateway.panel_stream(session):
        pass
    return state


def switch(panel, gateway, target, verify, outcome="confirm", *, session=None):
    # A previous rollback may have removed the candidate and consumed its cache.
    if not Path("/usr/local/lib/arivo", target).is_file():
        archive = Path(os.environ.get("ARIVO_PROXY_CACHE", str(Path.home()))) / (target + ".tar.gz")
        root("install", "-m", "0600", str(archive), "/var/lib/arivo-executor/")
    if session:
        plan = gateway.api(PANEL, "nodes/local/proxy-preview",
                           dict(engine=target, request_id=str(uuid.uuid4())), session)[0]
    else:
        plan = mutate(panel, "proxy-preview", engine=target)
    assert not plan["blockers"] and plan["key"]
    assert {SITE, ALIAS, PANEL, PANEL_ALIAS, STACK, ":" + str(PUBLISH)} <= set(plan["routes"])
    assert plan["local_ca"] and plan["from"] != target and plan["restart"]
    args = {"engine": target, "key": plan["key"], "acknowledged": True}
    if outcome == "cancel":
        mutate(panel, "proxy-apply", **(args | {"acknowledged": False}), expected=400)
        stack = next(row for row in panel.node("projects") if row["instance"] == "stack")
        mutate(panel, "bind-domains", id=stack["id"], domains=[STACK, "hold.proxy.test"])
        mutate(panel, "proxy-apply", **args, expected=400)
        mutate(panel, "bind-domains", id=stack["id"], domains=[STACK])
        args["key"] = mutate(panel, "proxy-preview", engine=target)["key"]
        with socket.socket() as control:
            control.bind((LOOPBACK, 28732))
            control.listen()
            mutate(panel, "proxy-apply", **args, expected=400)
            assert check_engine(panel, "caddy", True)
        verify()
    with measure_switch(gateway, target, outcome):
        if session:
            trial = domain_transition(gateway, session, "proxy-apply", **args)
            assert trial["engine"] == plan["from"] and trial["trial"] == target and trial["running"]
            pending = trial["pending"]
        else:
            pending = mutate(panel, "proxy-apply", **args)["pending"]
        ticket = pending["ticket"]
        state = panel.node("proxy")
        assert state["engine"] == plan["from"] and state["trial"] == target
        assert ticket and state["pending"]["ticket"] == ticket and state["running"]
        assert root("stat", "-c", "%u:%a", "/var/lib/arivo-executor/pending-network") == "0:700"
        backup = "/var/lib/arivo-executor/pending-network/gateway.tar"
        assert root("stat", "-c", "%u:%a", backup) == "0:600"
        root("test", "-s", backup)
        assert pid("arivo-" + target)
        verify()
        if outcome == "cancel":
            mutate(panel, "proxy-confirm", ticket="wrong", expected=400)
            app = next(r for r in panel.node("projects") if r["instance"] == "web")
            mutate(panel, "bind-domains", id=app["id"], domains=[SITE], expected=400)
            mutate(panel, "deploy", expected=400, config=dict(project=app["project"], instance="blocked",
                                                              method="systemd", source=app["project"]))
            root("systemctl", "stop", "arivo-traefik.service")
            assert root("systemctl", "show", "arivo-traefik", "-p", "ActiveState", "--value") == "inactive"
            assert_closed(HTTPS)
            mutate(panel, "proxy-confirm", ticket=ticket, expected=400)
            assert panel.node("proxy")["pending"]["ticket"] == ticket
            # Remove only the previous gateway's configuration in this disposable
            # guest. Rollback must recover that file without overwriting its PKI.
            assert plan["from"] == "caddy" and target == "traefik"
            previous_file = "/etc/arivo-caddy/Caddyfile"
            previous_hash = root("sha256sum", previous_file)
            root("unlink", previous_file)
        if outcome == "timeout":
            # Simulate closing the control connection. No more API requests until
            # the service manager has had time to run the independent recovery.
            time.sleep(max(0, pending["deadline"] - time.time()))
            eventually(lambda: check_engine(panel, "caddy", True), 60)
        elif outcome == "domain-cancel":
            restored = domain_transition(gateway, session, "proxy-cancel", ticket=ticket)
            assert restored["engine"] == plan["from"] and restored["running"]
        elif session:
            assert outcome == "confirm"
            if target == "traefik":
                # Another owner tab still holds the pre-switch preview. The
                # failure must not invalidate the original verified trial.
                stale = str(uuid.uuid4())
                reply, _ = gateway.api(PANEL, "nodes/local/proxy-apply",
                                       dict(**args, background=True, request_id=stale), session)
                assert reply == {"accepted": True, "request_id": stale}

                def stale_refused():
                    info = gateway.api(PANEL, "nodes/local/proxy", headers=session)[0]
                    assert info["transition"]["request_id"] == stale
                    assert info["transition"]["state"] == "failed"
                    assert info["pending"] == pending
                    return True

                eventually(stale_refused)
                print("ok  stale_tab_cannot_replace_the_verified_pending_request")
            gateway.api(PANEL, "nodes/local/proxy-confirm",
                        dict(ticket=ticket, request_id=str(uuid.uuid4())), session)
            final = gateway.api(PANEL, "nodes/local/proxy", headers=session)[0]
            assert final["engine"] == target and final["running"] and not final["pending"]
        else:
            mutate(panel, "proxy-" + outcome, ticket=ticket)
    actual = target if outcome == "confirm" else plan["from"]
    eventually(lambda: check_engine(panel, actual, True), 25)
    if outcome == "cancel":
        assert root("sha256sum", previous_file) == previous_hash
        assert root("systemctl", "is-enabled", "arivo-caddy.service") == "enabled"
        assert root("systemctl", "show", "arivo-traefik.service", "-p", "UnitFileState", "--value") == "disabled"
        print("ok  rollback restored missing Caddyfile and previous boot activation")
    result = panel.node("proxy")["outcome"]
    assert result["kind"] == "proxy" and result["confirmed"] == (outcome == "confirm")
    mutate(panel, "proxy-confirm", ticket=ticket, expected=400)
    verify()
    if session:
        print(f"ok  https_panel_{plan['from']}_to_{target}_background_{outcome}_same_session_ca_and_sse")


def reinstall(installer, panel, credentials, mode):
    cmd = ["sudo", "-n", "env", f"ARIVO_PROXY_HTTP_PORT={HTTP}", f"ARIVO_PROXY_HTTPS_PORT={HTTPS}"]
    if os.environ.get("ARIVO_CLI_PROFILE"):
        cmd.append("LLVM_PROFILE_FILE=" + os.environ["ARIVO_CLI_PROFILE"])
    # Legacy installation command with no engine argument must preserve the choice.
    subprocess.run([*cmd, "sh", installer, "panel", "--native", "--local"],
                   check=True, stdout=subprocess.DEVNULL, timeout=180)
    eventually(lambda: panel.send("auth/status"), 25)
    login(panel, credentials)
    eventually(lambda: check_engine(panel, mode, True), 25)
    print("ok  signed reinstall retained owner and selected engine")


def lifecycle_through_panel(gateway, session, app):
    # Unpublishing the app's public port can restart the proxy serving the
    # panel itself. Submit exactly once through the owner's real HTTPS session.
    for action, running in (("stop", False), ("start", True)):
        key = str(uuid.uuid4())
        payload = dict(request_id=key, id=app["id"], action=action)
        ack, _ = gateway.api(PANEL, "nodes/local/lifecycle", payload,
                             session | {"X-Arivo-Task": "1"})
        assert ack == {"accepted": True, "request_id": key}

        def result():
            value, _ = gateway.api(PANEL, "nodes/local/project-result", {"id": key}, session)
            assert value["state"] != "running"
            return value

        value = eventually(result, 45)
        assert value["state"] == "done", value.get("error")
        updated = value["result"]
        assert updated["runtime"]["running"] is running
        assert updated["runtime"]["release"] == app["runtime"]["release"]
        assert updated["publish"] == PUBLISH and updated["domains"] == app["domains"]
        current, _ = gateway.api(PANEL, "nodes/local/projects", headers=session)
        assert next(p for p in current if p["id"] == app["id"])["runtime"]["running"] is running
        jobs, _ = gateway.api(PANEL, "nodes/local/deployment-tasks", headers=session)
        assert [j["state"] for j in jobs if j["id"] == key] == ["done"]
        gateway.panel()
        gateway.stack()
        if running:
            eventually(lambda: gateway.site(cookie=session["Cookie"]))
        else:
            assert_closed(PUBLISH)
    print("ok  lifecycle_through_panel_keeps_session_releases_port_and_restores_site")
    return updated


def managed(panel, credentials, project, options):
    mode = options.mode
    app, gateway = deploy_site(panel, project, mode)
    inactive = "traefik" if mode == "caddy" else "caddy"
    root("test", "!", "-e", "/usr/local/lib/arivo/" + inactive)
    proxy = check_engine(panel, mode, True)
    session = add_panel(panel, gateway, credentials)
    gateway.site(cookie=session["Cookie"])
    gateway.redirects()
    mutate(panel, "bind-domains", id=app["id"], domains=[PANEL_ALIAS], expected=400)
    stack = deploy_stack(panel, project)
    eventually(gateway.stack, 25)
    report=panel.send("panel/diagnose",{"node":"local","id":stack["id"]})
    assert report["type"]=="web"
    assert any(step["labels"]["area"]["key"]=="server.diagnosis.proxy" and step["status"]=="ok" for step in report["items"]),report
    assert any(step["labels"]["area"]["key"]=="server.diagnosis.health" and step["status"]=="ok" for step in report["items"]),report
    external(panel, gateway, project)
    rotate(panel, credentials, stack, gateway)
    root("systemctl", "restart", "arivo-broker.socket")
    assert check_engine(panel, mode, True) == proxy
    session = gateway.login(PANEL, credentials, scoped=mode == "caddy")
    app = lifecycle_through_panel(gateway, session, app)
    if mode == "traefik":
        from lab_route_guard import exercise_guard
        from lab_route_editor import exercise_editor

        with measure("route_ownership"):
            exercise_guard(panel, gateway, project)
        with measure("route_editor"):
            exercise_editor(panel, gateway, app)
    proxy = check_engine(panel, mode, True)
    if mode == "traefik" and os.environ.get("ARIVO_PROXY_REALITY_DIR"):
        from lab_proxy_reality import exercise_reality

        exercise_reality(panel, gateway, project, os.environ["ARIVO_PROXY_REALITY_DIR"])
    echo, unit, backend, rule = deploy_tcp(panel, project)
    initial = [(item, pids(item)) for item in (app, stack)]

    def verify():
        verify_snapshot(panel, gateway, initial, session)

    def https_load(engine):
        processes = {"proxy": check_engine(panel, engine, True)}
        if engine == "traefik":
            processes["bridge"] = pid("arivo-bridge")
        exercise(engine, "https", processes, gateway)

    verify()
    cycle = mode == "caddy"
    if cycle:
        mutate(panel, "route-save", **rule, expected=400)
        assert check_engine(panel, mode, True) == proxy
        https_load("caddy")
        switch(panel, gateway, "traefik", verify, "cancel")
        if os.environ.get("ARIVO_PROXY_TIMEOUT") == "yes":
            switch(panel, gateway, "traefik", verify, "timeout")
        switch(panel, gateway, "traefik", verify, session=session)
        https_load("traefik")

    tcp_cases(panel, gateway, stack, unit, backend, rule, cycle)
    update = rule | {"previous": TCP}
    mutate(panel, "route-save", **(update | {"enabled": False}))
    paused(panel, rule)
    eventually(backend.excluded)
    if cycle:
        # Cancel through the live Caddy trial itself, then explicitly confirm
        # a fresh transition. Keep the older stopped-candidate case above.
        switch(panel, gateway, "caddy", verify, "domain-cancel", session=session)
        paused(panel, rule)
        switch(panel, gateway, "caddy", verify, session=session)
        paused(panel, rule)
        mutate(panel, "route-save", **update, expected=400)
        switch(panel, gateway, "traefik", verify)
        paused(panel, rule)
        backend.excluded()
    # A disabled rule must not steal an alias added after the initial check.
    mutate(panel, "bind-domains", id=stack["id"], domains=[STACK, TCP])
    mutate(panel, "route-save", **update, expected=400)
    assert eventually(lambda: gateway.request(TCP, "/"))[1].strip() == b"web"
    mutate(panel, "bind-domains", id=stack["id"], domains=[STACK])
    mutate(panel, "route-save", **update)
    eventually(backend.probe)
    if cycle:
        mutate(panel, "route-save", **(update | {"enabled": False}))
        switch(panel, gateway, "caddy", verify)
        paused(panel, rule)
    reinstall(options.installer, panel, credentials, mode)
    session = gateway.login(PANEL, credentials)
    verify()
    diagnostics = json.dumps([panel.node("events"), panel.node("projects"), panel.node("proxy")])
    assert all(value not in diagnostics for value in (credentials["password"], panel.token,
               session["Cookie"].split("=", 1)[1], "PRIVATE KEY"))
    if cycle:
        paused(panel, rule)
    else:
        backend.probe()
    root("arivo", "gateway-renew")
    verify()
    print("ok  repeated_certificate_maintenance_keeps_routes_and_application_processes")
    stop_remove(panel, stack)
    stop_remove(panel, app)
    assert_closed(PUBLISH)
    panel.send("panel/access-mode", {"mode": "local"})
    if not cycle:
        assert check_engine(panel, "traefik", True)
        backend.probe()
        print("ok  only the active TCP route remains, TLS data still delivered")
    mutate(panel, "route-delete", host=TCP)
    assert not panel.node("proxy")["routes"]
    stop_remove(panel, echo)
    eventually(lambda: check_engine(panel, mode, False), 25)
    assert not panel.node("domains")
    print("ok  managed routing, pinned trust, conflicts, pause, revalidation and final cleanup")
    if cycle:
        closed_compose_port(panel, project, gateway)


def main():
    require_guest()
    if not __debug__ or not (os.environ.get("ARIVO_LAB_VM") == "yes" or
                             os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"):
        raise SystemExit("Use tests/ci_proxy.sh with assertions enabled in a disposable guest")
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=["none", "caddy", "traefik"])
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--installer")
    group.add_argument("--local-only")
    group.add_argument("--http-ip")
    options = parser.parse_args()
    assert bool(options.installer) == (options.mode != "none")
    panel, credentials = owner(options)
    if options.local_only:
        return
    project = "proxy" + uuid.uuid4().hex[:8]
    main_app = common(panel, project)
    if options.mode == "none":
        no_proxy(panel, main_app, project, options.http_ip)
    else:
        managed(panel, credentials, project, options)
    mutate(panel, "lifecycle", id=main_app["id"], action="stop")
    for suffix in ("", ".web" if options.mode == "none" else ".py", ".yaml"):
        root("unlink", "/srv/arivo/sources/" + project + suffix)


if __name__ == "__main__":
    main()
