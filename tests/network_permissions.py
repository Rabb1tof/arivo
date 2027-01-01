"""Temporary mTLS agent and controlled executor for template permissions."""
import json
import secrets
import socketserver
import struct
import threading
import time
import uuid

from control_scenarios import machine, policy
from http_scenarios import operation


def check_access(case, agent, join):
    owner = case.panel
    plans = []
    image = {"current": "sha256:" + "1" * 64, "next": "sha256:" + "2" * 64}
    writes = []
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
                if cfg.get("image_tag"):
                    result["data"].update(hash=image["current"][7:], template_pins=[dict(
                        service="app", reference="corentinth/it-tools:" + cfg["image_tag"],
                        config=image["current"], manifest=image["current"])])
            elif op == "deploy":
                cfg = packet["config"]
                if cfg.get("image_tag"):
                    image["config"] = cfg
                    writes.append(cfg["image_tag"])
                result = {"data":dict(config=cfg, runtime=dict(release="a"*32, revision="", targets=[],
                                                              running=True, changed=1))}
            elif op == "recipe_update":
                req = packet["request"]
                tag = req.get("image_tag", image["config"]["image_tag"])
                if req.get("approval"):
                    writes.append(tag)
                    result = {"data":dict(config=image["config"] | {"image_tag":tag},
                                          runtime=dict(release="b"*32, revision="", targets=[],
                                                       running=True, changed=2))}
                else:
                    row = {"service":"app","from":"corentinth/it-tools:1.2.3",
                           "to":"corentinth/it-tools:" + tag,"current_digest":image["current"],
                           "next_digest":image["next"], "change":"tag" if req.get("image_tag") else "digest"}
                    result = {"data":dict(id=req["id"], template="it-tools", release="a"*32,
                                         proposed_tag=req.get("image_tag"), services=[row],
                                         expires=req.get("review_expires", int(time.time()) + 600),
                                         plan=image["next"][7:], changed=True, blocked=[], legacy=False,
                                         major=False, unknown_version=tag=="latest", selection_only=False)}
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

        # Both HTTP and MCP go through the live agent and the same approval.
        # The controlled executor changes its candidate between two reads.
        granted = key(["applications","updates"], ["it-tools"])
        other = key(["applications","updates"], ["headscale"])
        no_plan = key(["updates"], ["it-tools"], rights=["install"])
        assert machine(owner, granted, "control/capabilities")["targets"][0]["template_image_tags"]
        for action in ("preview", "deploy", "template-plan", "template-apply"):
            fields = spec["/nodes/{node}/"+action]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]
            if action in ("preview", "deploy"):
                fields = fields["config"]["properties"]
            assert fields["image_tag"]["type"]=="string"
            if action == "template-apply":
                assert "unknown_version" in fields["approval"]["properties"]
        config = base | dict(project="tools", template="it-tools", source="templates/it-tools/compose.yaml",
                             port=80, image_tag="1.2.3")
        preview = mcp(granted, "preview", dict(config=config))
        assert preview["template_pins"][0]["config"] == image["current"]
        deploy = operation(config=config, preview=preview["hash"])
        api(other, "deploy", deploy, 403)
        mcp(other, "deploy", deploy, False)
        pending = api(granted, "deploy", deploy, 202)
        assert "corentinth/it-tools:1.2.3" in json.dumps(pending["summary"])
        assert image["current"] in json.dumps(pending["summary"])
        owner.send("panel/decision", dict(id=pending["operation_id"], approve=True))
        assert writes == ["1.2.3"]

        choice = dict(id="tools:prod", image_tag="1.2.4")
        api(other, "template-plan", choice, 403)
        mcp(other, "template-plan", choice, False)
        api(granted, "template-plan", choice | dict(review_expires=1), 403)
        mcp(granted, "template-plan", choice | dict(review_expires=1), False)
        def propose(args):
            preview = api(granted, "template-plan", args)
            assert mcp(granted, "template-plan", args)["plan"] == preview["plan"]
            return operation(**args, approval=dict(plan=preview["plan"], expires=preview["expires"], confirm=True))
        # An omitted selector can update the digest behind the installed tag.
        # A previous plan obtained under another grant cannot approve it.
        same_tag = propose({"id":choice["id"]})
        api(no_plan, "template-apply", same_tag, 403)
        mcp(no_plan, "template-apply", same_tag, False)
        pending = api(granted, "template-apply", same_tag, 202)
        assert pending["expires"] == same_tag["approval"]["expires"]
        details = json.dumps(pending["summary"])
        assert details.count("corentinth/it-tools:1.2.3") == 2
        assert image["current"] in details and image["next"] in details
        image["next"] = "sha256:" + "4" * 64
        owner.send("panel/decision", dict(id=pending["operation_id"], approve=True), 400)
        assert writes == ["1.2.3"]
        change = propose(choice)
        for token in [other, no_plan]:
            api(token, "template-apply", change, 403)
            mcp(token, "template-apply", change, False)
        api(granted, "template-apply", propose(choice | {"image_tag":"latest"}), 400)
        pending = mcp(granted, "template-apply", change)
        assert pending["state"] == "pending" and pending["expires"] == change["approval"]["expires"]
        assert image["next"] in json.dumps(pending["summary"])
        assert "corentinth/it-tools:1.2.4" in json.dumps(pending["summary"])
        assert secret not in json.dumps(pending)
        image["next"] = "sha256:" + "3" * 64
        owner.send("panel/decision", dict(id=pending["operation_id"], approve=True), 400)
        assert writes == ["1.2.3"]
        change = propose(choice)
        pending = api(granted, "template-apply", change, 202)
        assert image["next"] in json.dumps(pending["summary"])
        owner.send("panel/decision", dict(id=pending["operation_id"], approve=True))
        saved = mcp(granted, "template-apply", change)
        assert saved["state"] == "done" and saved["result"]["image_tag"] == "1.2.4"
        assert saved["result"]["release"] == "b"*32
        assert writes == ["1.2.3", "1.2.4"]
