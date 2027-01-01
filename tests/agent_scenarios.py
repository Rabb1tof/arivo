"""Independent hub and agent processes, separate databases, real loopback mTLS."""
from contextlib import contextmanager
import json
from pathlib import Path
import socket
import socketserver
import struct
import threading
import subprocess
import tempfile
import time
import unittest

from http_scenarios import BINARY, operation, raw, serve
from client_scenarios import ServiceClients
from linux_agent import LinuxFixture


@contextmanager
def agent(home, *args):
    child = subprocess.Popen([BINARY, "--home", home, "agent", *args], stderr=subprocess.DEVNULL)
    try:
        yield child
    finally:
        child.terminate()
        child.wait(timeout=10)
    assert child.returncode == 0


def join(home, invitation, *flags, accepted=True):
    result = subprocess.run([BINARY, "--home", home, "join", "--yes", *flags],
                            input=invitation + "\n", text=True, capture_output=True, timeout=15)
    assert (result.returncode == 0) == accepted, "unexpected agent registration result"
    assert invitation not in result.stderr + result.stdout


class AgentTests(ServiceClients, LinuxFixture, unittest.TestCase):
    def setUp(self):
        fixture = serve()
        self.panel, code, args = fixture.__enter__()
        self.hub_home = Path(args[-1])
        self.database = self.hub_home / 'arivo.sqlite'
        self.addCleanup(fixture.__exit__, None, None, None)
        self.panel.enroll(code)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.addr = f"127.0.0.1:{sock.getsockname()[1]}"
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)

    def invite(self, name="edge", control=True, updates=True):
        data = self.panel.send("panel/invite", dict(name=name, address=self.addr, local=True,
                                                    control=control, updates=updates))
        self.assertGreater(data["expires"], time.time())
        self.assertEqual(len(data["fingerprint"]), 64)
        return data["code"]

    def wait_for(self, name="edge", online=True):
        deadline = time.monotonic() + 16
        while time.monotonic() < deadline:
            for item in self.panel.send("panel/nodes"):
                if item.get("name") == name and item["online"] == online:
                    if not online or item["snapshot"]["ts"]:
                        return item
            time.sleep(.1)
        self.fail("Timed out waiting for agent state")

    def test_dependency_changes_need_review_and_an_owner_token_over_mtls(self):
        from dependency_scenarios import check_delegation
        check_delegation(self, agent, join)

    def test_private_repository_listing_is_scoped_in_http_and_mcp(self):
        from control_scenarios import machine,policy
        requests=[]
        class Broker(socketserver.StreamRequestHandler):
            def handle(self):
                size=self.rfile.read(4)
                if len(size)!=4:return
                message=json.loads(self.rfile.read(struct.unpack(">I",size)[0]))
                response={"error":"No host services"}
                if message.get("op")=="source_access":
                    requests.append(message)
                    response={"data":{"repositories":[{"name":"team/project","private":True}],"page":2,"more":False}}
                raw=json.dumps(response).encode()
                self.wfile.write(struct.pack(">I",len(raw))+raw)
        sock=str(self.home/"git.sock")
        broker=socketserver.ThreadingUnixStreamServer(sock,Broker)
        threading.Thread(target=broker.serve_forever,daemon=True).start()
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        join(self.home,self.invite(),"--control")
        with agent(self.home,"--broker",sock):
            node=self.wait_for()["id"]
            path="control/nodes/"+node+"/source-access"
            query=dict(action="repositories",id="fixture",page=2,private=True)
            for zone in ("applications","integrations"):
                allowed=zone=="integrations"
                grant=policy(targets=[dict(node=node)],zones=[zone],full_spec=True)
                token=self.panel.send("panel/api-keys",dict(action="create",name=zone,policy=grant))["token"]
                owner_only = [
                    dict(action="save", verify_account=True), dict(action="confirm-host"), dict(action="revoke"),
                    dict(action="usage", id="fixture"), dict(action="prepare-replacement", replace="fixture"),
                    dict(action="verify-replacement", id="fixture"), dict(action="cancel-replacement", id="fixture"),
                    dict(action="switch-replacement", id="fixture", confirm=True),
                ]
                for args in [query, *owner_only]:
                    permitted=allowed and args==query
                    result=machine(self.panel,token,path,args,200 if permitted else 403)
                    packet=dict(jsonrpc="2.0",id=3,method="tools/call",
                                params=dict(name="node_source_access",arguments=dict(node=node,**args)))
                    reply=machine(self.panel,token,"mcp",packet)["result"]
                    self.assertEqual(reply["isError"],not permitted)
                    if permitted:
                        self.assertEqual(json.loads(reply["content"][0]["text"]),result)
                        self.assertEqual(result["repositories"][0]["name"],"team/project")
            self.assertEqual(len(requests),2)
            for record in requests:
                self.assertEqual(record["action"],"repositories")
                self.assertTrue(record["data"]["private"])
                self.assertEqual(record["data"]["page"],2)

    def test_compose_approval_is_local_to_one_authorised_agent_and_never_accepted_by_observers(self):
        from automation_scenarios import FakeExecutor
        from contextlib import ExitStack
        target = dict(project="outside", engine="4"*64, ids=["1"*64,"2"*64])
        query = dict(project=target["project"], selection=target)
        class Review(FakeExecutor):
            reads=0

            def response(self, msg):
                if msg["op"] != "compose_review":
                    return super().response(msg)
                self.reads+=1
                return dict(basis="e"*64,report=dict(source=dict(files=["compose.yaml"]),
                            issues=[],service_files={},members=[dict(id=v,service="api") for v in target["ids"]]))
        with ExitStack() as stack:
            nodes=[]
            for name in ("left","right","watch"):
                work=self.home/name
                work.mkdir(mode=0o700)
                manager=name!="watch"
                engine=Review()
                engine.features.append("compose-link")
                path=str(work/"exec.sock")
                listener=engine.start(path)
                stack.callback(listener.server_close)
                stack.callback(listener.shutdown)
                join(work,self.invite(name,control=manager,updates=False),*(["--control"] if manager else []))
                stack.enter_context(agent(work,"--broker",path))
                node=self.wait_for(name)
                nodes.append(("nodes/"+node["id"]+"/",engine))
            (first,a),(second,b),(observer,o)=nodes
            self.panel.send(observer+"compose-review",query,400)
            self.panel.send(observer+"compose-links",{},400)
            self.assertEqual(o.reads,0)
            review=self.panel.send(first+"compose-review",query)
            self.assertNotIn("e"*64,json.dumps(review))
            claim=dict(**query,token=review["token"],confirm=True)
            self.panel.send(second+"compose-link",operation(**claim),400)
            self.assertEqual(self.panel.send(second+"compose-links")["links"],[])
            result=self.panel.send(first+"compose-link",operation(**claim))
            self.assertTrue(result["linked"])
            self.assertEqual(len(self.panel.send(first+"compose-links")["links"]),1)
            a.features.remove("compose-link")
            self.panel.send(first+"compose-links",{},400)
            self.panel.send(first+"compose-unlink",operation(project="outside",version=result["version"],confirm=True),400)
            a.features.append("compose-link")
            self.assertEqual(len(self.panel.send(first+"compose-links")["links"]),1)
            self.panel.send(first+"compose-unlink",operation(project="outside",version=result["version"],confirm=True))
            self.assertEqual(self.panel.send(first+"compose-links")["links"],[])
            self.assertEqual((a.reads,b.reads),(2,1))

    def test_observer_grants_and_no_measurement_after_the_observer_leaves(self):
        from control_scenarios import machine,policy
        approved=dict(host="example.invalid",port=443,kind="dns",instance="sample:prod",code=0,expected=None)

        # Both remote agents and the controller use the real loopback mTLS path.
        # The target's unprivileged fixture advertises exactly one reserved
        # non-resolving name. The observer never contacts an external service.
        class Broker(socketserver.StreamRequestHandler):
            def handle(self):
                size=self.rfile.read(4)
                if len(size)!=4:return
                data=json.loads(self.rfile.read(struct.unpack(">I",size)[0]))
                value={"data":[approved]} if data.get("op")=="monitor_sites" else {"error":"Fixture has no host services"}
                raw=json.dumps(value).encode()
                self.wfile.write(struct.pack(">I",len(raw))+raw)
        sock=str(self.home/"probe.sock")
        broker=socketserver.ThreadingUnixStreamServer(sock,Broker)
        thread=threading.Thread(target=broker.serve_forever,daemon=True)
        thread.start()
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        join(self.home,self.invite("target"),"--control")
        with agent(self.home,"--broker",sock):
            target=self.wait_for("target")["id"]
            with tempfile.TemporaryDirectory() as tmp:
                join(tmp,self.invite("watcher"),"--control")
                with agent(tmp):
                    watcher=self.wait_for("watcher")["id"]
                    send=lambda op,body,status=200:self.panel.send("panel/probe-"+op,body,status)
                    self.assertEqual(send("options",{"node":target})["sites"],[approved])
                    cfg=dict(node=target,observer=watcher,site=approved,threshold=2,interval=60)
                    send("save",cfg|{"site":approved|{"host":"foreign.invalid"}},400)
                    check=send("save",cfg)
                    request=dict(node=target,id=check["id"],observer=watcher)
                    send("save",cfg,400)
                    self.panel.send("nodes/"+watcher+"/monitor-observe",dict(site=approved),403)
                    self.assertEqual(send("run",request)["state"],"warning")
                    self.assertEqual(send("run",request)["state"],"down")
                    self.assertEqual(send("run",request)["state"],"down")
                    for i,nodes in enumerate([[target],[target,watcher]]):
                        access=policy(targets=[dict(node=n) for n in nodes],zones=["availability"],rights=["read","change"],mode="allow")
                        token=self.panel.send("panel/api-keys",dict(action="create",name="probe"+str(i),policy=access))["token"]
                        visible=machine(self.panel,token,"control/panel/probe-list",dict(node=target))
                        self.assertEqual(len(visible["items"]),i)
                        if not i:
                            machine(self.panel,token,"control/panel/probe-run",operation(**request),403)
                    alerts=self.panel.node("events",dict(kind="alert"))
                    self.assertEqual(len([v for v in alerts if watcher in v["message"] and target in v["message"]]),1)
                self.wait_for("watcher",online=False)
                missing=send("run",request)
                self.assertEqual(missing["state"],"unknown")
                self.assertIsNone(missing["last"]["ok"])
                self.assertTrue(missing["down_since"])
                send("delete",request|dict(confirm=True))

    def test_network_templates_mcp_and_http_require_review(self):
        from network_permissions import check_access
        check_access(self, agent, join)

    def test_dashboard_and_routes_are_scoped_to_the_current_session_and_node(self):
        from dashboard_permissions import check_dashboard
        check_dashboard(self, agent, join)

    def test_migration_state_requires_both_nodes_and_does_not_expose_wire_commands(self):
        import sqlite3
        import uuid
        from control_scenarios import machine, policy
        join(self.home, self.invite("peer"), "--control")
        with agent(self.home):
            target = self.wait_for("peer")["id"]
            self.panel.send("nodes/local/transfer-data", {}, 403)
            self.panel.send("nodes/"+target+"/transfer-data", {}, 403)
            ticket = str(uuid.uuid4())
            row = dict(id=ticket, source="local", targets=[dict(node=target)], instance="shop:spare",
                       mode="move", migration={"source_instance":"shop:prod"}, state="done")
            with sqlite3.connect(self.database) as db:
                db.execute("INSERT INTO kv VALUES(?,?)", ("migration-history-v1", json.dumps([row])))
            def key(servers, zones, rules=None):
                reply = self.panel.send("panel/api-keys", dict(action="create", name=uuid.uuid4().hex,
                    policy=policy(targets=[dict(node=server) for server in servers], zones=zones,
                                  rights=["read","install"] if rules else ["read"], rules=rules or [], full_spec=True)))
                return reply["token"]
            allowed = key(["local",target],["migration"])
            missing = key([target],["migration"])
            normal = key(["local",target],["applications"])
            path = "control/panel/migration-status"
            args = dict(source="local", node=target, id=ticket)
            self.assertEqual(machine(self.panel,allowed,path,args), row)
            for server,blocked in [("local","shop:prod"),(target,"shop:spare")]:
                private = key(["local",target],["migration"],[
                    dict(node=server, operation="panel.migration-"+name, resource=blocked, mode="deny")
                    for name in ("review","start","status")])
                # Only the stored plan determines source and destination for status and start.
                for payload in [args,args | dict(instance="shop:other",as_instance="other")]:
                    machine(self.panel,private,path,payload,403)
                    machine(self.panel,private,"control/panel/migration-start",operation(**payload),403)
                review = dict(source="local",node=target,mode="move",instance="shop:prod",as_instance="spare")
                machine(self.panel,private,"control/panel/migration-review",review,403)
                if server=="local":
                    missing_name=dict(review,instance="shop:prod",as_instance="")
                    machine(self.panel,private,"control/panel/migration-review",missing_name,403)
            unrelated = key(["local",target],["migration"],[
                dict(node=target,operation="panel.migration-status",resource="shop:prod",mode="deny")])
            self.assertEqual(machine(self.panel,unrelated,path,args),row)
            machine(self.panel,allowed,path,args | dict(node="local",source=target),403)
            machine(self.panel,allowed,"control/panel/migration-start",operation(**args),403)
            self.assertEqual(machine(self.panel,normal,"control/panel/placements",{}),[])
            machine(self.panel,normal,"control/panel/placements",{"id":ticket},403)
            for token in [missing,normal]:
                machine(self.panel,token,path,args,403)
            rpc = dict(jsonrpc="2.0",id=3,method="tools/call",
                       params=dict(name="panel_migration_status",arguments=args))
            self.assertFalse(machine(self.panel,allowed,"mcp",rpc)["result"]["isError"])
            for token in [missing,normal]:
                self.assertTrue(machine(self.panel,token,"mcp",rpc)["result"]["isError"])
            for name in ["review","start","status"]:
                path="/panel/migration-"+name
                self.assertIn(path,machine(self.panel,normal,"openapi.json")["paths"])

    def test_remote_map_cross_node_links_and_ssh_confirmation_are_independently_scoped(self):
        from control_scenarios import machine,policy
        ref="a"*32
        servers=[]
        # Real mTLS and request authorization, fixed broker replies. No host files are opened.
        for n in range(2):
            class Broker(socketserver.StreamRequestHandler):
                def handle(self):
                    size=self.rfile.read(4)
                    if len(size)!=4:return
                    packet=json.loads(self.rfile.read(struct.unpack(">I",size)[0]))
                    result={"error":"Fixture has no host services"}
                    if packet.get("op")=="infrastructure":
                        result={"data":{"objects":{ref:{"node":"fake","label":self.server.name,"kind":"instance",
                            "owner":self.server.name+":prod","reference":self.server.name+":prod"}},"links":[],"partial":False}}
                    if packet.get("op")=="ssh_access":
                        action=packet["action"]
                        if action=="ssh-users":
                            result={"data":{"managed":True,"users":[{"user":"testreader","uid":1004,"managed":True,"login":True}]}}
                        elif action=="ssh-access":
                            result={"data":{"user":"testreader","grants":[]}}
                        elif action in ("ssh-plan","ssh-apply"):
                            result={"data":{"user":"testreader","action":"grant","prepared":123,"plan":"reviewed",
                                      "fingerprint":"SHA256:fixture","expires":2000000000,"recovery":"admin","applied":action=="ssh-apply"}}
                            if action=="ssh-apply":self.server.writes+=1
                    raw=json.dumps(result).encode()
                    self.wfile.write(struct.pack(">I",len(raw))+raw)
            sock=str(self.home/("map"+str(n)+".sock"))
            listener=socketserver.ThreadingUnixStreamServer(sock,Broker)
            listener.name="frontend" if n==0 else "database"
            listener.writes=0
            thread=threading.Thread(target=listener.serve_forever,daemon=True)
            thread.start()
            self.addCleanup(listener.server_close)
            self.addCleanup(listener.shutdown)
            servers.append((sock,listener))
        join(self.home,self.invite("frontend"),"--control")
        with agent(self.home,"--broker",servers[0][0]), tempfile.TemporaryDirectory() as tmp:
            a=self.wait_for("frontend")["id"]
            join(tmp,self.invite("database"),"--control")
            with agent(tmp,"--broker",servers[1][0]):
                b=self.wait_for("database")["id"]
                def issue(name,zones,nodes):
                    return self.panel.send("panel/api-keys",dict(action="create",name=name,
                        policy=policy(zones=zones,targets=[dict(node=n) for n in nodes],
                        rights=["read","change"],mode="allow")))["token"]
                first=issue("web",["infrastructure"],[a])
                both=issue("both",["infrastructure","ssh"],[a,b])
                listing={"node":a,"all":True}
                path="control/panel/infrastructure"
                graph=machine(self.panel,both,path,listing)
                self.assertEqual(set(graph["objects"]),{a+"/"+ref,b+"/"+ref})
                self.assertEqual(graph["objects"][a+"/"+ref]["node"],a)
                proposal={"node":a,"other_node":b,"action":"add","from":a+"/"+ref,"to":b+"/"+ref}
                machine(self.panel,first,path+"-link",operation(**proposal),403)
                self.panel.send("panel/infrastructure-link",proposal)
                self.assertNotIn(b,json.dumps(machine(self.panel,first,path,listing)))
                impact=machine(self.panel,both,path,{"node":b,"all":True,"impact":True,
                    "target_type":"instance","target":"database:prod"})
                self.assertEqual(impact["affected"][0]["label"],"frontend")
                api="control/nodes/"+b+"/"
                machine(self.panel,first,api+"ssh-users",{},403)
                self.assertTrue(machine(self.panel,both,api+"ssh-users",{})["managed"])
                for key,allowed in [(first,False),(both,True)]:
                    rpc=dict(jsonrpc="2.0",id=12,method="tools/call",
                             params=dict(name="node_ssh_users",arguments={"node":b}))
                    self.assertEqual(machine(self.panel,key,"mcp",rpc)["result"]["isError"],not allowed)
                request=dict(user="testreader",recovery="admin",action="grant",minutes=30,key="public-key-placeholder")
                preview=machine(self.panel,both,api+"ssh-plan",request)
                change=request|dict(plan=preview["plan"],prepared=preview["prepared"],confirm=True,verified_access=True)
                # The grant used for a write must authorize its own preview.
                # A plan received via a different read grant is insufficient.
                for label,rights,mode in [("write-only",["change"],None),
                                          ("deny-plan",["read","change"],"deny"),
                                          ("ask-plan",["read","change"],"ask")]:
                    rules=[dict(operation="node.ssh-plan",node=b,mode=mode)] if mode else []
                    policy_for_key=policy(zones=["ssh"],targets=[dict(node=b)],rights=rights,
                                          rules=rules,mode="allow")
                    token=self.panel.send("panel/api-keys",dict(action="create",name=label,
                        policy=policy_for_key))["token"]
                    machine(self.panel,token,api+"ssh-apply",operation(**change),403)
                    rpc=dict(jsonrpc="2.0",id=13,method="tools/call",
                             params=dict(name="node_ssh_apply",arguments=dict(node=b,**operation(**change))))
                    self.assertTrue(machine(self.panel,token,"mcp",rpc)["result"]["isError"])
                    caps=machine(self.panel,token,"control/capabilities")
                    self.assertNotIn("node.ssh-apply",[r["operation"] for r in caps["targets"][0]["operations"]])
                    self.assertNotIn("/nodes/{node}/ssh-apply",machine(self.panel,token,"openapi.json")["paths"])
                    tools=machine(self.panel,token,"mcp",dict(jsonrpc="2.0",id=14,method="tools/list"))
                    self.assertNotIn("node_ssh_apply",[r["name"] for r in tools["result"]["tools"]])
                self.assertEqual(servers[1][1].writes,0)
                self.assertFalse(any(row.get("operation")=="node.ssh-apply"
                                     for row in self.panel.send("panel/inbox")["items"]))
                item=machine(self.panel,both,api+"ssh-apply",operation(**change),202)
                self.assertEqual(servers[1][1].writes,0)
                self.assertNotIn("public-key-placeholder",json.dumps(item))
                self.panel.send("panel/decision",dict(id=item["operation_id"],approve=True))
                self.assertEqual(servers[1][1].writes,1)
                events=machine(self.panel,both,api+"ssh-access",dict(user="testreader"))["audit"]
                self.assertEqual(events[0]["login"],"both")
                self.assertIn("UTC",events[0]["message"])

    def test_join_failure_stage_hides_invite_and_permits_later_registration(self):
        import base64
        invite = self.invite()
        data = json.loads(base64.urlsafe_b64decode(invite + "==="))
        def verify(fields, reason):
            wire = base64.urlsafe_b64encode(json.dumps(data | fields).encode()).decode().rstrip("=")
            result = subprocess.run([BINARY, "--home", self.home, "join", "--yes"],
                                    text=True, capture_output=True, input=wire + "\n", timeout=15)
            output = result.stdout + result.stderr
            self.assertTrue(result.returncode != 0 and reason in output)
            self.assertTrue(wire not in output and data["secret"] not in output)
            self.assertFalse((self.home / "agent.json").exists())

        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            address = f"127.0.0.1:{sock.getsockname()[1]}"
            verify({"address":address}, "Check the local tunnel")
            verify({"address":address, "local":False}, "Check IP address")
            sock.listen()
            def no_tls():
                with sock.accept()[0] as stream:
                    stream.sendall(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            worker = threading.Thread(target=no_tls, daemon=True)
            worker.start()
            verify({"address":address}, "TLS")
            worker.join(timeout=3)
            self.assertFalse(worker.is_alive())
        verify({"expires":1}, "Invitation expired")
        verify({"address":data["secret"] + "@localhost:8732"}, "panel address")
        verify({"expires":data["secret"]}, "Invalid invitation")
        join(self.home, invite, "--control")
        with agent(self.home):
            self.assertTrue(self.wait_for()["online"])

    def test_observer_discovery_keeps_host_units_and_does_not_repeat_inventory(self):
        from automation_scenarios import FakeExecutor
        from ci_timing import measure

        class Readonly(FakeExecutor):
            partial=False
            inventory_calls=0
            event_calls=0
            submitted=False

            def response(self, msg):
                op=msg["op"]
                if op in ("restart","auto_restart","service_control","allow_restart","server_reboot"):
                    self.submitted=True
                    raise ValueError("observer requested a mutation")
                if op=="docker_events":
                    self.event_calls+=1
                if op=="inventory":
                    self.inventory_calls+=1
                    if not self.partial:
                        raise ValueError("no Docker on this host")
                    return {"partial":True,"items":[dict(name="frontend",container="e"*64,
                        image="local",state="running",engine="host",stack="already-here",
                        service="frontend",ports=[dict(host=8080,protocol="tcp")])]}
                return super().response(msg)

        backend=Readonly()
        backend.units=[dict(unit="site.service",load="loaded",active="active",sub="running",autostart="enabled")]
        path=str(self.home/"observer.sock")
        broker=backend.start(path)
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        join(self.home,self.invite(control=False,updates=False))
        with measure("observer_discovery"), agent(self.home,"--broker",path):
            node=self.wait_for()
            self.assertFalse(node["control"])
            def status():
                return next(n for n in self.panel.send("panel/nodes") if n.get("id")==node["id"])
            def observed(docker):
                end=time.monotonic()+15
                while time.monotonic()<end:
                    info=status()["snapshot"].get("discovery")
                    if info and info["sources"]["docker"]["available"]==docker:
                        self.assertEqual(info["systemd"],1)
                        self.assertTrue(info["sources"]["systemd"]["complete"])
                        return info
                    time.sleep(.15)
                self.fail("no discovery snapshot")
            prefix="nodes/"+node["id"]+"/"
            with raw(self.panel,"/api/v1/"+prefix+"stream") as feed:
                self.assertEqual(feed.status,200)
                observed(False)
                before=backend.inventory_calls
                for _ in range(3):
                    self.assertEqual(status()["snapshot"]["discovery"]["systemd"],1)
                self.assertEqual(before,backend.inventory_calls)
                backend.partial=True
                self.panel.send(prefix+"services",{"refresh":True})
                info=observed(True)
            self.assertFalse(info["sources"]["docker"]["complete"])
            self.assertEqual([info["containers"],info["groups"],info["standalone"]],[1,1,0])
            self.assertEqual(info["ports"],[dict(host=8080,protocol="tcp",name="frontend")])
            before=backend.inventory_calls,backend.event_calls
            details=[]
            for tag, hint in [("de","Docker-Liste ist unvollständig"),("ru","Список Docker неполный"),("en","Docker list is incomplete")]:
                observed_services=self.panel.send(prefix+"services",{},**{"X-Arivo-Language":tag})
                self.assertIn(hint,observed_services["warning"])
                self.assertEqual(observed_services["warning_presentation"]["key"],"server.services.partial_docker")
                self.assertFalse(observed_services["sources"]["docker"]["complete"])
                self.assertTrue(observed_services["sources"]["systemd"]["complete"])
                details.append(observed_services["version"])
            self.assertEqual(len(set(details)),1)
            snapshot=self.panel.send(prefix+"overview")
            self.panel.send(prefix+"usage")
            for span in (3600,21600):
                self.panel.send(prefix+"history",dict(range=span))
            for _ in range(3):
                self.panel.send(prefix+"cpu-interval",dict(ts=snapshot["ts"],sample=True))
            self.assertEqual(before,(backend.inventory_calls,backend.event_calls))
            self.panel.send(prefix+"service-control", operation(id="docker:frontend",action="stop"),400)
            self.assertFalse(backend.submitted)

    def test_one_time_invite_local_grants_stream_and_revocation(self):
        invite = self.invite()
        join(self.home, invite)
        cfg = self.home / "agent.json"
        self.assertEqual(cfg.stat().st_mode & 0o777, 0o600)
        self.assertNotIn(invite, cfg.read_text())
        with tempfile.TemporaryDirectory() as second:
            join(second, invite, "--control", accepted=False)
            self.assertFalse((Path(second) / "agent.json").exists())
        with agent(self.home):
            current = self.wait_for()
            self.assertFalse(current["control"] or current["updates"])
            self.assertNotIn("identity", current)
            prefix = "nodes/" + current["id"] + "/"
            overview=self.panel.send(prefix+"overview")
            self.assertTrue(overview["host"]["boot_id"])
            self.assertGreater(overview["logical_cpus"],0)
            self.assertEqual(self.panel.send(prefix+"cpu-interval",dict(ts=overview["ts"],sample=True))["items"],[])
            self.assertIn("items",self.panel.send(prefix+"services",dict(boot=True)))
            self.panel.send(prefix + "save-storage", operation(minutes=5), 400)
            for action, args in [("dependency-branch-plan", {}), ("dependency-branch", {}),
                                 ("remove-instance", {"delete_data": True}),
                                 ("bind-domains", {"domains": []}),
                                 ("lifecycle", {"action": "stop"})]:
                denial = self.panel.send(prefix + action, operation(id="api:prod", **args), 400)
                self.assertEqual(denial["error"], "The agent is in observation mode")
                self.assertEqual(denial["presentation"], {"key": "server.agent.observe", "args": {}})
            for tag, text in [("ru","Агент в режиме наблюдения"), ("de","Der Agent ist im Beobachtungsmodus")]:
                refusal = self.panel.send(prefix+"lifecycle", operation(id="api:prod", action="stop"),
                                          400, **{"X-Arivo-Language": tag})
                self.assertEqual(refusal, denial | {"error": text})
            self.panel.send(prefix + "system-update", operation(action="apply"), 400)
            self.panel.send(prefix + "client-list", {"id": "office:prod"}, 400)
            self.panel.send(prefix + "ssh-users", {}, 400)
            self.panel.send(prefix + "linux-accounts", {}, 400)
            self.panel.send(prefix + "linux-account-plan", {}, 400)
            self.assertEqual(self.panel.send(prefix + "storage")["minutes"], 1)
            with raw(self.panel, "/api/v1/" + prefix + "stream") as stream:
                self.assertEqual(stream.status, 200)
                row = next(json.loads(l[5:]) for l in stream if l.startswith(b"data:"))
                self.assertTrue(row["ts"])
                self.panel.send("panel/revoke", {"id": current["id"]})
                self.assertEqual(len(self.panel.send("panel/nodes")), 1)
                # A snapshot may already have been in flight. The stream must end.
                self.assertLess(len(stream.read(65536)), 65536)
                self.assertEqual(stream.read(), b"")
            self.panel.send(prefix + "overview", expected=400)
            self.panel.send("panel/revoke", {"id": current["id"]}, 400)

    def test_replace_requires_new_consent_and_preserves_a_working_identity_on_failure(self):
        join(self.home, self.invite(control=False), "--control", "--updates")
        cfg = self.home / "agent.json"
        first = cfg.read_bytes()
        new = self.invite("replacement", updates=False)
        join(self.home, new, "--control", accepted=False)
        join(self.home, "not-an-invitation", "--replace", accepted=False)
        self.assertTrue(first == cfg.read_bytes())
        with agent(self.home):
            self.assertFalse(self.wait_for()["control"])
        disconnected=None
        for _ in range(40):
            offline=[n for n in self.panel.send("panel/nodes") if n.get("id")!= "local" and not n["online"] and n.get("last_seen")]
            if offline:
                disconnected=offline[0]
                break
            time.sleep(.1)
        self.assertIsNotNone(disconnected)
        self.assertAlmostEqual(disconnected["last_seen"],time.time(),delta=30)
        join(self.home, new, "--replace", "--control", "--updates")
        with agent(self.home):
            second = self.wait_for("replacement")
            self.assertTrue(second["control"])
            self.assertFalse(second["updates"])
            self.panel.send("nodes/" + second["id"] + "/system-update", operation(action="check"), 400)

    def test_disabling_connections_voids_unused_invitations(self):
        pending = self.invite()
        self.panel.send("panel/disable-fleet")
        # Re-enable the same listener. Previously issued codes must be unusable.
        new = self.invite("new")
        join(self.home, pending, accepted=False)
        join(self.home, new)
        self.assertEqual(len(self.panel.send("panel/nodes")), 2)

    def test_disconnect_drops_commands_and_does_not_change_the_hub(self):
        join(self.home, self.invite(), "--control")
        with agent(self.home):
            user = self.wait_for()
            prefix = "nodes/" + user["id"] + "/"
            self.panel.send(prefix + "save-storage", operation(minutes=5))
            self.assertEqual(self.panel.send(prefix + "storage")["minutes"], 5)
            self.assertEqual(self.panel.node("storage")["minutes"], 1)
        self.wait_for(online=False)
        self.panel.send(prefix + "save-storage", operation(minutes=1), 400)
        with agent(self.home):
            self.assertEqual(self.wait_for()["id"], user["id"])
            self.assertEqual(self.panel.send(prefix + "storage")["minutes"], 5)
            self.panel.send("panel/disable-fleet")
            self.wait_for(online=False)
            self.panel.send(prefix + "overview", expected=400)


class SshBellTests(unittest.TestCase):
    def test_owner_bell_follows_each_watch_without_reading_agents_or_copying_private_state(self):
        from contextlib import ExitStack
        from automation_scenarios import FakeExecutor
        from ssh_identity_scenarios import local_https

        class Journal(FakeExecutor):
            samples = 0

            def response(self, msg):
                if msg["op"] == "ssh_access" and msg["action"] == "ssh-protection-sample":
                    self.samples += 1
                    return dict(at=int(time.time()), journal=[], keys=[], partial=False)
                return super().response(msg)

        with ExitStack() as stack:
            root = Path(stack.enter_context(tempfile.TemporaryDirectory()))

            def broker(name):
                executor = Journal()
                executor.features.append("ssh-protection")
                path = str(root / (name + ".sock"))
                server = executor.start(path)
                stack.callback(server.server_close)
                stack.callback(server.shutdown)
                return executor, path

            local, path = broker("panel")
            panel, _ = stack.enter_context(local_https("--broker", path))
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                addr = f"127.0.0.1:{sock.getsockname()[1]}"
            peers = []
            for name, control in [("edge", True), ("observer", False)]:
                home = root / name
                home.mkdir(mode=0o700)
                executor, path = broker(name)
                invite = panel.send("panel/invite", dict(name=name, address=addr, control=control,
                                                         updates=False, local=True))
                join(home, invite["code"], *(["--control"] if control else []))
                stack.enter_context(agent(home, "--broker", path))
                deadline = time.monotonic() + 16
                while time.monotonic() < deadline:
                    current = next((v for v in panel.send("panel/nodes")
                                    if v.get("name") == name and v["online"]), None)
                    if current:
                        break
                    time.sleep(.1)
                self.assertIsNotNone(current)
                peers.append((current["id"], executor))
            (edge, managed), (observer, limited) = peers

            def watches():
                return panel.send("panel/inbox")["ssh_watches"]

            def change(node, enabled, expected=200):
                prior = panel.send("panel/ssh-alerts", dict(node=node))
                body = dict(node=node, revision=prior["revision"], confirm=True,
                            settings=prior["settings"] | dict(enabled=enabled, all_logins=True))
                return panel.send("panel/ssh-alerts-save", body, expected)

            self.assertEqual(watches(), {})
            self.assertEqual((local.samples, managed.samples, limited.samples), (0, 0, 0))
            change("local", True)
            self.assertEqual(set(watches()), {"local"})
            change(observer, True, 400)
            change(edge, True)
            state = watches()
            self.assertEqual(set(state), {"local", edge})
            for item in state.values():
                self.assertTrue(item["enabled"] and item["all_logins"])
                self.assertFalse(item["external"])
                self.assertFalse({"revision", "seen", "sent", "starts", "routes"} & set(item))
            change(edge, False)
            state = watches()
            self.assertTrue(state["local"]["enabled"])
            self.assertFalse(state[edge]["enabled"])
            self.assertEqual(limited.samples, 0)
            self.assertGreater(managed.samples, 0)
            self.assertNotIn("ssh_watches", panel.send("panel/inbox", {"summary": True}))


if __name__ == "__main__":
    from http_scenarios import run_scenarios
    run_scenarios()
