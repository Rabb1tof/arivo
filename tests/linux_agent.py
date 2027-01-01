"""Loopback mTLS against a fixed broker, with no system account access."""
import json
import socketserver
import struct
import threading
import time

from control_scenarios import machine, policy
from http_scenarios import operation


class LinuxFixture:
    def test_linux_accounts_are_separate_from_ssh_and_always_need_approval(self):
        from agent_scenarios import agent, join

        class Broker(socketserver.StreamRequestHandler):
            def handle(self):
                size = self.rfile.read(4)
                if len(size) != 4:
                    return
                packet = json.loads(self.rfile.read(struct.unpack(">I", size)[0]))
                result = {"error": "no host services"}
                if packet.get("op") == "deploy_tools":
                    result = {"data": {"tools": [{"kind":"compose", "providers":[
                        "docker-compose-plugin","docker-compose-v2","docker-compose"]}]}}
                if packet.get("op") == "linux_accounts":
                    action, data = packet["action"], packet["data"]
                    delete = data.get("action") == "group-delete"
                    reply = dict(object="sample", name="sample", number=20001,
                                 summary="Remove group" if delete else "Create group",
                                 notice="Confirmed action", prepared=self.server.prepared,
                                 plan="reviewed", operation="linux-account-delete" if delete else "linux-account-apply")
                    if data.get("name") == "retired":
                        reply.update(object="retired", name="retired", previous_gid=20000,
                                     summary="Recreate retired · 20000 → 20001", notice="Check name-based rules")
                    if action == "linux-accounts":
                        result = {"data": {"users": [], "groups": [{"group": "sample", "gid": 20001}]}}
                    elif action == "linux-account-plan":
                        result = {"data": reply}
                    elif action == reply["operation"]:
                        self.server.writes += 1
                        result = {"data": reply | {"applied": True, "ok": True}}
                payload = json.dumps(result).encode()
                self.wfile.write(struct.pack(">I", len(payload)) + payload)

        sock = str(self.home / "accounts.sock")
        listener = socketserver.ThreadingUnixStreamServer(sock, Broker)
        listener.prepared = int(time.time())
        listener.writes = 0
        thread = threading.Thread(target=listener.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(listener.server_close)
        self.addCleanup(listener.shutdown)
        join(self.home, self.invite("edge"), "--control")
        with agent(self.home, "--broker", sock):
            node = self.wait_for()["id"]
            path = "control/nodes/" + node + "/linux-account"

            def issue(name, rights, zone="linux-accounts", project=""):
                return self.panel.send("panel/api-keys", dict(action="create", name=name,
                    policy=policy(targets=[dict(node=node, project=project)], zones=[zone],
                                  rights=rights, mode="allow")))["token"]

            def mcp(key, method, **kwargs):
                rpc = dict(jsonrpc="2.0", id=11, method="tools/call",
                           params=dict(name="node_linux_account" + method, arguments=kwargs | {"node": node}))
                return machine(self.panel, key, "mcp", rpc)["result"]

            ssh = issue("ssh", ["read", "change"], "ssh")
            scoped = issue("project", ["read", "change"], project="store")
            view = issue("view", ["read"])
            change = issue("editor", ["read", "change"])
            remove = issue("remove", ["read", "delete"])
            write_only = issue("unreviewed", ["change"])
            for key in [ssh, scoped, write_only]:
                machine(self.panel, key, path+"s", {}, 403)
                self.assertTrue(mcp(key, "s")["isError"])
            for key in [view, change, remove]:
                self.assertFalse(mcp(key, "s")["isError"])
                self.assertEqual(machine(self.panel, key, path+"s", {})["groups"][0]["gid"], 20001)
            body = dict(action="group-create", name="sample")
            plan = machine(self.panel, view, path+"-plan", body)
            req = dict(plan=plan["plan"], confirm=True, prepared=plan["prepared"])
            for key in [ssh, scoped, write_only, view, remove]:
                machine(self.panel, key, path+"-apply", operation(**body, **req), 403)
            machine(self.panel, change, path+"-apply", operation(**body, **(req | {"plan": "changed"})), 400)
            machine(self.panel, change, path+"-apply", operation(action="group-delete", name="sample", **req), 400)
            pending = machine(self.panel, change, path+"-apply", operation(**body, **req), 202)
            self.assertEqual(pending["state"], "pending")
            self.assertEqual(pending["summary"]["Операция Linux"], "Create group")
            self.assertFalse(listener.writes)
            self.panel.send("panel/decision", dict(id=pending["operation_id"], approve=True))
            self.assertEqual(listener.writes, 1)
            events = machine(self.panel, view, path+"s", {})["audit"]
            self.assertEqual(events[0]["login"], "editor")
            delete = operation(action="group-delete", name="sample", **req)
            self.assertTrue(mcp(remove, "_delete", **delete)["isError"])
            delete["confirm_name"] = "sample"
            self.assertTrue(mcp(change, "_delete", **delete)["isError"])
            result = mcp(remove, "_delete", **delete)
            self.assertFalse(result["isError"])
            self.assertEqual(listener.writes, 1)
            self.panel.send("panel/decision", dict(id=delete["request_id"], approve=True))
            self.assertEqual(listener.writes, 2)
            schema = machine(self.panel, remove, "openapi.json")["paths"]
            self.assertIn("/nodes/{node}/linux-account-delete", schema)
            self.assertNotIn("/nodes/{node}/linux-account-apply", schema)
            self.assertIn("confirm_name", json.dumps(schema["/nodes/{node}/linux-account-delete"]))

            restored = dict(action="group-create", name="retired")
            fresh = machine(self.panel, view, path+"-plan", restored)
            self.assertEqual(fresh["previous_gid"], 20000)
            for wrong in ({}, {"confirm_name":"other"}):
                refused = operation(**restored, **req, **wrong)
                machine(self.panel, change, path+"-apply", refused, 400)
                self.assertTrue(mcp(change, "_apply", **refused)["isError"])
            self.assertEqual(listener.writes, 2)
            accepted = operation(**restored, **req, confirm_name="retired")
            self.assertFalse(mcp(change, "_apply", **accepted)["isError"])
            self.assertEqual(listener.writes, 2)
            self.panel.send("panel/decision", dict(id=accepted["request_id"], approve=True))
            self.assertEqual(listener.writes, 3)

            # The installer and the wizard must show exactly the packages
            # readable via complete grants on this server, in either order.
            import secrets
            from http_smoke import Panel
            def packages(host, name):
                return policy(targets=[dict(node=host)],zones=["components"],packages=[name])
            groups=[self.panel.send("panel/team",dict(action="group-create", name=package,
                role="viewer",policy=packages(target,package)))["group"]["id"]
                for target,package in [(node,"docker-compose-v2"),("local","docker-compose")]]
            invite=self.panel.send("panel/team",dict(action="invite",name="tools-reviewer",
                role="viewer",groups=groups,policy=packages(node,"docker-compose-plugin")))
            guest=Panel(self.panel.base)
            guest.token=guest.send("auth/join",dict(name="tools-reviewer",code=invite["code"],
                password=secrets.token_urlsafe(20)))["token"]
            tools=guest.send("nodes/"+node+"/package-requirements",dict(method="compose"))
            self.assertEqual(tools["tools"][0]["providers"],["docker-compose-plugin","docker-compose-v2"])
            guest.send("nodes/"+node+"/package-install-plan",dict(component="docker-compose"),403)

    def test_group_and_personal_rights_use_distinct_remote_and_local_targets(self):
        from agent_scenarios import agent, join
        from http_smoke import Panel
        import secrets

        join(self.home, self.invite("edge"), "--control")
        with agent(self.home):
            edge = self.wait_for()["id"]
            group = self.panel.send("panel/team", dict(action="group-create", name="Edge operators",
                role="operator", policy=policy(targets=[dict(node=edge)], zones=["servers"],
                                              rights=["read", "change"], mode="allow")))["group"]
            invite = self.panel.send("panel/team", dict(action="invite", name="reviewer", role="viewer",
                groups=[group["id"]], policy=policy(targets=[dict(node="local", project="store")],
                                                   zones=["applications"])))
            guest = Panel(self.panel.base)
            auth = dict(name="reviewer", password=secrets.token_urlsafe(20))
            guest.token = guest.send("auth/join", auth | dict(code=invite["code"]))["token"]
            nodes = {row["id"]: row for row in guest.send("panel/my-access")["nodes"]}
            self.assertEqual(set(nodes), {"local", edge})
            self.assertNotIn("snapshot", nodes["local"])
            self.assertIn("snapshot", nodes[edge])
            remote = "nodes/" + edge + "/"
            guest.node("projects")
            guest.send(remote + "projects", {}, 403)
            guest.node("save-storage", operation(minutes=5), 403)
            change = guest.send(remote + "save-storage", operation(minutes=5))
            self.assertEqual(change["state"], "done")
            self.assertEqual(guest.send(remote + "storage")["minutes"], 5)
            self.assertEqual(self.panel.node("storage")["minutes"], 1)
            remove = dict(action="group-delete", id=group["id"])
            impact = self.panel.send("panel/team", remove | dict(preview=True))
            self.panel.send("panel/team", remove | dict(confirm=True, plan=impact["plan"]))
            guest.send(remote + "storage", {}, 401)
            guest.token = guest.send("auth/member-login", auth)["token"]
            guest.send(remote + "storage", {}, 403)
            self.assertEqual([r["id"] for r in guest.send("panel/my-access")["nodes"]], ["local"])
