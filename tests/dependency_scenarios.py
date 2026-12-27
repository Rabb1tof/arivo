"""Real HTTP/MCP queue and loopback agent. Git plumbing has separate real repository tests."""
import json
import socketserver
import sqlite3
import struct
import threading
import uuid

from control_scenarios import machine, policy
from http_scenarios import operation


def check_delegation(case, agent, join):
    owner = case.panel
    changes = [dict(source="requirements.txt", name="example", version="1.0", target="1.1")]
    query = dict(id="shop:prod", release="f"*32, artifact="1"*40, base="main", changes=changes)
    approval = dict(repo="https://git.example.test/team/shop", files=["requirements.txt"],
                    plan="9"*64, branch="arivo-deps-"+"1"*20)
    review = dict(id=query["id"], artifact=query["artifact"], base=query["base"], release=query["release"],
                  approval=approval, provider="gitea", installation="https://git.example.test/",
                  diff=[dict(path="requirements.txt", lines=[
                      dict(name="example", field="==", before="1.0", after="1.1")])])
    answer = dict(branch=approval["branch"], commit="2"*40, verified=True, base_current=True)
    identity = dict(login="fixture", token=uuid.uuid4().hex)
    sent = []

    class Broker(socketserver.StreamRequestHandler):
        def handle(self):
            size = self.rfile.read(4)
            if len(size) != 4:
                return
            packet = json.loads(self.rfile.read(struct.unpack(">I", size)[0]))
            op = packet["op"]
            if op == "dependency_edit":
                sent.append(packet)
                result = {"data": answer if packet["publish"] else review}
            elif op == "lifecycle":
                result = {"data": dict(config=config, runtime=runtime)}
            elif op == "deployment_index":
                result = {"data": {}}
            elif op in ["inventory", "network"]:
                result = {"data": []}
            else:
                result = {"error": "Unsupported fixture operation"}
            raw = json.dumps(result).encode()
            self.wfile.write(struct.pack(">I", len(raw)) + raw)

    sock = str(case.home / "dependency.sock")
    broker = socketserver.ThreadingUnixStreamServer(sock, Broker)
    threading.Thread(target=broker.serve_forever, daemon=True).start()
    case.addCleanup(broker.server_close)
    case.addCleanup(broker.shutdown)
    join(case.home, case.invite(), "--control")
    with agent(case.home, "--broker", sock):
        node = case.wait_for()["id"]
        config = dict(project="shop", instance="prod", method="systemd", repo=approval["repo"],
                      branch="main", source="worker.sh", build="private-build", start="private-command",
                      connections={"git":"private-source"},env={"PRIVATE_VARIABLE":"fixture"})
        runtime = dict(release=query["release"], revision=query["artifact"], targets=[],
                       running=True, changed=1)
        with sqlite3.connect(case.home / "arivo.sqlite") as db:
            db.execute("INSERT INTO kv VALUES(?,?)", ("instance:shop:prod", json.dumps(dict(config=config, runtime=runtime))))

        def key(zones, **kwargs):
            access = policy(targets=[dict(node=node)], zones=zones, rights=["read", "change"],
                            mode="allow", full_spec=True) | kwargs
            return owner.send("panel/api-keys", dict(action="create", name="deps-"+uuid.uuid4().hex[:6], policy=access))["token"]

        def api(token, op, args, expected=200):
            return machine(owner, token, "control/nodes/"+node+"/dependency-"+op, args, expected)

        def mcp(token, op, args):
            payload = dict(jsonrpc="2.0", id=7, method="tools/call",
                           params=dict(name="node_dependency_"+op, arguments=args | dict(node=node)))
            return machine(owner, token, "mcp", payload)["result"]

        # A lifecycle change returns the same instance as the project list.
        # Neither path grants access to the owner's deployment settings.
        operator=key(["applications"])
        endpoint="control/nodes/"+node+"/"
        restart=operation(id="shop:prod",action="restart")
        result=machine(owner,operator,endpoint+"lifecycle",restart)
        assert result["state"]=="done" and result["result"]["id"]=="shop:prod"
        listing=machine(owner,operator,endpoint+"projects",{})
        assert listing and listing[0]["id"]=="shop:prod"
        for item in [result["result"],listing[0]]:
            assert not set(item).intersection({"connections","env","variables","build","start","compose_yaml","dns"})
        assert owner.send("nodes/"+node+"/projects")[0]["start"]=="private-command"

        zones = ["integrations", "dependencies", "git-write"]
        reader = key(zones[:2])
        writer = key(zones)
        denied = key(zones, rules=[dict(operation="node.dependency-branch-plan", node=node, resource="shop:prod", mode="deny")])
        scoped = key(zones, targets=[dict(node=node, project="shop", instance="prod")])
        body = operation(**query, confirm=True, approval=approval)
        contract = machine(owner, writer, "openapi.json")["paths"]
        op = contract["/nodes/{node}/dependency-branch"]["post"]
        assert op["x-requires-confirmation"] and op["tags"] == ["git-write"]
        schema = op["requestBody"]["content"]["application/json"]["schema"]
        assert not schema["additionalProperties"] and "write" not in schema["properties"]
        assert set(schema["required"]) >= {"approval", "confirm", "changes", "request_id"}
        for token in [denied, scoped, key(["dependencies", "git-write"])]:
            api(token, "branch-plan", query, 403)
            api(token, "branch", body, 403)
            assert mcp(token, "branch_plan", query)["isError"]
        api(reader, "branch", body, 403)
        assert mcp(reader, "branch", body)["isError"]
        assert not sent
        assert api(reader, "branch-plan", query) == review
        assert json.loads(mcp(writer, "branch_plan", query)["content"][0]["text"]) == review
        api(writer, "branch", body | {"write":identity}, 400)
        api(writer, "branch", body | {"approval":approval | dict(branch="main")}, 400)
        assert not any(packet["publish"] for packet in sent)
        pending = json.loads(mcp(writer, "branch", body)["content"][0]["text"])
        assert pending["state"] == "pending" and pending["summary"] == {"git_change":review}
        assert api(writer, "branch", body, 202) == pending
        decision = dict(id=pending["operation_id"], approve=True)
        machine(owner, writer, "control/panel/decision", decision, 403)
        owner.send("panel/decision", decision, 400)
        owner.send("panel/decision", decision | {"confirm":True, "write":identity})
        completed = api(writer, "branch", body)
        assert completed["state"] == "done" and completed["result"] == answer
        assert [p["data"].get("write") for p in sent if p["publish"]] == [identity]
        assert all("write" not in p["data"] for p in sent if not p["publish"])
        assert identity["token"] not in json.dumps([completed, owner.send("panel/inbox")])
        for home in [case.home, case.hub_home]:
            for path in home.glob("arivo.sqlite*"):
                assert identity["token"].encode() not in path.read_bytes()
