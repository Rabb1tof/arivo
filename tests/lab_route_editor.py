"""Functional editor acceptance for the disposable managed Traefik suite."""

import base64
import json
import os
import socket
import ssl
import tempfile
import uuid
from contextlib import ExitStack
from pathlib import Path

from lab_proxy_wire import LOOPBACK, PANEL, SITE, TCP, Backend, eventually, tls_socket
from lab_route_guard import authorize, change, free, info, revoked
from lab_route_start import exercise_start
from lab_services import mutate, require_guest, root


def serve(stack, folder, marker):
    unit = "route-" + uuid.uuid4().hex[:12]
    name = unit + ".service"
    port = free(socket.SOCK_STREAM)
    script = "/run/" + unit + ".py"
    path = "/etc/systemd/system/" + name
    for target in (path, script):
        root("test", "!", "-e", target)
        root("test", "!", "-L", target)
    source = Path(__file__).with_name("lab_proxy_service.py")
    root("install", "-m", "0644", str(source), script)
    stack.callback(root, "unlink", script)
    text = (
        "[Unit]\nDescription=Disposable external application\n[Service]\n"
        f"DynamicUser=yes\nStateDirectory={unit}\nNoNewPrivileges=yes\n"
        f"Environment=LABEL={marker} PORT={port}\nExecStart=/usr/bin/python3 -I -B {script}\n"
    )
    file = folder / name
    file.write_text(text)
    root("install", "-m", "0644", str(file), path)
    stack.callback(root, "systemctl", "daemon-reload")
    stack.callback(root, "unlink", path)
    root("systemctl", "daemon-reload")
    root("systemctl", "start", name)
    stack.callback(root, "systemctl", "clean", "--what=state", name)
    stack.callback(root, "systemctl", "stop", name)

    def listening():
        assert LOOPBACK in root("ss", "-H", "-ltn", "sport", "=", ":" + str(port))

    eventually(listening, 10)
    return name, port


def websocket(gateway):
    with tls_socket(gateway.tls, SITE) as sock, sock.makefile("rb") as stream:
        key = base64.b64encode(os.urandom(16)).decode()
        sock.sendall(
            (
                f"GET /tunnel/ws HTTP/1.1\r\nHost: {SITE}\r\nConnection: Upgrade\r\n"
                "Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n"
                f"Sec-WebSocket-Key: {key}\r\n\r\n"
            ).encode()
        )
        assert stream.readline().startswith(b"HTTP/1.1 101 ")
        for line in stream:
            if line == b"\r\n":
                break
        mask = os.urandom(4)
        sock.sendall(b"\x81\x84" + mask + bytes(x ^ y for x, y in zip(mask, b"echo", strict=True)))
        assert stream.read(6) == b"\x81\x04echo"


def draft(target, port, path, **changes):
    return {
        "kind": "http",
        "host": SITE,
        "path": path,
        "target": target,
        "port": port,
        "listen": 0,
        "priority": 60,
        "strip": False,
        "redirect": "",
        "enabled": True,
        "landing": "",
    } | changes


def save(panel, rule, previous=""):
    change(panel, {"op": "save", "id": previous, "rule": rule})
    (entry,) = [r for r in info(panel)["rules"] if r["source"] == "custom" and r["rule"] == rule]
    if previous:
        assert previous == entry["id"]
    return entry["id"]


def toggle(panel, enabled):
    receipt = panel.node(
        "traefik-dashboard-set",
        {"enabled": enabled, "request_id": str(uuid.uuid4()), "expected": not enabled, "confirm": True},
    )
    assert receipt["applied"] and receipt["dashboard"] is enabled
    assert panel.node("proxy")["dashboard"] is enabled


def service(panel):
    def read(path):
        result = panel.node("traefik-dashboard", {"resource": "api", "path": path})
        encoded = json.dumps(result)
        assert not any(
            key in encoded for key in ("X-Arivo", "control-", "127.0.0.1", "arivo-dashboard", "privateKey")
        )
        return result["data"]

    routers = read("/api/http/routers?page=1&per_page=100")
    (entry,) = [
        row
        for row in routers
        if SITE in row.get("rule", "") and "Path(" in row["rule"] and "/api" in row["rule"]
    ]
    name = entry["service"].split("@")[0]
    detail = read("/api/http/services/" + name + "@file")
    assert detail["status"] == "enabled"
    (server,) = detail["loadBalancer"]["servers"]
    assert server["url"].startswith("#")
    assert any(v["status"] == "enabled" for v in read("/api/http/middlewares"))
    return server["url"]


def nested_paths(panel, gateway, target, port):
    # A generated child path must not reach an unrelated catch-all after
    # the Compose stack has stopped, even while the parent remains active.
    from lab_remove_instance import projects, remove

    project = "routes" + uuid.uuid4().hex[:8]
    host = project + ".test"
    key = project + ":prod"
    assert key not in projects(panel)

    def serve_file(command):
        return {"image": "arivo-test:local", "pull_policy": "never", "init": True,
                "stop_grace_period": "1s",
                "command": ["/bin/sh", "-ec", command + "; exec /bin/busybox httpd -f -p 8088 -h /tmp"]}

    model = {"services": {
        "front": serve_file("echo front >/tmp/index.html"),
        "worker": serve_file("/bin/busybox mkdir -p /tmp/api/private; echo worker >/tmp/api/private/check"),
    }}
    config = dict(project=project, instance="prod", method="compose", service="front", port=8088,
                  health="/", source="compose.yaml", compose_yaml=json.dumps(model), domains=[host],
                  paths=[{"prefix": "/api/private", "service": "worker", "port": 8088}])
    review = mutate(panel, "preview", config=config)
    mutate(panel, "deploy", config=config, preview=review["hash"])
    match = save(panel, draft(target, port, "/api", host=host, priority=0))
    path = "/api/private/check"
    assert gateway.request(host, path)[1].strip() == b"worker"
    assert json.loads(gateway.request(host, "/api/open")[1])["version"] == "external"
    mutate(panel, "lifecycle", id=key, action="stop")
    for child in ("/api/private", path):
        gateway.request(host, child, 418)
    assert json.loads(gateway.request(host, "/api/private-other")[1])["version"] == "external"
    gateway.panel()
    mutate(panel, "lifecycle", id=key, action="start")
    assert gateway.request(host, path)[1].strip() == b"worker"
    mutate(panel, "lifecycle", id=key, action="stop")
    remove(panel, projects(panel)[key], True)
    assert json.loads(gateway.request(host, path)[1])["version"] == "external"
    change(panel, {"op": "delete", "id": match})
    print("ok  a paused Compose path never reached its broader external route, start and removal restored routing")


def exercise_editor(panel, gateway, app):
    require_guest()
    assert __debug__ and info(panel)["network_enabled"] and not info(panel)["dashboard"]
    with tempfile.TemporaryDirectory() as work, ExitStack() as stack:
        web, port = serve(stack, Path(work), "external")
        tls, private = serve(stack, Path(work), "echo")
        web_id = authorize(panel, "systemd:" + web, port)
        stack.callback(revoked, panel, web_id)
        nested_paths(panel, gateway, "grant:" + web_id, port)
        tls_id = authorize(panel, "systemd:" + tls, private)
        stack.callback(revoked, panel, tls_id)
        cert = root("cat", "/var/lib/" + tls.removesuffix(".service") + "/echo.crt")
        echo = Backend(private, cert)
        echo.probe(direct=True)
        sni = draft("grant:" + tls_id, private, "", kind="sni", host=TCP, priority=0)
        passthrough = save(panel, sni)
        eventually(echo.probe)
        gateway.panel()
        gateway.site()
        change(panel, {"op": "save", "id": "", "rule": sni | {"host": SITE}}, "server.node_routes.sni")
        change(panel, {"op": "save", "id": "", "rule": sni | {"host": PANEL}}, "server.node_routes.panel")
        change(
            panel,
            {"op": "save", "id": "", "rule": sni | {"kind": "udp", "host": "", "listen": 443}},
            "server.node_routes.http3",
        )
        with socket.socket() as busy:
            busy.bind((LOOPBACK, 0))
            busy.listen()
            change(
                panel,
                {
                    "op": "save",
                    "id": "",
                    "rule": sni | {"kind": "tcp", "host": "", "listen": busy.getsockname()[1]},
                },
                "server.checks.public_busy",
            )
        tunnel = draft("grant:" + web_id, port, "/tunnel", strip=True)
        tunnel_id = save(panel, tunnel)
        websocket(gateway)
        assert json.loads(gateway.request(SITE, "/tunnel/ready")[1])["version"] == "external"
        assert json.loads(gateway.request(SITE, "/tunnel2")[1])["version"] == "v1"
        change(panel, {"op": "save", "id": "", "rule": tunnel}, "server.node_routes.duplicate")
        change(
            panel,
            {"op": "save", "id": "", "rule": tunnel | {"path": "/tunnel/private"}},
            "server.node_routes.priority",
        )
        websocket(gateway)
        gateway.panel()
        echo.probe()

        api = draft("grant:" + web_id, port, "/api")
        rule = save(panel, api)
        assert json.loads(gateway.request(SITE, "/api/test")[1])["version"] == "external"
        assert json.loads(gateway.request(SITE, "/apix")[1])["version"] == "v1"
        toggle(panel, True)
        original = service(panel)
        assert app["port"] > 0
        local = draft("app:" + app["id"], app["port"], "/api")
        plan = panel.node(
            "traefik-plan",
            {"revision": info(panel)["revision"], "change": {"op": "save", "id": rule, "rule": local}},
        )
        redirect = draft("", 0, "/legacy", redirect="/new")
        redir = save(panel, redirect)
        headers, _ = gateway.request(SITE, "/legacy/deep?q=ignored", 302)
        assert headers["Location"] == f"https://{SITE}/new"
        stale = {key: plan[key] for key in ("plan", "expires", "change", "revision")}
        mutate(panel, "traefik-apply", **stale, confirm=True, expected=400)
        assert service(panel) == original
        change(panel, {"op": "delete", "id": redir})
        save(panel, local, rule)
        assert json.loads(gateway.request(SITE, "/api/test")[1])["version"] == "v1"
        current = service(panel)
        assert current != original and current.endswith(":" + str(app["port"]))
        gateway.panel()
        gateway.site()

        alias = "dashboard.proxy.test"
        link = draft("", 0, "", host=alias, kind="dashboard", priority=0)
        exercise_start(panel, save(panel, link))
        gateway.detached(alias, b"traefik-dashboard")
        gateway.site()
        alias_id = save(panel, link)
        assert str(uuid.UUID(alias_id)) == alias_id
        destination = f"https://{PANEL}/#traefik-dashboard/local/{alias_id}"
        (bound,) = [row for row in info(panel)["rules"] if row["id"] == alias_id]
        assert bound["reachable"] and bound["destination"] == destination
        for listener in (None, 19080):
            for path, method, status in [
                ("/", "GET", 302), ("/ignored?original=discard", "HEAD", 307), ("/api/rawdata", "GET", 302),
            ]:
                headers, _ = gateway.request(alias, path, status, method=method, port=listener)
                assert headers["Location"] == destination
            for path in ("/ignored", "/api/v1/auth/status", "/api/rawdata", "/traefik-frame", "/traefik-read/sub"):
                gateway.request(alias, path, 404, method="POST", body="test", port=listener)
            for path in ("/traefik-read", "/traefik-view"):
                gateway.request(
                    alias, path, 403 if listener is None else 404, method="POST", port=listener,
                    body="{}", headers={"Origin": f"https://{alias}", "Content-Type": "application/json"},
                )
        gateway.request(alias, "/traefik-frame", 403)
        panel.node("traefik-dashboard", {"resource": "site", "id": alias_id, "panel": PANEL}, expected=400)
        panel.node("traefik-dashboard", {"resource": "status", "site": {
            "id": alias_id, "panel": PANEL, "host": alias,
        }}, expected=400)
        toggle(panel, False)
        panel.node("traefik-dashboard", {"resource": "api", "path": "/api/http/routers"}, expected=400)
        gateway.detached(alias, b"traefik-dashboard")
        for listener in (None, 19080):
            try:
                headers, _ = gateway.request(alias, "/", 404, port=listener)
                assert "Location" not in headers
            except (ssl.SSLError, ConnectionResetError):
                assert listener is None
        change(panel, {"op": "delete", "id": alias_id})
        change(panel, {"op": "delete", "id": rule})
        save(panel, tunnel | {"enabled": False}, tunnel_id)
        assert json.loads(gateway.request(SITE, "/tunnel/ready")[1])["version"] == "v1"
        save(panel, tunnel, tunnel_id)
        root("systemctl", "restart", "arivo-traefik.service")
        eventually(lambda: websocket(gateway))
        echo.probe()
        change(panel, {"op": "delete", "id": passthrough})
        echo.excluded()
        echo.probe(direct=True)
        assert root("systemctl", "is-active", tls) == "active"
        gateway.site()
        gateway.panel()
        print(
            "ok  external TLS client, WebSocket paths, stale and conflicting plans, Dashboard "
            "destination and protected domain, editor with Dashboard off and restart"
        )
