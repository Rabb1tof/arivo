"""Real Arivo browser-session handlers and mTLS with a controlled proxy executor."""

import json
import secrets
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from threading import Event
from urllib.request import urlopen

from automation_scenarios import FakeExecutor
from control_scenarios import machine, policy
from http_scenarios import operation
from http_smoke import Panel


class Proxy(FakeExecutor):
    def __init__(self):
        super().__init__()
        self.features.append("network")
        self.enabled = False
        self.started = Event()
        self.finish = Event()
        self.observed = []

    def response(self, msg):
        if msg["op"] != "network":
            return super().response(msg)
        action, data = msg["action"], msg["data"]
        if action == "network-rollback-log" and data == {"labels": True}:
            return []  # The periodic outbox read is independent of route access.
        self.observed.append((action, data))
        if action == "traefik-routes":
            return {
                "revision": "a" * 64,
                "rules": [],
                "dashboard": self.enabled,
                "running": True,
                "grants": [],
                "apps": [],
                "listeners": [],
                "network_enabled": True,
            }
        if action == "traefik-plan":
            return {"revision": "a" * 64, "plan": "b" * 64, "change": data["change"], "blocked": []}
        if action == "traefik-apply":
            self.actions.append(action)
            return {"applied": True, "revision": "c" * 64}
        if action == "traefik-dashboard-set":
            if not data["confirm"] or data["expected"] != self.enabled:
                raise ValueError("state changed")
            self.enabled = data["enabled"]
            self.actions.append(action)
            return {"applied": True, "dashboard": self.enabled, "request_id": data["request_id"]}
        if action == "traefik-dashboard" and self.enabled:
            if data["resource"] == "status":
                return {"dashboard": True, "private": "hidden"}
            if data["resource"] == "chunk":
                return {"bytes": "tampered"}
            if data.get("path") == "/api/version":
                self.started.set()
                if not self.finish.wait(12):
                    raise ValueError("fixture deadline")
                return {"next": 1, "data": {"Version": "3.8.3"}}
            return {
                "next": 1,
                "data": [
                    {"name": "control-x@file", "rule": "hidden"},
                    {
                        "name": "site@file",
                        "provider": "file",
                        "status": "enabled",
                        "headers": {"token": "hidden"},
                        "rule": "Host(`site.test`)",
                        "entryPoints": ["secure"],
                    },
                ],
            }
        raise ValueError("not available")


def check_dashboard(case, agent, join):
    owner = case.panel
    with urlopen(owner.base + "/traefik-frame", timeout=5) as shell:
        policy_header = shell.headers["content-security-policy"]
        assert "sandbox allow-scripts" in policy_header and "allow-same-origin" not in policy_header
        assert "connect-src 'none'" in policy_header and "frame-ancestors 'self'" in policy_header
        assert shell.headers["x-frame-options"] == "SAMEORIGIN"
        assert "Authorization" not in shell.read().decode()
    with ExitStack() as stack:

        def start(name, control):
            folder = case.home / name
            folder.mkdir(mode=0o700)
            fixture = Proxy()
            endpoint = str(folder / "proxy.sock")
            listener = fixture.start(endpoint)
            stack.callback(listener.server_close)
            stack.callback(listener.shutdown)
            join(folder, case.invite(name, control=control, updates=False), *(["--control"] if control else []))
            stack.enter_context(agent(folder, "--broker", endpoint))
            info = case.wait_for(name)
            assert info["traefik_routes"] is True
            return info["id"], fixture

        node, backend = start("route-edge", True)
        other, observer = start("viewer-edge", False)
        path = "nodes/" + node + "/"
        view = "traefik-dashboard"
        status = {"resource": "status"}
        setup = operation(enabled=True, expected=False, confirm=True)
        read = policy(targets=[{"node": node}], zones=["network"], rights=["read"], mode="allow")

        def member(name, access, role):
            invite = owner.send(
                "panel/team", {"action": "invite", "name": name, "role": role, "policy": access}
            )
            client = Panel(owner.base)
            client.token = client.send(
                "auth/join", {"name": name, "code": invite["code"], "password": secrets.token_urlsafe(27)}
            )["token"]
            return client

        viewer = member("viewer-edge-test", read, "viewer")
        editor = member("editor-edge-test", read | {"rights": ["read", "change"]}, "operator")
        token = owner.send("panel/api-keys", {"action": "create", "name": "dashboard-denied", "policy": read})[
            "token"
        ]
        for action, args in [(view, status), (view, {"resource": "script"}), (view + "-set", setup)]:
            Panel(owner.base).send(path + action, args, 401)
            machine(owner, token, "control/" + path + action, args, 403)
            rpc = {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": "node_" + action.replace("-", "_"), "arguments": dict(node=node, **args)},
            }
            assert machine(owner, token, "mcp", rpc)["result"]["isError"]
        owner.send("nodes/" + other + "/" + view, status, 400)
        viewer.send("nodes/" + other + "/" + view, status, 403)
        viewer.send("nodes/local/" + view, status, 403)
        assert not observer.observed, [name for name, _ in observer.observed]
        assert not backend.enabled
        owner.send(path + view, status, 400)
        for client in (viewer, editor):
            client.send(path + view + "-set", setup, 403)
        owner.send(path + view + "-set", {"enabled": True}, 400)
        attempted = len(backend.observed)
        owner.send(path + view + "-set", setup | {"headers": {"Cookie": "not-dispatched"}}, 400)
        assert len(backend.observed) == attempted
        result = owner.send(path + view + "-set", setup)
        assert result["dashboard"] and owner.send(path + view + "-set", setup) == result
        ticket = {"dashboard": True, "payload": setup}
        viewer.send(path + "traefik-result", ticket, 403)
        receipt = owner.send(path + "traefik-result", ticket)
        assert receipt["state"] == "done" and receipt["result"] == result
        assert (
            owner.send(path + "traefik-result", ticket | {"payload": setup | {"enabled": False}})["state"]
            == "unknown"
        )
        assert backend.actions == [view + "-set"] and backend.enabled
        assert viewer.send(path + view, status) == {"dashboard": True}
        data = viewer.send(path + view, {"resource": "api", "path": "/api/http/routers"})
        assert "hidden" not in json.dumps(data) and [r["name"] for r in data["data"]] == ["site@file"]
        count = len(backend.observed)
        for invalid in [
            {"resource": "api", "path": "/api/rawdata"},
            {"resource": "chunk", "part": 1},
            {"resource": "api", "path": "https://elsewhere.test/"},
            {"resource": "status", "url": "private"},
        ]:
            viewer.send(path + view, invalid, 400)
        assert len(backend.observed) == count
        viewer.send(path + view, {"resource": "script"}, 400)
        view_state = viewer.send(path + "traefik-routes")
        assert not any(view_state[k] for k in ("can_edit", "can_dashboard", "can_grant", "can_delete"))
        assert editor.send(path + "traefik-routes")["can_edit"] is True
        assert owner.send(path + "traefik-routes")["can_dashboard"] is True
        review = {"revision": "a" * 64, "change": {"op": "save", "id": "", "rule": {"kind": "http"}}}
        viewer.send(path + "traefik-plan", review, 403)
        for change in [
            {"op": "grant"},
            {"op": "revoke"},
            {"op": "delete"},
            {"op": "save", "rule": {"kind": "dashboard"}},
        ]:
            editor.send(path + "traefik-plan", {"change": change}, 403)
        preview = editor.send(
            path + "traefik-plan", review | {"context": {"node": other, "owner": True, "domain": "wrong"}}
        )
        context = backend.observed[-1][1]["context"]
        assert context == {"owner": False, "node": node, "domain": ""}
        save = operation(**review, plan=preview["plan"], expires=10, confirm=True)
        viewer.send(path + "traefik-apply", save, 403)
        result = editor.send(path + "traefik-apply", save)
        assert result["applied"]
        viewer.send(path + "traefik-result", {"payload": save}, 403)
        assert editor.send(path + "traefik-result", {"payload": save})["result"] == result
        assert backend.actions == [view + "-set", "traefik-apply"]
        assert all(
            value not in json.dumps(backend.observed) for value in (owner.token, editor.token, viewer.token)
        )
        # A logout during a request must also block that pending response.
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(viewer.send, path + view, {"resource": "api", "path": "/api/version"}, 403)
            try:
                assert backend.started.wait(8)
                viewer.send("auth/logout")
            finally:
                backend.finish.set()
            pending.result(timeout=12)
        viewer.send(path + view, status, 401)
        owner.send(path + view + "-set", operation(enabled=False, expected=True, confirm=True))
        editor.send(path + view, status, 400)
        assert not owner.send(path + "traefik-routes")["dashboard"]
        assert not observer.observed, [name for name, _ in observer.observed]
