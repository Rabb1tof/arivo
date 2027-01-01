"""A separate unprivileged agent, fixed provider fixture and real mTLS."""
from concurrent.futures import ThreadPoolExecutor
import json
import socketserver
import sqlite3
import struct
import threading
import time
import uuid

from control_scenarios import machine, policy
from http_scenarios import operation


class ServiceClients:
    def test_scoped_clients_owner_only_issuance_and_non_replayable_secret(self):
        from agent_scenarios import agent, join
        secret = "dummy-credential-" + uuid.uuid4().hex
        target = "a"*64
        service = "office:prod"
        ready, released = threading.Event(), threading.Event()

        class Broker(socketserver.StreamRequestHandler):
            def handle(self):
                size = self.rfile.read(4)
                if len(size) != 4:
                    return
                packet = json.loads(self.rfile.read(struct.unpack(">I", size)[0]))
                result = {"error": "Unsupported request"}
                if packet.get("op") == "deployment_index":
                    result = {"data": {}}
                elif packet.get("op") == "client_access":
                    op, data = packet["action"], packet["data"]
                    assert packet["release"] == "b"*32 and data["id"] == service
                    assert secret not in json.dumps(packet)
                    response = dict(id=service, provider="outline", endpoint="office.example.test:18388", local=True)
                    if op == "client-list":
                        result = {"data": response | dict(entries=[dict(kind="key", title="Team", target=target,
                                   state="active", action="revoke-key")])}
                    elif op == "client-plan":
                        action = data["action"]
                        review = dict(operation="client-issue" if action=="issue-key" else "client-revoke",
                                      plan="c"*64, prepared=self.server.prepared, title="Service review",
                                      action=action, recipient="Team", impact="Only approved client")
                        if action == "issue-key":
                            # An older agent has v1 copy and no translation metadata.
                            review.update(title="Выдать ключ Outline", impact=(
                                "Ключ даёт доступ до отзыва. Его получит один раз только владелец, подтвердивший выдачу."))
                        result = {"data": response | review}
                    else:
                        self.server.writes += 1
                        result = {"data": response | dict(ok=True, applied=True, title="Service action")}
                        if op == "client-issue":
                            if data.get("name") == "concurrent":
                                ready.set()
                                released.wait(5)
                            result["data"]["one_time"] = dict(credential=secret, provider="outline",
                                                          id=service, recipient="Team")
                payload = json.dumps(result).encode()
                self.wfile.write(struct.pack(">I", len(payload)) + payload)

        sock = str(self.home / "clients.sock")
        broker = socketserver.ThreadingUnixStreamServer(sock, Broker)
        broker.prepared = int(time.time())
        broker.writes = 0
        threading.Thread(target=broker.serve_forever, daemon=True).start()
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        join(self.home, self.invite(), "--control")
        with agent(self.home, "--broker", sock):
            node = self.wait_for()["id"]
            agent_db = self.home / "arivo.sqlite"
            path = "nodes/" + node + "/"
            fixture = dict(config=dict(project="office", instance="prod", method="compose", service="app",
                               template="outline", source="templates/outline/compose.yaml"),
                           runtime=dict(release="b"*32, running=True, targets=["docker:fixture"], changed=1, revision=""))
            with sqlite3.connect(agent_db) as c:
                c.execute("INSERT INTO kv(k,v) VALUES (?,?)", ("instance:"+service, json.dumps(fixture)))

            def issue(name, rights, zone="clients", project="office", templates=None, rules=None):
                access = policy(targets=[dict(node=node, project=project, instance="prod")],
                                templates=templates or [], zones=[zone], rights=rights, mode="allow", rules=rules or [])
                return self.panel.send("panel/api-keys", dict(action="create", name=name, policy=access))["token"]

            def api(key, op, data, status=200):
                return machine(self.panel, key, "control/" + path + "client-" + op, data, status)

            def tool(key, action, data):
                rpc = dict(jsonrpc="2.0", id=3, method="tools/call",
                           params=dict(name="node_client_"+action, arguments=data | {"node": node}))
                return machine(self.panel, key, "mcp", rpc)["result"]

            def redacted(payload):
                self.assertFalse(secret in json.dumps(payload), "one-time credential leaked")

            read = issue("read", ["read"])
            change = issue("issue", ["read", "change"])
            remove = issue("remove", ["read", "delete"])
            basic = dict(id=service)
            for read_op in ["node.client-list","node.client-plan"]:
                invalid = policy(targets=[dict(node=node,project="office",instance="prod")],
                                 zones=["clients"],rights=["read"],mode="allow",
                                 rules=[dict(operation=read_op,node=node,resource=service,mode="ask")])
                self.panel.send("panel/api-keys",dict(action="create",name="readreview",policy=invalid),400)
            blocked = issue("deny", ["read"], rules=[
                dict(operation="node.client-list", node=node, resource=service, mode="deny")])
            api(blocked, "list", basic, 403)
            self.assertTrue(tool(blocked,"list",basic)["isError"])
            self.assertEqual(self.panel.send("panel/inbox")["decisions"], 0)
            for key in [issue("other", ["read"], project="other"),
                        issue("apps", ["read", "change"], zone="applications"),
                        issue("noreview", ["change"]),
                        issue("recipe", ["read"], templates=["wg-easy"])]:
                api(key, "list", basic, 403)
                self.assertTrue(tool(key, "list", basic)["isError"])
            self.assertEqual(api(read, "list", basic)["entries"][0]["target"], target)
            self.assertFalse(tool(read, "list", basic)["isError"])
            api(read, "list", dict(id="office:test"), 403)
            api(read, "list", basic | dict(url="https://invalid.invalid"), 400)
            schema = machine(self.panel, change, "openapi.json")["paths"]
            self.assertIn("/nodes/{node}/client-issue", schema)
            self.assertNotIn("/nodes/{node}/client-revoke", schema)
            body = basic | dict(action="issue-key", name="Tablet")
            review = api(read, "plan", body)
            self.assertEqual(review["display"]["title"], "Issue an Outline key")
            for tag, title, effect in [("de", "Outline-Schlüssel ausstellen", "einmalig"),
                                       ("ru", "Выдать ключ Outline", "один раз"),
                                       ("en", "Issue an Outline key", "only once")]:
                headers = {"X-Arivo-Language": tag}
                translated = machine(self.panel, read, "control/" + path + "client-plan", body, **headers)
                rpc = dict(jsonrpc="2.0", id=11, method="tools/call",
                           params=dict(name="node_client_plan", arguments=body | {"node": node}))
                reply = machine(self.panel, read, "mcp", rpc, **headers)["result"]
                self.assertFalse(reply["isError"])
                mcp = json.loads(reply["content"][0]["text"])
                for current in (translated, mcp):
                    self.assertEqual(current["display"]["title"], title)
                    self.assertIn(effect, current["display"]["impact"])
                    for name in ("id", "plan", "prepared", "operation", "action", "endpoint", "recipient", "title", "impact"):
                        self.assertEqual(current[name], review[name])
                    redacted(current)
            approved = operation(**body, plan=review["plan"], prepared=review["prepared"], confirm=True)
            api(read, "issue", approved, 403)
            api(remove, "issue", approved, 403)
            api(change, "issue", approved | dict(plan="d"*64), 400)
            api(change, "issue", approved | dict(token="must-not-save"), 400)
            pending = api(change, "issue", approved, 202)
            self.assertEqual(pending["state"], "pending")
            self.assertEqual(pending["summary"]["Адрес"],"office.example.test:18388")
            self.assertEqual(pending["summary"]["Инстанс"],service)
            self.assertEqual(pending["summary"]["Подключение"],"Только на сервере")
            self.assertEqual(pending["summary"]["Действие"], review["title"])
            for tag, title in [("de", "Outline-Schlüssel ausstellen"), ("ru", "Выдать ключ Outline"), ("en", "Issue an Outline key")]:
                view = machine(self.panel, change, "control/operations/" + pending["operation_id"],
                               **{"X-Arivo-Language": tag})
                self.assertEqual(view["summary_display"]["Действие"]["value"], title)
                self.assertEqual(view["summary"], pending["summary"])
                self.assertEqual(view["operation_id"], pending["operation_id"])
                self.assertEqual(view["state"], "pending")
                redacted(view)
            self.assertEqual(broker.writes, 0)
            broker.prepared -= 840
            short = approved | dict(prepared=broker.prepared, request_id=str(uuid.uuid4()))
            expires = api(change, "issue", short, 202)
            self.assertEqual(expires["expires"],broker.prepared+900)
            self.assertLessEqual(expires["expires"]-int(time.time()),60)
            self.panel.send("panel/decision",dict(id=expires["operation_id"],approve=False))
            broker.prepared += 840
            self.assertFalse(broker.writes)
            redacted(pending)
            decision = dict(id=pending["operation_id"], approve=True)
            machine(self.panel, change, "control/panel/decision", decision, 403)
            owner = self.panel.send("panel/decision", decision)
            self.assertTrue(owner["one_time"]["credential"] == secret)
            self.assertEqual(broker.writes, 1)
            self.panel.send("panel/decision", decision, 400)
            status = machine(self.panel, change, "control/operations/" + pending["operation_id"])
            self.assertEqual(status["state"], "done")
            redacted(status)
            redacted(api(change, "issue", approved))
            redacted(tool(change, "issue", approved))
            redacted(self.panel.send("panel/inbox"))
            redacted(self.panel.send(path + "events", {"target": service}))
            revoke = operation(id=service, action="revoke-key", target=target, confirm=True,
                               prepared=review["prepared"], plan=review["plan"])
            self.assertTrue(tool(change, "revoke", revoke)["isError"])
            self.assertTrue(tool(remove, "issue", revoke)["isError"])
            result = tool(remove, "revoke", revoke)
            self.assertFalse(result["isError"])
            self.assertEqual(broker.writes, 1)
            self.panel.send("panel/decision", dict(id=revoke["request_id"], approve=True))
            self.assertEqual(broker.writes, 2)

            # A second browser cannot join the broadcast while the original
            # issuance is in flight, nor recover its secret once complete.
            direct = approved | dict(name="concurrent", request_id=str(uuid.uuid4()))
            with ThreadPoolExecutor(max_workers=1) as pool:
                original = pool.submit(self.panel.send, path+"client-issue", direct)
                try:
                    self.assertTrue(ready.wait(5))
                    redacted(self.panel.send(path+"client-issue", direct, 400))
                finally:
                    released.set()
                self.assertTrue(original.result(timeout=5)["one_time"]["credential"] == secret)
            replay = self.panel.send(path+"client-issue", direct)
            redacted(replay)
            self.assertTrue(replay["repeat"])
            self.assertEqual(broker.writes, 3)
            with sqlite3.connect(agent_db) as c:
                for table in ("operations", "events", "kv"):
                    redacted(str(c.execute("SELECT * FROM " + table).fetchall()))
