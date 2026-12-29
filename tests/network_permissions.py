"""Temporary mTLS agent and restricted test executor for the two network templates."""
import json
import secrets
import socketserver
import struct
import threading
import uuid

from control_scenarios import machine, policy
from http_scenarios import operation


def check_access(case, agent, join):
    owner = case.panel
    plans = []
    secret = secrets.token_hex(24)
    options = dict(interfaces=[dict(interface="wg0", address="10.73.0.1", tcp_busy=False, udp_busy=False)])

    class Broker(socketserver.StreamRequestHandler):
        def handle(self):
            size = self.rfile.read(4)
            if len(size) != 4:
                return
            packet = json.loads(self.rfile.read(struct.unpack(">I", size)[0]))
            op = packet["op"]
            if op == "dns_options":
                result = {"data":options}
            elif op == "deployment_index":
                result = {"data":{}}
            elif op in ["inventory", "network"]:
                result = {"data":[]}
            elif op == "preview":
                cfg = packet["config"]
                plans.append(cfg)
                result = {"data":dict(hash="test", service="app", bind=cfg["bind"], changes=[], missing=[],
                                      deployment_review={"Сервисы":"app","Адреса":", ".join(cfg["domains"]) or "local"})}
            elif op == "deploy":
                cfg = packet["config"]
                result = {"data":dict(config=cfg, runtime=dict(release="a"*32, revision="", targets=[],
                                                              running=True, changed=1))}
            elif op == "check_instance":
                result = {"data":True}
            else:
                result = {"error":"Unsupported fixture operation"}
            raw = json.dumps(result).encode()
            self.wfile.write(struct.pack(">I", len(raw)) + raw)

    sock = str(case.home / "network-templates.sock")
    broker = socketserver.ThreadingUnixStreamServer(sock, Broker)
    threading.Thread(target=broker.serve_forever, daemon=True).start()
    case.addCleanup(broker.server_close)
    case.addCleanup(broker.shutdown)
    join(case.home, case.invite(), "--control")
    with agent(case.home, "--broker", sock):
        node = case.wait_for()["id"]
        def key(zones, templates, **extras):
            rights = policy(targets=[dict(node=node)], zones=zones, rights=["read", "install"],
                            templates=templates, mode="allow", full_spec=True) | extras
            return owner.send("panel/api-keys", dict(action="create", name="network-"+uuid.uuid4().hex[:6], policy=rights))["token"]

        def api(token, name, args, expected=200):
            return machine(owner, token, "control/nodes/"+node+"/"+name, args, expected)

        def mcp(token, op, args, allowed=True):
            rpc = dict(jsonrpc="2.0", id=11, method="tools/call",
                       params=dict(name="node_"+op.replace("-", "_"), arguments=args | dict(node=node)))
            reply = machine(owner, token, "mcp", rpc)["result"]
            assert reply["isError"] != allowed
            if allowed:
                return json.loads(reply["content"][0]["text"])

        zones = ["applications", "network"]
        templates = ["adguard-home", "headscale"]
        both = key(zones, templates)
        vpn = key(zones, ["headscale"])
        limited = key(["applications"], templates)
        scoped = key(zones, templates, targets=[dict(node=node, project="dns")])
        denied = key(["logs"], [])
        assert {t["id"] for t in api(both, "templates", {})} == set(templates)
        assert [t["id"] for t in mcp(vpn, "templates", {})] == ["headscale"]
        assert api(both, "dns-options", {}) == mcp(both, "dns-options", {}) == options
        spec = machine(owner, both, "openapi.json")["paths"]
        schema = spec["/nodes/{node}/deploy"]["post"]["requestBody"]["content"]["application/json"]["schema"]
        assert "confirm" in schema["properties"]["config"]["properties"]["dns"]["required"]
        assert "/nodes/{node}/dns-options" in spec
        for token in [limited, scoped, denied]:
            api(token, "dns-options", {}, 403)
            mcp(token, "dns-options", {}, False)
        base = dict(method="compose", instance="prod", service="app")
        vpn_cfg = base | dict(project="mesh", template="headscale", source="templates/headscale/compose.yaml",
                              port=8080, domains=["mesh.test"])
        acl = dict(interface="wg0", address="10.73.0.1", clients=["10.73.0.12/32"], confirm=True)
        dns_cfg = base | dict(project="dns", template="adguard-home", source="templates/adguard-home/compose.yaml",
                              port=3000, bind=13000, dns=acl, env={"ADMIN_PASSWORD":secret})
        request = operation(config=dns_cfg, preview="test")
        for token in [limited, scoped, denied, vpn]:
            api(token, "preview", dict(config=dns_cfg), 403)
            api(token, "deploy", request, 403)
            mcp(token, "deploy", request, False)
        assert not plans
        for change in [dict(confirm=False), dict(clients=[]), dict(clients=["0.0.0.0/0"])]:
            api(both, "preview", dict(config=dns_cfg | {"dns":acl | change}), 400)
        for override in [dict(domains=[]), dict(publish=18081), dict(bind=13000)]:
            api(vpn, "preview", dict(config=vpn_cfg | override), 400)
        assert not plans
        assert api(both, "preview", dict(config=dns_cfg))["hash"] == "test"
        assert mcp(both, "preview", dict(config=dns_cfg))["hash"] == "test"
        assert api(vpn, "preview", dict(config=vpn_cfg))["hash"] == "test"
        api(denied, "preview", dict(config=vpn_cfg), 403)
        launch = operation(config=vpn_cfg, preview="test")
        answer = mcp(vpn, "deploy", launch)
        assert answer["state"] == "pending" and answer["summary"]["Настройки · Сервисы"]=="app"
        assert answer["summary"]["Настройки · Адреса"]==vpn_cfg["domains"][0]
        owner.send("panel/decision", dict(id=answer["operation_id"], approve=True))
        assert mcp(vpn, "deploy", launch)["state"]=="done"
        check = {"id":"mesh:prod", "release":"a"*32}
        assert mcp(vpn, "verify-instance", check) and api(vpn, "verify-instance", check)
        api(denied, "verify-instance", check, 403)
        mcp(denied, "verify-instance", check, False)
        pending = mcp(both, "deploy", request)
        assert pending["state"] == "pending" and "10.73.0.12/32" in json.dumps(pending["summary"])
        assert secret not in json.dumps(pending)
        assert api(both, "deploy", request, 202)["operation_id"] == pending["operation_id"]
        owner.send("panel/decision", dict(id=pending["operation_id"], approve=True))
        assert api(both, "deploy", request)["state"] == "done"
        assert secret not in json.dumps([owner.send("panel/inbox"), api(both, "projects", {})])
        assert all("dns" not in app for app in api(limited, "projects", {}))
        assert any(app.get("dns") == acl for app in api(both, "projects", {}))
