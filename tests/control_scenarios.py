"""Independent browser, HTTP API and MCP principals against a temporary panel."""
import json
import os
from pathlib import Path
import sqlite3
import time
import unittest
from urllib import request, error
import uuid

from http_scenarios import serve, raw, operation
from http_smoke import Panel


def policy(**args):
    return dict(targets=[{"node":"local"}], zones=["servers","applications","logs","panel"],
                rights=["read"], mode="deny") | args


def machine(panel, token, path, body=None, expected=200, **extra):
    headers = {"Authorization":"Bearer " + token, "Content-Type":"application/json",
               "Accept":"application/json, text/event-stream", **extra}
    req = request.Request(panel.base+"/api/v1/"+path,
                          data=None if body is None else json.dumps(body).encode(),headers=headers)
    try:
        # The nested, software-emulated installer lab includes a real Git
        # checkout in one call. Keep the usual deadline on native runners.
        response = request.urlopen(req,timeout=150 if os.environ.get("ARIVO_LAB_VM")=="yes" else 12)
    except error.HTTPError as ex:
        response = ex
    with response:
        payload = response.read()
        if response.status != expected:
            raise AssertionError((path, response.status, expected, payload[:200] if response.status>=400 else "unexpected success"))
        return json.loads(payload) if payload else None


class Delegation(unittest.TestCase):
    def setUp(self):
        fixture=serve()
        self.owner, code, args=fixture.__enter__()
        self.addCleanup(fixture.__exit__,None,None,None)
        self.owner.enroll(code)
        self.db=Path(args[-1])/"arivo.sqlite"

    def issue(self, access):
        reply=self.owner.send("panel/api-keys",dict(action="create",name="operator",policy=access))
        self.assertNotIn(reply["token"],json.dumps(self.owner.send("panel/api-keys",dict(action="list"))))
        return reply["key"]["id"],reply["token"]

    def test_bell_window_counts_visible_events_for_each_recipient(self):
        invitation = self.owner.send("panel/team", dict(action="invite", name="notices", role="viewer",
            policy=policy(zones=["updates"], mode="allow")))
        guest = Panel(self.owner.base)
        guest.token = guest.send("auth/join", dict(name="notices", password="test-only-member-2026",
                                                  code=invitation["code"]))["token"]
        def bell(panel, **args):
            return panel.send("panel/inbox", args)

        self.assertEqual(bell(self.owner, action="read-all")["ssh_watches"], {})
        hidden_node = str(uuid.uuid4())
        with sqlite3.connect(self.db) as db:
            db.execute("INSERT INTO kv(k,v) VALUES('ssh-watch:local', ?)",
                       [json.dumps({"settings":{"enabled":True,"failures":True},
                                    "journal":False, "partial":True, "revision":"private",
                                    "seen":{"secret":2}, "sent":{"secret":7}})])
            db.execute("INSERT INTO kv(k,v) VALUES(?, ?)", ["ssh-watch:"+hidden_node,
                       json.dumps({"settings":{"enabled":True,"root":True}})])
            event = db.execute("INSERT INTO events(ts,kind,target,actor,message) VALUES(?, 'security','local','ssh','SSH fixture')",
                               [int(time.time())]).lastrowid
        for n in (59, 1, 150):
            with sqlite3.connect(self.db) as db:
                db.executemany("INSERT INTO events(ts,kind,message) VALUES(?,'service','service change')",
                               [(int(time.time()),)] * n)
            for summary in (False, True):
                reply = bell(self.owner, summary=summary)
                self.assertEqual((reply["unread"], reply["latest_event"]), (1, event))
                if summary:
                    self.assertNotIn("ssh_watches",reply)
                else:
                    self.assertEqual(set(reply["ssh_watches"]), {"local"})
                    status = reply["ssh_watches"]["local"]
                    self.assertTrue(status["enabled"] and status["failures"] and status["partial"])
                    self.assertIs(status["journal"], False)
                    self.assertFalse(status["all_logins"] or status["external"])
                    self.assertFalse({"revision","seen","sent","starts","routes"} & set(status))
                    self.assertNotIn("secret",json.dumps(reply))
                    item = next(row for row in reply["items"] if row["id"] == "event-" + str(event))
                    self.assertEqual((item["node"],item["destination"]), ("local","ssh-users"))
        self.assertEqual(bell(self.owner, action="read", id="event-" + str(event))["unread"], 0)
        self.assertEqual(bell(self.owner, summary=True)["unread"], 0)
        self.assertNotIn("ssh_watches", bell(guest))
        self.assertNotIn("ssh_watches", bell(guest, summary=True))
        self.assertEqual(bell(guest)["items"], [])
        with sqlite3.connect(self.db) as db:
            db.execute("INSERT INTO events(ts,kind,target,message) VALUES(?,'update','local','visible')",
                       [int(time.time())])
            db.executemany("INSERT INTO events(ts,kind,target,message) VALUES(?,'update',?,'hidden')",
                           [(int(time.time()), str(uuid.uuid4())) for _ in range(80)])
        self.assertEqual([row["title"] for row in bell(guest)["items"]], ["visible"])
        self.assertEqual(bell(guest, summary=True)["unread"], 1)
        self.assertEqual(len(bell(self.owner)["items"]), 60)
        hidden = bell(self.owner)["items"][0]["id"]
        guest.send("panel/inbox", dict(action="read", id=hidden), 400)
        self.assertEqual(bell(guest, summary=True)["unread"], 1)
        self.assertEqual(bell(guest, action="read-all")["unread"], 0)

    def test_inbox_destinations_are_typed_and_do_not_reclassify_historical_text(self):
        routing = [("templates", "templates"), ("panel", "panel"), ("system", "system"),
                   ("security", "security"), ("other", "updates"), (17, "updates"), (None, "")]
        records = {}
        with sqlite3.connect(self.db) as db:
            for dest, expected in routing:
                event = db.execute(
                    "INSERT INTO events(ts,kind,target,message) VALUES(?,'update','local',?)",
                    [int(time.time()), "Same title"],
                ).lastrowid
                records[f"event-{event}"] = expected
                if dest is not None:
                    db.execute("INSERT INTO event_text(event_id,meta) VALUES(?,?)",
                               [event, json.dumps({"destination": dest})])
        reply = self.owner.send("panel/inbox")
        actual = {item["id"]: item["destination"] for item in reply["items"] if item["id"] in records}
        self.assertEqual(actual, records)
        self.assertEqual(reply["unread"], self.owner.send("panel/inbox", {"summary": True})["unread"])

    def test_inbox_merges_two_tabs_without_marking_later_events(self):
        from concurrent.futures import ThreadPoolExecutor
        from threading import Barrier

        def bell(**body):
            return self.owner.send("panel/inbox", body)

        def mark(command):
            barrier.wait(timeout=5)
            return bell(**command)

        bell(action="read-all")
        for action in ("read", "read-all"):
            with sqlite3.connect(self.db) as db:
                ids = ["event-" + str(db.execute(
                    "INSERT INTO events(ts,kind,message) VALUES(?,'alert',?)",
                    (int(time.time()), message)).lastrowid) for message in ("A", "B")]
            self.assertEqual(bell(summary=True)["unread"], 2)
            barrier = Barrier(2)
            with ThreadPoolExecutor(max_workers=2) as pool:
                list(pool.map(mark, [dict(action="read", id=ids[0]), dict(action=action, id=ids[1])]))
            self.assertEqual(bell(summary=True)["unread"], 0)
            self.assertTrue(all(row["read"] for row in bell()["items"]))
        # A new alert arriving after the snapshot must not be acknowledged
        # even if it is inserted before the transaction commits.
        with sqlite3.connect(self.db) as db:
            db.execute("""CREATE TRIGGER later_event AFTER UPDATE ON kv WHEN NEW.k='inbox-seen:owner'
                BEGIN INSERT INTO events(ts,kind,message) VALUES(unixepoch(),'alert','later'); END""")
        self.assertEqual(bell(action="read-all")["unread"], 0)
        listing = bell()
        self.assertEqual([row["title"] for row in listing["items"] if not row["read"]], ["later"])
        self.assertEqual(listing["unread"], 1)
        self.assertEqual(bell(summary=True)["unread"], 1)

    def test_schedule_review_covers_all_deletions_and_expires_on_resave(self):
        before=self.owner.node("cleanup-policy")
        access=policy(zones=["servers"],rights=["read","change"],mode="ask")
        _, key=self.issue(access)
        _, review=self.issue(policy(zones=["servers"],rights=["read","delete"],mode="ask"))
        spec=machine(self.owner,review,"openapi.json")["paths"]
        tools=machine(self.owner,review,"mcp",dict(jsonrpc="2.0",id=3,method="tools/list"))["result"]["tools"]
        for action in ("cleanup-preview","cleanup-run"):
            schema=spec["/nodes/{node}/"+action]["post"]["requestBody"]["content"]["application/json"]["schema"]
            command=next(t for t in tools if t["name"]=="node_"+action.replace("-","_"))
            self.assertEqual(schema["properties"]["cursor"],command["inputSchema"]["properties"]["cursor"])
            self.assertIn("next_cursor",schema["properties"]["cursor"]["description"])
            self.assertNotIn("cursor",schema["required"])
        path="control/nodes/local/save-cleanup"
        for mode in ["off","report","auto"]:
            settings=before["policy"] | dict(mode=mode,hour=17,minute=47,weekday=0,
                server=dict(journal=14,rotated=7,apt=3,folders=[dict(path="/srv/web/logs",kind="logs",days=9)]))
            body=operation(policy=settings)
            pending=machine(self.owner,key,path,body,202)
            summary=pending["summary"]
            self.assertEqual(pending["review_context"], {"kind":"cleanup","automatic":mode=="auto"})
            self.assertIn("Вручную",summary["Сейчас"])
            self.assertIn("/srv/web/logs",summary["Новые сроки"])
            self.assertIn("14 дн.",summary["Новые сроки"])
            if mode != "off":
                self.assertIn("17:47 МСК",summary["После сохранения"])
            if mode == "auto":
                self.assertIn("без дополнительных",summary["Удаление"])
            self.owner.node("save-cleanup",operation(policy=before["policy"]))
            self.owner.send("panel/decision",dict(id=body["request_id"],approve=True),400)
            self.assertEqual(self.owner.node("cleanup-policy")["policy"],before["policy"])
        _, immediate=self.issue(access | dict(mode="allow"))
        guarded=machine(self.owner,immediate,path,operation(policy=settings),202)
        self.assertIn("Автоочистка",guarded["summary"]["После сохранения"])
        self.assertEqual(guarded["title"], "Save cleanup rules")
        self.assertEqual(guarded["title_key"], "server.op.node.save_cleanup")
        path_to_status = "control/operations/" + guarded["operation_id"]
        other = machine(self.owner, immediate, path_to_status, **{"X-Arivo-Language": "de"})
        self.assertEqual(other["title"], "Bereinigungsregeln speichern")
        labels=other["summary_display"]
        self.assertEqual(other["summary"],guarded["summary"])
        self.assertIn("Automatische Bereinigung · Täglich · 17:47 MSK",labels["После сохранения"]["value"])
        self.assertIn("ohne weitere Bestätigung",labels["Удаление"]["value"])
        self.assertIn("/srv/web/logs",labels["Новые сроки"]["value"])
        self.assertIn("SSH",labels["Новые сроки"]["value"])
        self.assertEqual(len(labels["Новые сроки"]["lines"]),len(guarded["summary"]["Новые сроки"].splitlines()))
        for field in ("operation_id", "state", "operation", "actor", "node", "created", "expires",
                      "resource", "review_context"):
            self.assertEqual(other[field], guarded[field])
        declined = self.owner.send("panel/decision", dict(id=guarded["operation_id"], approve=False),
                                   **{"X-Arivo-Language": "ru"})
        self.assertEqual(declined["title"], "Сохранить правила очистки")
        again = machine(self.owner, immediate, path_to_status)
        self.assertEqual(again["title"], guarded["title"])
        self.assertEqual(again["state"], "rejected")
        self.assertEqual(again["operation_id"], guarded["operation_id"])
        request_id=str(uuid.uuid4())
        packet=dict(jsonrpc="2.0",id=47,method="tools/call",
                    params=dict(name="node_save_cleanup",arguments=dict(
                        node="local",policy=settings,request_id=request_id)))
        reply=machine(self.owner,immediate,"mcp",packet)["result"]
        self.assertFalse(reply["isError"],reply)
        requested=json.loads(reply["content"][0]["text"])
        self.assertEqual(requested["state"],"pending")
        self.assertEqual(requested["summary"],guarded["summary"])
        self.assertEqual(requested["review_context"],{"kind":"cleanup","automatic":True})
        self.owner.node("save-cleanup",operation(policy=before["policy"]))
        self.owner.send("panel/decision",dict(id=request_id,approve=True),400)
        self.assertEqual(self.owner.node("cleanup-policy")["policy"],before["policy"])
        self.owner.node("save-cleanup",operation(policy=before["policy"],expected_revision=before["revision"]),400)

    def test_owner_reviews_all_project_and_domain_filters_before_proxy_logging(self):
        _,token=self.issue(policy(zones=["requests"],rights=["read","change"],mode="allow"))
        initial=self.owner.node("access-log-settings")
        def proposed(projects,domains):
            settings=initial["settings"]|dict(enabled=True,panel=False,proxy=True,projects=projects,domains=domains)
            proposal=operation(settings=settings,revision=initial["revision"],confirm=True)
            result=machine(self.owner,token,"control/nodes/local/access-log-save",proposal,202)
            inbox=self.owner.send("panel/inbox",{"action":"list"})
            pending=next(v for v in inbox["items"] if v.get("operation_id")==result["operation_id"])
            self.assertTrue(pending["can_decide"])
            self.assertEqual(pending["summary"],result["summary"])
            status = "control/operations/"+result["operation_id"]
            for tag, header, all_projects, off in [
                    ("de","Projekte über den Proxy","Alle Projekte","Deaktiviert"),
                    ("en","Proxied projects","All projects","Disabled"),
                    ("ru","Проекты через прокси","Все проекты","Выключено")]:
                view=machine(self.owner,token,status,**{"X-Arivo-Language":tag})
                self.assertEqual(view["summary"],result["summary"])
                self.assertEqual(view["operation_id"],result["operation_id"])
                item=view["summary_display"]["Проекты через прокси"]
                self.assertEqual(item["name"],header)
                self.assertIn(off,view["summary_display"]["Источники"]["value"])
                if projects:
                    self.assertNotIn("value",item)
                    self.assertEqual(view["summary"]["Проекты через прокси"],projects)
                else:
                    self.assertEqual(item["value"],all_projects)
            self.owner.send("panel/decision",dict(id=result["operation_id"],approve=False))
            return pending["summary"]

        limited=proposed(["shop"],[])
        all_sites=proposed([],[])
        self.assertNotEqual(limited,all_sites)
        self.assertEqual(all_sites["Проекты через прокси"],"Все проекты")
        self.assertEqual(all_sites["Домены через прокси"],"Все домены")
        self.assertEqual(limited["Проекты через прокси"],["shop"])
        projects=[f"app{i}" for i in range(128)]
        domains=[f"d{i}.example.org" for i in range(128)]
        many=proposed(projects,domains)
        self.assertEqual(many["Проекты через прокси"],projects)
        self.assertEqual(many["Домены через прокси"],domains)
        self.assertNotIn("settings.domains",many)
        self.assertNotIn("revision",many)
        self.assertEqual(self.owner.node("access-log-settings")["revision"],initial["revision"])

    def test_history_retention_and_nested_visibility_use_one_complete_policy(self):
        self.owner.node("access-log-save",operation(settings=dict(enabled=True,panel=True,full_ip=True),confirm=True))
        before=self.owner.node("access-log-settings")
        with sqlite3.connect(self.db) as db:
            for i, app in enumerate(["sample:one", "sample:two"], 1):
                body=json.dumps(dict(ts=int(time.time()),instance=app,origin="proxy",status=200))
                db.execute("INSERT INTO requests(id,ts,size,body) VALUES(?,?,?,?)",(i*1024,int(time.time()),len(body)+128,body))
        path="control/nodes/local/access-log"
        for mode in ("deny","ask"):
            _,limited=self.issue(policy(zones=["requests","addresses"],rules=[
                dict(node="local",resource="",operation="node.access-log",mode=mode)]))
            machine(self.owner,limited,path+"-full",{},403)
        for full in (False,True):
            _,scoped=self.issue(policy(zones=["requests","addresses"],rules=[
                dict(node="local",resource="sample:two",operation="node.access-log",mode="deny")]))
            items=machine(self.owner,scoped,path+("-full" if full else ""),dict(origin="proxy"))["items"]
            self.assertEqual([v["instance"] for v in items],["sample:one"])
        _,writer=self.issue(policy(zones=["requests"],rights=["read","change"],mode="allow"))
        body=dict(settings=dict(enabled=False),confirm=True,revision=before["revision"])
        machine(self.owner,writer,path+"-save",operation(**body),400)
        machine(self.owner,writer,path+"-save",operation(**body,clear_history=True),403)
        self.assertEqual(len(self.owner.node("access-log",dict(origin="proxy"))["items"]),2)
        _,manager=self.issue(policy(zones=["requests"],rights=["read","change","delete"],mode="allow"))
        pending=machine(self.owner,manager,path+"-save",operation(**body,clear_history=True),202)
        self.assertIn("Удалится вся история",json.dumps(pending["summary"],ensure_ascii=False))
        self.owner.node("access-log-save",operation(settings=before["settings"]|dict(days=14),confirm=True))
        self.owner.send("panel/decision",dict(id=pending["operation_id"],approve=True),400)
        self.assertEqual(len(self.owner.node("access-log",dict(origin="proxy"))["items"]),2)
        body["revision"]=self.owner.node("access-log-settings")["revision"]
        pending=machine(self.owner,manager,path+"-save",operation(**body,clear_history=True),202)
        self.owner.send("panel/decision",dict(id=pending["operation_id"],approve=True))
        self.assertEqual(self.owner.node("access-log")["items"],[])

    def test_fleet_invitation_revealed_to_approving_owner_once(self):
        import socket
        _,key=self.issue(policy(zones=["access"],rights=["install","delete"],mode="allow"))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1",0))
            addr="127.0.0.1:"+str(sock.getsockname()[1])
        request=operation(name="backup host",address=addr,control=True,updates=True,local=True)
        path="control/panel/invite"
        pending=machine(self.owner,key,path,request,202)
        summary=json.dumps(pending["summary"],ensure_ascii=False)
        for text in [addr,"backup host","Управление","Обновление агента","локальный туннель"]:
            self.assertIn(text,summary)
        self.assertNotIn("one_time",pending)
        approved=self.owner.send("panel/decision",dict(id=pending["operation_id"],approve=True))
        invite=approved["one_time"]
        self.assertTrue(invite["code"] and invite["control"] and invite["updates"])
        self.assertEqual((invite["port"],invite["local"]), (int(addr.split(":")[-1]),True))
        self.assertEqual(invite["kind"],"agent")
        replay=machine(self.owner,key,path,request)
        self.assertEqual(replay["state"],"done")
        self.assertNotIn("one_time",replay)
        self.assertNotIn(invite["code"],json.dumps(self.owner.send("panel/inbox")))
        with sqlite3.connect(self.db) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM kv WHERE instr(v,?)>0",(invite["code"],)).fetchone()[0],0)
        status=self.owner.send("panel/fleet-status")
        self.assertEqual(status["invitations"],1)
        close=machine(self.owner,key,"control/panel/disable-fleet",operation(),202)
        self.owner.send("panel/invite",dict(name="another",local=True,address=addr))
        self.owner.send("panel/decision",dict(id=close["operation_id"],approve=True),400)
        self.assertTrue(self.owner.send("panel/fleet-status")["listening"])
        self.owner.send("panel/disable-fleet",{})

    def test_api_and_mcp_bind_even_redacted_dockerfile_arguments_before_deploy(self):
        from automation_scenarios import FakeExecutor

        class Builds(FakeExecutor):
            digest = "a"*64

            def response(self, msg):
                if msg["op"] == "preview":
                    return dict(hash="c"*64, changes=[], missing=[], revision="", build_review=self.digest,
                                deployment_review={"Сборка · api":"Dockerfile · RUN npm ci (часть аргументов скрыта)",
                                                   "Тома · api":"data:/data → fresh:/data"},
                                deployment_labels={
                                    "Сборка · api": {
                                        "name":[dict(key="server.launch.build",args={}),
                                                dict(key="server.value.literal",args={"value":" · api"})],
                                        "value":[dict(key="server.value.literal",args={"value":"Dockerfile · RUN "}),
                                                 dict(key="server.launch.partial",args={"command":"npm ci"})]},
                                    # A peer must not attach unreviewed content or invent a row.
                                    "Тома · api":{"name":[dict(key="server.launch.volumes",args={}),
                                                         dict(key="server.value.literal",args={"value":" · api"})],
                                                   "value":[dict(key="server.value.literal",args={"value":"not-in-owner-summary"})]},
                                    "synthetic-hidden":{"value":[dict(key="server.value.literal",args={"value":"not-in-owner-summary"})]}})
                if msg["op"] == "deploy":
                    self.actions.append(msg.get("reviewed_builds"))
                    return dict(config=msg["config"],runtime=dict(release="d"*32, revision="",
                                running=True, targets=["docker:fixture"], changed=int(time.time())))
                return super().response(msg)

        path = str(self.db.parent/"builds.sock")
        executor = Builds()
        executor.features.append("apps")
        broker = executor.start(path)
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        with serve("--broker", path) as (panel, code, _):
            panel.enroll(code)
            rights = policy(zones=["applications"], rights=["read", "install"], mode="allow")
            key = panel.send("panel/api-keys",dict(action="create",name="builder",policy=rights))["token"]
            config = dict(project="reviewed", instance="prod", method="compose", service="api",
                          source="compose.yaml", env={"TOKEN":"not-in-owner-summary"})
            query = dict(config=config, preview="c"*64, request_id=str(uuid.uuid4()))
            pending = machine(panel, key, "control/nodes/local/deploy", query, 202)
            self.assertEqual(pending["state"], "pending")
            self.assertIn("data:/data → fresh:/data", pending["summary"].values())
            self.assertNotIn("not-in-owner-summary", json.dumps(pending))
            self.assertEqual(executor.actions, [])
            for tag, name, hidden in [
                ("en","Settings · Build · api","some arguments hidden"),
                ("de","Einstellungen · Build · api","einige Argumente ausgeblendet"),
                ("ru","Настройки · Сборка · api","часть аргументов скрыта"),
            ]:
                headers={"X-Arivo-Language":tag}
                found=machine(panel,key,"control/operations/"+pending["operation_id"],**headers)
                self.assertEqual(found["summary"],pending["summary"])
                self.assertEqual(found["operation_id"],pending["operation_id"])
                item=found["summary_display"]["Настройки · Сборка · api"]
                self.assertEqual(item["name"],name)
                self.assertIn(hidden,item["value"])
                self.assertNotIn("value",found["summary_display"]["Настройки · Тома · api"])
                self.assertNotIn("not-in-owner-summary",json.dumps(found))
                preview=machine(panel,key,"control/nodes/local/preview",dict(config=config),**headers)
                self.assertEqual(preview["deployment_review"]["Тома · api"],"data:/data → fresh:/data")
                self.assertIn(hidden,preview["deployment_display"]["Сборка · api"]["value"])
                self.assertNotIn("deployment_labels",preview)
                self.assertNotIn("not-in-owner-summary",json.dumps(preview))
                packet=dict(jsonrpc="2.0", id=17, method="tools/call",
                            params=dict(name="node_preview",arguments={"node":"local","config":config}))
                mcp=machine(panel,key,"mcp",packet,**headers)["result"]
                self.assertFalse(mcp["isError"])
                self.assertEqual(json.loads(mcp["content"][0]["text"])["deployment_display"],
                                 preview["deployment_display"])
                self.assertEqual(executor.actions,[])
            # Only a hidden argument changes. The YAML and visible summary stay identical.
            executor.digest = "b"*64
            panel.send("panel/decision", dict(id=query["request_id"], approve=True), 400)
            self.assertEqual(executor.actions, [])
            query["request_id"] = str(uuid.uuid4())
            body = dict(jsonrpc="2.0", id=7, method="tools/call",
                        params=dict(name="node_deploy", arguments=query | dict(node="local")))
            response = machine(panel, key, "mcp", body)["result"]
            self.assertFalse(response["isError"])
            proposal = json.loads(response["content"][0]["text"])
            self.assertEqual(proposal["state"], "pending")
            self.assertEqual(executor.actions, [])
            done = panel.send("panel/decision", dict(id=query["request_id"], approve=True))
            self.assertEqual(done["state"], "done")
            self.assertEqual(executor.actions, [executor.digest])
            repeated = machine(panel, key, "mcp", body)["result"]
            self.assertEqual(json.loads(repeated["content"][0]["text"])["state"], "done")
            self.assertEqual(executor.actions, [executor.digest])

    def test_api_and_mcp_reject_revoked_publication_even_at_the_same_release(self):
        from automation_scenarios import FakeExecutor

        class Versions(FakeExecutor):
            def response(self, msg):
                if msg["op"] == "preview":
                    proof = {} if getattr(self,"legacy",False) else dict(
                        launch_state="reviewed-state",launch_plan=dict(instance="site:prod",blocked=False))
                    return dict(hash="c"*64, changes=[], missing=[], revision="",
                                deployment_review={"Сервис":"web"},**proof)
                if msg["op"] == "deploy":
                    self.actions.append(msg.get("expected_config"))
                    self.item = dict(config=msg["config"],runtime=dict(release="d"*32, revision="",
                                running=True, targets=["docker:fixture"], changed=int(time.time())))
                    return self.item
                if msg["op"]=="bind":
                    self.item["config"]["publish"] = msg["publish"]
                    self.item["config"]["domains"] = msg["domains"]
                    self.actions.append(msg["expected_config"])
                    return self.item
                if msg["op"]=="refresh_routes":
                    return {}
                return super().response(msg)

        path=str(self.db.parent/"config.sock")
        executor=Versions()
        executor.features.extend(["apps","network"])
        broker=executor.start(path)
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        with serve("--broker", path) as (panel,code,_):
            panel.enroll(code)
            rights=policy(zones=["applications","network"],rights=["read","install","change"],mode="allow")
            token=panel.send("panel/api-keys",dict(action="create",name="release",policy=rights))["token"]
            config=dict(project="site", instance="prod", method="compose",service="web",source="compose.yaml",
                        port=8080, publish=18080,domains=["app.example.test"])
            old=panel.node("deploy",dict(config=config,preview="c"*64,request_id=str(uuid.uuid4())))
            original=old["config_version"]
            missing=panel.node("bind-domains",dict(id=old["id"],publish=0,request_id=str(uuid.uuid4())),400)
            self.assertIn("config_version",missing["error"])
            self.assertEqual(executor.actions,[None])
            query=dict(config=config | dict(env={"DEBUG":"0"}),edit=True,merge_env=True,preview="c"*64,
                       expected_config=original,request_id=str(uuid.uuid4()))
            url="control/nodes/local/deploy"
            executor.legacy=True
            machine(panel,token,url,query,400)
            self.assertEqual(executor.actions,[None])
            executor.legacy=False
            query["request_id"]=str(uuid.uuid4())
            self.assertEqual(machine(panel,token,url,query,202)["state"],"pending")
            revoked=panel.node("bind-domains",dict(id=old["id"],domains=[],publish=0,
                               expected_config=original,request_id=str(uuid.uuid4())))
            self.assertNotEqual(revoked["config_version"],original)
            panel.node("bind-domains",dict(id=old["id"],publish=18080,
                       expected_config=original,request_id=str(uuid.uuid4())),400)
            self.assertEqual(revoked["runtime"]["release"],old["runtime"]["release"])
            panel.send("panel/decision",dict(id=query["request_id"],approve=True),400)
            query["request_id"]=str(uuid.uuid4())
            machine(panel,token,url,query,400)
            query["request_id"]=str(uuid.uuid4())
            body=dict(jsonrpc="2.0",id=3,method="tools/call",
                      params=dict(name="node_deploy",arguments=query | dict(node="local")))
            self.assertTrue(machine(panel,token,"mcp",body)["result"]["isError"])
            self.assertEqual(executor.actions,[None,original])
            self.assertEqual(executor.item["config"]["publish"],0)
            self.assertEqual(executor.item["config"]["domains"],[])

    def test_external_proxy_owner_attestation_is_not_a_machine_permission(self):
        _, token = self.issue(policy(zones=["applications"], rights=["read", "change"], mode="allow"))
        ticket = str(uuid.uuid4())
        for action, request in (
            ("panel/placements", dict(id="fixture", review_stop=True)),
            ("panel/placement-stop", dict(id="fixture", confirm_stop=True, confirm_external=True,
                                          external_ticket=ticket, request_id=str(uuid.uuid4()))),
            ("nodes/local/verify-instance", dict(id="site:prod",release="a"*32,
                                                expected_publication=[[],0,[]],review_external=True)),
        ):
            machine(self.owner,token,"control/"+action,request,403)
            method=action.replace("nodes/local/", "node/").replace("/","_").replace("-","_")
            args=request if action.startswith("panel/") else request | dict(node="local")
            answer=machine(self.owner,token,"mcp",dict(jsonrpc="2.0",id=4,method="tools/call",
                       params=dict(name=method,arguments=args)))
            self.assertTrue(answer["result"]["isError"])
            self.assertNotIn(ticket,json.dumps(answer))

    def test_detached_instances_are_only_visible_to_the_local_owner(self):
        self.assertEqual(self.owner.send("panel/removal-pending"), {"items":[]})
        request = dict(id="test:prod", delete_data=True, expected="stale", request_id=str(uuid.uuid4()))
        self.owner.send("panel/finish-removal", request, 400)
        self.owner.node("finish-removal", request, 400)
        _, token = self.issue(policy(rights=["read","install","delete"],mode="allow"))
        for action in ["removal-pending","finish-removal"]:
            machine(self.owner,token,"control/panel/"+action,request,403)
            machine(self.owner,token,"control/nodes/local/"+action,request,403)

    def test_failed_service_commands_audit_only_valid_docker_names(self):
        for name in ["w"*size for size in (64,65,89,128,129)] + ["broken/name","a..b"]:
            target="docker:"+name
            self.owner.node("service-control",operation(id=target,action="stop"),400)
            entry=self.owner.node("events",dict(kind="error"))[0]["message"]
            if len(name)<=128 and name.isalnum():
                self.assertIn(target,entry)
            else:
                self.assertNotIn(target,entry)

    def test_placement_preview_separates_optional_transport_ids_from_configuration(self):
        from automation_scenarios import FakeExecutor

        class Preview(FakeExecutor):
            def response(self, msg):
                if msg["op"]=="preview":
                    return dict(hash="c"*64, changes=[], missing=[], revision="",
                                deployment_review={"Сервисы":"web","Образ":"fixture:1"},
                                deployment_labels={"Сервисы":{"name":[dict(key="server.launch.services",args={})]},
                                                   "Образ":{"name":[dict(key="server.launch.image",args={})]}})
                return super().response(msg)
        path=str(self.db.parent/"preview.sock")
        executor=Preview()
        server=executor.start(path)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        with serve("--broker",path) as (panel,code,_):
            panel.enroll(code)
            rights=policy(zones=["applications"],rights=["read","install"],mode="allow")
            token=panel.send("panel/api-keys",dict(action="create",name="release",policy=rights))["token"]
            query=dict(mode="deploy",targets=["local"],config=dict(method="compose",project="example",
                       instance="prod",service="web",source="compose.yaml",port=8080))
            url="control/panel/placement-review"
            for value,head in [(query,{}),(query|dict(request_id=str(uuid.uuid4())),{}),
                               (query,{"Idempotency-Key":str(uuid.uuid4())})]:
                result=machine(panel,token,url,value,**head)
                self.assertEqual(result["state"],"review")
                self.assertEqual(result["instance"],"example:prod")
                body=dict(jsonrpc="2.0",id=2,method="tools/call",
                          params=dict(name="panel_placement_review",arguments=value))
                self.assertFalse(machine(panel,token,"mcp",body)["result"]["isError"])
            machine(panel,token,url,query|dict(request_id="bad"),400)
            machine(panel,token,url,query|dict(extra="reject"),400)
            machine(panel,token,url,query|dict(request_id=str(uuid.uuid4())),400,
                    **{"Idempotency-Key":str(uuid.uuid4())})
            install=dict(id=result["id"],config=query["config"],request_id=str(uuid.uuid4()))
            pending=machine(panel,token,"control/panel/placement-start",install,202)
            self.assertEqual(pending["state"],"pending")
            self.assertIn("fixture:1",pending["summary"].values())
            name=next(k for k,v in pending["summary"].items() if v=="web")
            for tag, title in [("en","Services"),("de","Dienste"),("ru","Сервисы")]:
                seen=machine(panel,token,"control/operations/"+pending["operation_id"],
                             **{"X-Arivo-Language":tag})
                self.assertEqual(seen["summary"],pending["summary"])
                self.assertEqual(seen["summary_display"][name]["name"],name.replace("Сервисы",title))
                self.assertNotIn("value",seen["summary_display"][name])
            self.assertIn("local",pending["summary"]["Серверы назначения"])
            self.assertNotIn("Исходный сервер",pending["summary"])
            self.assertNotIn("Параллельный запуск",pending["summary"])
            self.assertFalse(pending["review_context"]["parallel_required"])
            self.assertLessEqual(pending["expires"],result["created"]+600)
            panel.send("panel/decision",dict(id=install["request_id"],approve=False))
            self.assertNotIn("deploy",executor.actions)

    def test_owner_checks_parallel_launch_and_the_actual_source_before_stop(self):
        import socket
        import tempfile
        from agent_scenarios import agent, join
        from automation_scenarios import FakeExecutor

        class Executor(FakeExecutor):
            def response(self, msg):
                op = msg["op"]
                if op == "preview":
                    return dict(changes=[], deployment_review={"Образ":"demo:stable"})
                if op == "check_worker_source":
                    return True
                if op == "check_instance":
                    return dict(verified=True,images_verified=True,bindings_verified=True)
                if op == "deploy":
                    self.actions.append(op)
                    self.item = dict(config=msg["config"],runtime=dict(release=self.release,
                                     revision="",running=True,targets=["docker:fixture"],changed=14))
                    return self.item
                if op == "lifecycle":
                    self.actions.append((msg["id"],msg["action"]))
                    self.item["runtime"]["running"] = self.online = False
                    return self.item
                return super().response(msg)

        def executor(name):
            path = str(self.db.parent/name)
            handler = Executor()
            handler.features.append("apps")
            broker = handler.start(path)
            self.addCleanup(broker.server_close)
            self.addCleanup(broker.shutdown)
            return handler, path

        source, remote = executor("source.sock")
        target, local = executor("target.sock")
        source.release = "b"*32
        with serve("--broker",local) as (panel,code,_), tempfile.TemporaryDirectory() as home:
            panel.enroll(code)
            with socket.socket() as available:
                available.bind(("127.0.0.1",0))
                address=f"127.0.0.1:{available.getsockname()[1]}"
            invite = panel.send("panel/invite",dict(name="source-peer",address=address,local=True,
                                                     control=True,updates=False))
            join(home,invite["code"],"--control")
            with agent(home,"--broker",remote):
                for _ in range(150):
                    peer=next((v for v in panel.send("panel/nodes") if v["id"]!="local"
                               and v["online"] and v["snapshot"]["ts"]),None)
                    if peer:
                        break
                    time.sleep(.1)
                self.assertTrue(peer)
                remote_id = peer["id"]
                cfg = dict(project="worker",instance="prod",method="docker",source="demo:stable",
                           port=0,env={"TOKEN":"private-worker-value"})
                panel.send("nodes/"+remote_id+"/deploy",operation(config=cfg))
                rights = policy(zones=["applications"],rights=["read","install","change"],
                                targets=[dict(node=remote_id),dict(node="local")],mode="allow")
                token = panel.send("panel/api-keys",dict(action="create",name="release",policy=rights))["token"]
                group = dict(mode="deploy",targets=[remote_id,"local"],config=cfg|dict(project="new-group"))
                preview = machine(panel,token,"control/panel/placement-review",group)
                self.assertTrue(preview["parallel_required"])
                group_request = operation(id=preview["id"],config=group["config"],confirm_parallel=True)
                pending = machine(panel,token,"control/panel/placement-start",group_request,202)
                group_info = pending["summary"]
                self.assertEqual(pending["review_context"], {"kind":"placement","instance":preview["instance"],"parallel_required":True})
                self.assertNotIn("Исходный сервер",group_info)
                self.assertNotIn("Источник при проверке",group_info)
                self.assertIn("дважды",group_info["Параллельный запуск"])
                status = "control/operations/"+pending["operation_id"]
                for tag, hint in [("de","doppelt"),("en","twice"),("ru","дважды")]:
                    view=machine(panel,token,status,**{"X-Arivo-Language":tag})
                    self.assertIn(hint,view["summary_display"]["Параллельный запуск"]["value"])
                    self.assertEqual(view["review_context"],pending["review_context"])
                    self.assertEqual(view["summary"],group_info)
                    self.assertNotIn("private-worker-value",json.dumps(view))
                for node_id in group["targets"]:
                    self.assertIn(node_id,group_info["Серверы назначения"])
                panel.send("panel/decision",dict(id=pending["operation_id"],approve=False))

                query = dict(mode="move",targets=["local"],source=remote_id,instance="worker:prod",data_ready=True)
                plan = machine(panel,token,"control/panel/placement-review",query)
                self.assertTrue(plan["parallel_required"])

                def proposals(action, **consent):
                    path="control/panel/placement-"+action
                    machine(panel,token,path,operation(id=plan["id"]),400)
                    approved=operation(id=plan["id"],**consent)
                    first=machine(panel,token,path,approved,202)
                    args=operation(id=plan["id"],**consent)
                    packet=dict(jsonrpc="2.0",id=3,method="tools/call",
                                params=dict(name="panel_placement_"+action,arguments=args))
                    reply=machine(panel,token,"mcp",packet)["result"]
                    self.assertFalse(reply["isError"],reply)
                    second=json.loads(reply["content"][0]["text"])
                    inbox=panel.send("panel/inbox")["items"]
                    for proposal in (first,second):
                        self.assertEqual(proposal["state"],"pending")
                        owner=next(v for v in inbox if v.get("operation_id")==proposal["operation_id"])
                        self.assertTrue(owner["can_decide"])
                        self.assertEqual(owner["summary"],first["summary"])
                        self.assertEqual(owner["summary"],proposal["summary"])
                        self.assertNotIn("private-worker-value",json.dumps([owner,proposal]))
                    details=first["summary"]
                    self.assertEqual(details["Инстанс"],"worker:prod")
                    self.assertIn("source-peer",details["Исходный сервер"])
                    self.assertIn(remote_id,details["Исходный сервер"])
                    self.assertIn("local",details["Серверы назначения"])
                    self.assertEqual(details["Источник при проверке"],"Работает")
                    return details, first["operation_id"], second["operation_id"]

                machine(panel,token,"control/panel/placement-stop",operation(id=plan["id"],confirm_stop=True),400)
                details, first, second = proposals("start",confirm_parallel=True)
                self.assertIn("дважды",details["Параллельный запуск"])
                self.assertIn("продолжит работать",details["Последствия"])
                self.assertEqual(target.actions,[])
                panel.send("panel/decision",dict(id=first,approve=True))
                for _ in range(100):
                    current=panel.send("panel/placements",dict(id=plan["id"]))
                    if current["state"]!="running":
                        break
                    time.sleep(.05)
                self.assertEqual(current["state"],"done",current)
                panel.send("panel/decision",dict(id=second,approve=True),400)
                self.assertEqual(target.actions,["deploy"])
                details, first, second = proposals("stop",confirm_stop=True)
                self.assertNotIn("Параллельный запуск",details)
                self.assertIn("остановится только исходный",details["Последствия"])
                self.assertEqual(details["Релиз назначения"],target.release)
                self.assertEqual(source.actions,["deploy"])
                panel.send("panel/decision",dict(id=second,approve=True))
                panel.send("panel/decision",dict(id=first,approve=True),400)
                self.assertEqual(source.actions,["deploy",("worker:prod","stop")])
                self.assertEqual(target.actions,["deploy"])

    def test_diagnostic_profile_scopes_every_read_without_previewing_a_command(self):
        self.check_diagnostic_logs("logs")

    def test_diagnostic_profile_uses_basic_app_logs_only_for_the_selected_instance(self):
        self.check_diagnostic_logs("app-logs")

    def check_diagnostic_logs(self, permission):
        from automation_scenarios import FakeExecutor

        class Observed(FakeExecutor):
            def response(self,msg):
                if msg["op"]=="host_space":
                    return {"privileges":{"enabled":[permission],"review":False}}
                if msg["op"]=="log_history":
                    self.actions.append(msg["target"])
                    return {"lines":["test-only-history"]}
                if msg["op"]=="diagnosis":
                    self.actions.append("diagnosis")
                    return {"release":self.release,"items":[]}
                return super().response(msg)
        engine=Observed()
        path=str(self.db.parent/"diagnostic.sock")
        broker=engine.start(path)
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        target=dict(node="local",project="shop",instance="prod")
        spec=dict(targets=[target],full_spec=True)
        self.owner.send("panel/api-keys",dict(action="create",name="operator",diagnostic=spec|{"logs":True}),400)
        with serve("--broker",path) as (panel,code,args):
            panel.enroll(code)
            db=Path(args[-1])/"arivo.sqlite"
            with sqlite3.connect(db) as con:
                for name in ("shop","fixture"):
                    app=dict(config=dict(project=name,instance="prod",method="docker",source="Dockerfile",
                        env={"TOKEN":"synthetic-private"},start="never-in-diagnostic",repo="https://git.example.test/team/"+name),
                        runtime=dict(release=engine.release,revision="",running=True,targets=["docker:"+name],changed=int(time.time())))
                    con.execute("INSERT INTO kv VALUES(?,?)",("instance:"+name+":prod",json.dumps(app)))
            panel.node("services",{"refresh":True})
            def admin(action,status=200,**body):
                return panel.send("panel/api-keys",dict(action=action,**body),status)
            def request(op,body=None,allowed=True,node="local"):
                body=body or {}
                key="control/nodes/"+node+"/"+op
                direct=machine(panel,token,key,body,200 if allowed else 403)
                packet=dict(jsonrpc="2.0",id=3,method="tools/call",
                            params=dict(name="node_"+op.replace("-","_"),arguments=body|{"node":node}))
                result=machine(panel,token,"mcp",packet)["result"]
                self.assertEqual(result["isError"],not allowed)
                if allowed:
                    self.assertEqual(direct,json.loads(result["content"][0]["text"]))
                    return direct
            preview=admin("preview-diagnostic",diagnostic=spec)
            self.assertTrue(preview["items"][0]["metrics"])
            self.assertFalse(preview["items"][0]["logs"] or preview["items"][0]["restart"])
            self.assertEqual(admin("list")["keys"],[])
            self.assertEqual(engine.actions,[])
            for bad in [dict(expires=0),dict(diagnostic=dict(targets=[{"node":"local"}])),
                        dict(diagnostic=spec|{"rights":["change"]}),dict(policy=policy())]:
                admin("create",400,**(dict(name="diagnostic",diagnostic=spec)|bad))
            first=admin("create",name="diagnostic",diagnostic=spec)
            key=first["key"]
            token=first["token"]
            self.assertFalse(key["writes"])
            self.assertIn("/nodes/{node}/lifecycle",machine(panel,token,"openapi.json")["paths"])
            rows=request("projects")
            self.assertEqual([r["id"] for r in rows],["shop:prod"])
            self.assertNotRegex(json.dumps(rows),"synthetic-private|never-in-diagnostic|TOKEN|fixture|git.example")
            request("history",dict(series="docker:shop",range=3600))
            request("history",dict(series="host",range=3600),False)
            request("history",dict(series="docker:fixture",range=3600),False)
            request("projects",allowed=False,node="elsewhere")
            request("service-log-read",{"id":"docker:shop"},False)
            request("lifecycle",operation(id="shop:prod",action="restart"),False)
            for _ in range(70):
                if panel.send("panel/nodes")[0]["snapshot"].get("privileges"):break
                time.sleep(.05)
            with_logs = spec | {"logs": True}
            preview = admin("preview-diagnostic", diagnostic=with_logs)["items"][0]
            self.assertTrue(preview["logs"])
            self.assertFalse(preview["restart"])
            key=admin("edit",id=key["id"],version=key["version"],diagnostic=with_logs)["key"]
            read=dict(id="docker:shop",container="b"*64,period=900)
            self.assertEqual(request("service-log-read",read)["lines"],["test-only-history"])
            for other in ("docker:fixture", "docker:external", "server:journal", "panel:arivo"):
                request("service-log-read", read | {"id": other}, False)
            request("service-log-export",dict(target="docker:shop",lines=500),False)
            request("service-restart",operation(id="docker:shop"),False)
            self.assertEqual(engine.actions,["docker:"+"b"*64]*2)
            key=admin("edit",id=key["id"],version=key["version"],diagnostic=dict(targets=[target|{"project":"fixture"}]))["key"]
            self.assertEqual([r["id"] for r in request("projects")],["fixture:prod"])
            request("history",dict(series="docker:shop",range=3600),False)
            admin("revoke",id=key["id"],version=key["version"])
            machine(panel,token,"control/nodes/local/projects",{},401)
            machine(panel,token,"mcp",dict(jsonrpc="2.0",id=3,method="tools/list"),401)

    def test_editing_api_keys_checks_the_open_version_and_never_implicitly_grants_new_operations(self):
        def keys(action,expected=200,**fields):
            return self.owner.send("panel/api-keys",dict(action=action,**fields),expected)
        original=keys("create",name="operator",policy=policy(zones=["services","applications"]))
        identifier=original["key"]["id"]
        token=original["token"]
        def current():
            return next(row for row in keys("list")["keys"] if row["id"]==identifier)
        # A previous release granted services.read but knew nothing of Docker
        # log settings. Simulate this stored snapshot in the disposable DB.
        with sqlite3.connect(self.db) as db:
            db.execute("UPDATE kv SET v=json_set(v,'$.policy.operations',json(?)) WHERE k=?",
                       (json.dumps(["node.services"]),"api-key:"+identifier))
        old=current()
        self.assertIn("version",old)
        self.assertNotIn("hash",old)
        self.assertEqual(old["policy"]["operations"],["node.services"])
        def denied():
            machine(self.owner,token,"control/nodes/local/docker-logs",{},403)
            self.assertNotIn("/nodes/{node}/docker-logs",machine(self.owner,token,"openapi.json")["paths"])
        denied()
        for stale in [{},{"version":None},{"version":""},{"version":True},{"version":old["version"]+1}]:
            keys("edit",400,id=identifier,name="stale",policy=policy(),**stale)
        changed=keys("edit",id=identifier,name="renamed",version=old["version"])["key"]
        self.assertEqual(changed["policy"],old["policy"])
        self.assertEqual(changed["expires"],old["expires"])
        denied()
        # Re-submit the same zones without an operations field, as older UIs
        # did on every edit. Only an explicit grant may extend the snapshot.
        expiry=int(time.time())+3600
        unchanged=keys("edit",id=identifier,name=changed["name"],version=changed["version"],
                  expires=expiry,policy=policy(zones=["services","applications"]))["key"]
        self.assertEqual(unchanged["policy"],old["policy"])
        self.assertEqual(unchanged["expires"],expiry)
        scope=keys("edit",id=identifier,version=unchanged["version"],name="limited",
                   policy=policy(zones=["services"]))["key"]
        self.assertEqual(scope["policy"]["operations"],["node.services"])
        for action in ["rotate","revoke"]:
            keys(action,400,id=identifier,version=old["version"])
            keys(action,400,id=identifier,version=None)
        keys("edit",400,id=identifier,name="stale",version=old["version"],policy=old["policy"])
        self.assertEqual(current(),scope)
        denied()
        for operations in [["node.deploy"],["node.services"],["node.docker-logs","node.docker-logs"],None]:
            keys("edit",400,id=identifier,version=scope["version"],name="limited",add_operations=operations)
        increased=keys("edit",id=identifier,version=scope["version"],name="limited",
                       add_operations=["node.docker-logs"])["key"]
        self.assertIn("node.docker-logs",increased["policy"]["operations"])
        self.assertFalse(any("deploy" in name for name in increased["policy"]["operations"]))
        rotated=keys("rotate",id=identifier,version=increased["version"])
        machine(self.owner,token,"control/capabilities",expected=401)
        keys("revoke",400,id=identifier,version=increased["version"])
        keys("revoke",id=identifier,version=rotated["key"]["version"])
        machine(self.owner,rotated["token"],"control/capabilities",expected=401)

    def test_write_keys_default_to_ninety_days_without_granting_indefinite_writes(self):
        create = lambda body, status=200: self.owner.send("panel/api-keys",dict(action="create",name="operator") | body,status)
        permission = policy(zones=["applications"],rights=["read","install"],mode="allow")
        key = create(dict(policy=permission))["key"]
        self.assertAlmostEqual(key["expires"]-time.time(),90*86400,delta=8)
        create(dict(policy=permission,expires=0),400)
        readonly = create(dict(policy=policy(),expires=0))["key"]
        self.assertEqual(readonly["expires"],0)
        self.owner.send("panel/api-keys",dict(action="edit",id=readonly["id"],name="edited",version=readonly["version"],policy=permission,expires=0),400)
        upgraded=self.owner.send("panel/api-keys",dict(action="edit",id=readonly["id"],name="edited",version=readonly["version"],policy=permission))["key"]
        self.assertAlmostEqual(upgraded["expires"]-time.time(),90*86400,delta=8)

    def test_prerelease_track_requires_permission_and_cannot_self_approve(self):
        _, read = self.issue(policy(zones=["updates"]))
        _, admin = self.issue(policy(zones=["updates"], rights=["read", "change", "install"],mode="allow"))
        _, blocked = self.issue(policy(zones=["applications"]))
        prefix = "control/panel/"
        self.assertEqual(machine(self.owner,read,prefix+"release",{})["release"]["track"],"installed")
        machine(self.owner,blocked,prefix+"release",{},403)
        args=dict(track="prerelease",request_id=str(uuid.uuid4()))
        machine(self.owner,read,prefix+"release-track",args,403)
        machine(self.owner,admin,prefix+"release-track",dict(args,track="other"),400)
        pending=machine(self.owner,admin,prefix+"release-track",args,202)
        self.assertEqual(pending["state"],"pending")
        self.assertIn("Предрелизы",pending["summary"].values())
        self.assertEqual(self.owner.send("panel/release")["release"]["track"],"installed")
        self.owner.send("panel/decision",dict(id=args["request_id"],approve=False))
        for key,ok in [(admin,True),(read,False),(blocked,False)]:
            packet=dict(jsonrpc="2.0",id=62,method="tools/call",params=dict(name="panel_release_track",
                arguments=dict(track="stable",request_id=str(uuid.uuid4()))))
            reply=machine(self.owner,key,"mcp",packet)["result"]
            self.assertEqual(reply["isError"],not ok)
            if ok:
                proposal=json.loads(reply["content"][0]["text"])
                self.assertEqual(proposal["state"],"pending")
        self.owner.send("panel/release-track",{"track":"file:///other"},400)
        self.owner.node("system-update",dict(action="apply",version="5.6.7-rc.1",request_id=str(uuid.uuid4())),400)

    def test_dns_settings_require_a_complete_grant_for_each_row_in_either_order(self):
        dns=dict(interface="lan0",address="10.12.0.1",clients=["10.12.0.2/32"],confirm=True)
        with sqlite3.connect(self.db) as conn:
            for name in ("alpha","beta"):
                cfg=dict(project=name,instance="prod",method="compose",template="adguard-home",
                         source="templates/adguard-home/compose.yaml",dns=dns)
                runtime=dict(release="a"*32,targets=[],running=False,changed=1,revision="")
                conn.execute("INSERT INTO kv(k,v) VALUES(?,?)",
                             ("instance:"+name+":prod",json.dumps(dict(config=cfg,runtime=runtime))))
        self.assertEqual(len([r for r in self.owner.node("projects") if r.get("dns")]),2)
        limited=policy(zones=["applications"])
        combined=policy(zones=["applications","network"],rules=[
            dict(node="local",operation="node.projects",resource="beta:prod",mode="deny")])
        for i,(direct,other) in enumerate(((limited,combined),(combined,limited),
                                           (limited,policy(zones=["network"])))):
            name="reviewer"+str(i)
            group=self.owner.send("panel/team",dict(action="group-create",name="group"+str(i),
                                                    role="operator",policy=other))["group"]["id"]
            invite=self.owner.send("panel/team",dict(action="invite",name=name,
                role="operator",groups=[group],policy=direct))
            guest=Panel(self.owner.base)
            guest.token=guest.send("auth/join",dict(name=name,code=invite["code"],
                password=uuid.uuid4().hex))["token"]
            rows={r["id"]:r for r in guest.node("projects")}
            self.assertEqual(set(rows),{"alpha:prod","beta:prod"})
            self.assertNotIn("dns",rows["beta:prod"])
            if i==2:
                self.assertNotIn("dns",rows["alpha:prod"])
            else:
                self.assertEqual(rows["alpha:prod"]["dns"],dns)

    def test_diagnostics_do_not_expand_ordinary_service_or_metrics_access(self):
        access=policy(zones=["services","servers"],rights=["read"],mode="allow")
        _, key=self.issue(access)
        prefix="control/nodes/local/"
        view=machine(self.owner,key,prefix+"overview",{})
        self.assertNotIn("discovery",view)
        self.assertIn("items",machine(self.owner,key,prefix+"services",{}))
        machine(self.owner,key,prefix+"services",{"boot":True},403)
        machine(self.owner,key,prefix+"cpu-interval",{"ts":int(time.time()),"sample":True},403)
        invitation=self.owner.send("panel/team",dict(action="invite",name="operator-read",role="viewer",policy=access))
        guest=Panel(self.owner.base)
        guest.token=guest.send("auth/join",dict(name="operator-read",code=invitation["code"],password=uuid.uuid4().hex))["token"]
        self.assertNotIn("discovery",guest.node("overview"))
        guest.node("services",{"boot":True},403)
        guest.node("cpu-interval",{"ts":int(time.time()),"sample":True},403)
        with raw(guest,"/api/v1/nodes/local/stream") as stream:
            self.assertEqual(stream.status,200)
            item=next(json.loads(l[5:]) for l in stream if l.startswith(b"data:"))
            self.assertNotIn("discovery",item)
            self.assertIn("ts",item)

    def test_scoped_member_receives_client_availability_without_node_metrics(self):
        from automation_scenarios import FakeExecutor

        class Fixture(FakeExecutor):
            def response(self, msg):
                if msg["op"] == "host_space":
                    return {"privileges":{"enabled":self.features,"review":False}}
                return super().response(msg)

        for enabled in (False,True):
            executor=Fixture()
            if enabled:
                executor.features.append("clients")
            path=str(self.db.parent / ("readiness-"+str(int(enabled))+".sock"))
            broker=executor.start(path)
            self.addCleanup(broker.server_close)
            self.addCleanup(broker.shutdown)
            with serve("--broker",path) as (panel,code,_):
                panel.enroll(code)
                for _ in range(75):
                    info=panel.send("panel/nodes")[0]["snapshot"].get("privileges")
                    if info is not None:
                        break
                    time.sleep(.04)
                self.assertEqual(info["enabled"],executor.features)
                scoped=policy(targets=[dict(node="local",project="office",instance="prod")],
                              zones=["applications","clients"])
                def member(name,grant):
                    invite=panel.send("panel/team",dict(action="invite",name=name,role="operator",policy=grant))
                    client=Panel(panel.base)
                    client.token=client.send("auth/join",dict(name=name,code=invite["code"],password="only-temporary-owner"))["token"]
                    return client
                client=member("scoped",scoped)
                node=client.send("panel/my-access")["nodes"][0]
                self.assertEqual(node["clients_enabled"],enabled)
                self.assertNotIn("snapshot",node)
                self.assertNotIn("privileges",node)
                client.node("overview",expected=403)
                client.node("client-list",dict(id="office:test"),403)
                for name,grant in [
                    ("reader",scoped|dict(zones=["applications"])),
                    ("denied",scoped|dict(rules=[dict(node="local",resource="office:prod",operation="node.client-list",mode="deny")]))
                ]:
                    restricted=member(name,grant)
                    self.assertNotIn("clients_enabled",restricted.send("panel/my-access")["nodes"][0])
                    restricted.node("client-list",dict(id="office:prod"),403)
                token=panel.send("panel/api-keys",dict(action="create",name="machine",
                    policy=scoped|dict(zones=["servers","applications","clients"])))["token"]
                rows=machine(panel,token,"control/panel/nodes",{})
                self.assertNotIn("snapshot",rows[0])
                self.assertNotIn("clients_enabled",rows[0])

    def test_scoped_login_invite_revoke_and_server_side_filters(self):
        for project in ("shop","other"):
            for instance in ("dev","prod"):
                key=project+":"+instance
                config=dict(project=project,instance=instance,method="docker",source="nginx:alpine",
                            env={"PRIVATE":"test-only"},start="secret-command",connections={"git":"not-public"})
                runtime=dict(release="a"*32,targets=["docker:"+project+"-"+instance],running=False,changed=1,revision="")
                with sqlite3.connect(self.db) as conn:
                    conn.execute("INSERT INTO kv(k,v) VALUES(?,?)",
                                 ("instance:"+key,json.dumps(dict(config=config,runtime=runtime))))
        grant=policy(targets=[dict(node="local",project="shop",instance="dev")],rights=["read","delete"],mode="allow")
        req=dict(action="invite",name="reviewer",role="viewer",policy=grant)
        invited=self.owner.send("panel/team",req)
        self.assertEqual(invited["member"]["policy"]["rights"],["read"])
        self.assertNotIn(invited["code"],json.dumps(self.owner.send("panel/team",{"action":"list"})))
        self.owner.send("panel/team",req,400)
        guest=Panel(self.owner.base)
        login=dict(name="reviewer",password="test-only-member-2026")
        ticket=login | {"code":invited["code"]}
        guest.token=guest.send("auth/join",ticket)["token"]
        guest.send("auth/join",ticket,400)
        self.assertTrue(guest.send("auth/status")["session"]["member"])
        projects=guest.node("projects")
        self.assertEqual([x["id"] for x in projects],["shop:dev"])
        for sensitive in ["PRIVATE","secret-command","not-public"]:
            self.assertNotIn(sensitive,json.dumps(projects))
        guest.node("history",{"series":"docker:shop-dev"})
        guest.node("history",{"series":"docker:shop-prod"},403)
        guest.node("history",{"series":"host"},403)
        guest.node("events",{"target":"other:prod"},403)
        guest.node("lifecycle",{"id":"shop:dev","action":"restart"},403)
        guest.node("project-version",{"id":"shop:prod"},403)
        guest.node("overview",expected=403)
        guest.send("nodes/unknown/projects",expected=403)
        guest.send("panel/team",{"action":"list"},403)
        guest.send("panel/api-keys",{"action":"list"},403)
        guest.send("panel/save-settings",{"theme":"dark"},403)
        self.assertNotIn("snapshot",guest.send("panel/my-access")["nodes"][0])
        for path in ["stream","logs/docker:other-dev"]:
            with raw(guest,"/api/v1/nodes/local/"+path) as resp:
                self.assertEqual(resp.status,403)
        guest.send("auth/logout",{"all":True})
        self.owner.node("overview")
        guest.token=guest.send("auth/member-login",login)["token"]
        revoke=dict(action="revoke",id=invited["member"]["id"])
        self.owner.send("panel/team",revoke,400)
        preview=self.owner.send("panel/team",revoke | {"preview":True})
        self.assertEqual(preview["sessions"],1)
        self.owner.send("panel/team",revoke | dict(plan=preview["plan"],confirm=True))
        guest.node("projects",expected=401)
        guest.send("auth/login",login,400)
        self.owner.send("panel/team",{"action":"revoke","id":"owner"},400)
        self.owner.node("projects")

    def test_catalog_snapshots_and_template_reviews_have_distinct_scopes(self):
        _,token=self.issue(policy(zones=["applications","backups","updates","automation"],
                                  rights=["read","change","install"],mode="allow"))
        _,none=self.issue(policy(zones=["servers"],full_spec=True))
        def api(key,op,body=None,status=200):
            return machine(self.owner,key,"control/nodes/local/"+op,body or {},status)
        def rpc(key,op):
            body=dict(jsonrpc="2.0",id=4,method="tools/call",
                      params=dict(name="node_"+op.replace("-","_"),arguments={"node":"local"}))
            return machine(self.owner,key,"mcp",body)["result"]
        base=api(token,"catalog-status")["active"]
        self.assertIn("Built-in",base["label"])
        for tag,caption in [("de","Integriert"),("ru","Встроенный"),("en","Built-in")]:
            reply=machine(self.owner,token,"control/nodes/local/catalog-status",{},**{"X-Arivo-Language":tag})
            active=reply["active"]
            self.assertEqual(active["labels"],base["labels"])
            self.assertEqual(active["revision"],0)
            self.assertEqual(active["label"],caption+" · "+active["labels"]["label"]["args"]["version"])
            self.assertEqual(api(token,"catalog-status")["active"],base)
        self.assertFalse(api(token,"backup-status")["executor"])
        _,storage=self.issue(policy(zones=["backup-storage","backups"],
                                    rights=["read","change","delete"],mode="allow",full_spec=True))
        api(storage,"backup-trim",operation(id="shop:prod",snapshot="a"*64,destination="b"*64,confirm=True),403)
        self.assertTrue(rpc(storage,"backup-trim")["isError"])
        self.assertNotIn("/nodes/{node}/backup-trim",machine(self.owner,storage,"openapi.json")["paths"])
        for op in ["catalog-status","backup-status"]:
            self.assertFalse(rpc(token,op)["isError"])
            self.assertTrue(rpc(none,op)["isError"])
        spec=machine(self.owner,none,"openapi.json")["paths"]
        for op in ["catalog-status","catalog-check","catalog-apply","installed-recipe",
                   "backup-status","backup-save","backup-create","backup-refresh","backup-verify",
                   "backup-discard","template-plan","template-apply"]:
            self.assertIn("/nodes/{node}/"+op,spec)
            api(none,op,{"id":"shop:prod","request_id":str(uuid.uuid4())},403)
        api(token,"backup-save",{"request_id":str(uuid.uuid4())},403)
        job=dict(title="Nightly",action="backup",instance="sample:prod",verify=True,targets=["local"],
                 cron="0 5 * * *",zone="UTC",paused=True)
        _,scheduler=self.issue(policy(zones=["automation"],rights=["read","change"],mode="allow"))
        machine(self.owner,scheduler,"control/panel/job-save",dict(job=job,request_id=str(uuid.uuid4())),403)
        self.owner.send("panel/job-save",{"job":job|{"instance":""}},400)
        self.owner.send("panel/job-save",{"job":job},400)
        # A legacy schedule may be inspected or deleted without silently
        # approving a destination and downtime which the owner never reviewed.
        saved = job | {"id":str(uuid.uuid4())}
        with sqlite3.connect(self.db) as con:
            con.execute("INSERT INTO kv(k,v) VALUES(?,?)",("job:"+saved["id"],json.dumps(saved)))
        self.assertEqual(self.owner.send("panel/jobs")["jobs"][0]["instance"],"sample:prod")
        self.owner.send("panel/job-run",{"id":saved["id"]},400)
        machine(self.owner,scheduler,"control/panel/job-run",dict(id=saved["id"],request_id=str(uuid.uuid4())),403)
        self.owner.send("panel/job-delete",{"id":saved["id"]})
        # A malformed offline document may be larger than an ordinary API body.
        self.owner.node("catalog-check",dict(request_id=str(uuid.uuid4()),package={
            "signature":"broken","payload":"x"*72000}),400)
        self.assertNotIn("available",self.owner.node("catalog-status"))
        waiting=api(token,"catalog-apply",dict(hash="stale",request_id=str(uuid.uuid4())),202)
        self.assertEqual(waiting["state"],"pending")

    def test_application_installer_cannot_change_os_or_approve_its_own_queue(self):
        _,apps=self.issue(policy(zones=["applications"],rights=["read","install"],mode="allow",full_spec=True))
        spec=machine(self.owner,apps,"openapi.json")["paths"]
        for op in ["package-list","package-requirements","package-install-plan","package-upgrade-plan","package-install",
                   "package-upgrade","package-cancel","package-refresh","server-reboot","system-boot"]:
            self.assertIn("/nodes/{node}/"+op,spec)
            machine(self.owner,apps,"control/nodes/local/"+op,dict(component="restic"),403)
        for op in ["app-update-options","app-update-plan","app-update-start","app-update-status",
                   "app-update-stop","app-update-resume"]:
            self.assertIn("/panel/"+op,spec)
            machine(self.owner,apps,"control/panel/"+op,{},403)
        _,token=self.issue(policy(zones=["package-install","components","os-updates","app-updates","servers"],
                                packages=["restic"],rights=["read","install","change"],mode="allow"))
        caps=machine(self.owner,token,"control/capabilities")
        self.assertEqual(caps["packages"],["restic"])
        self.assertFalse(machine(self.owner,token,"control/nodes/local/package-list",{})["available"])
        check=dict(method="compose",git=True,ssh=True)
        path="control/nodes/local/package-requirements"
        for tag, hint in [("", "local Arivo executor"), ("ru","локальный исполнитель Arivo"),
                          ("de","lokalen Arivo-Ausführungsdienst")]:
            headers={"X-Arivo-Language":tag} if tag else {}
            report=machine(self.owner,token,path,check,**headers)
            self.assertEqual(report["tools"],[])
            self.assertIn(hint,report["reason"])
            self.assertEqual(report["labels"]["reason"],{"key":"server.prerequisite.executor","args":{}})
            self.assertEqual(self.owner.node("package-requirements",check,**headers),report)
            packet=dict(jsonrpc="2.0",id=4,method="tools/call",
                params=dict(name="node_package_requirements",arguments=dict(node="local",**check)))
            result=machine(self.owner,token,"mcp",packet,**headers)["result"]
            self.assertFalse(result["isError"])
            self.assertEqual(json.loads(result["content"][0]["text"]),report)
        self.owner.node("package-requirements",dict(method="shell"),400)
        self.owner.node("package-requirements",dict(method="systemd",runtime="shell"),400)
        self.owner.node("package-requirements",dict(method="docker",runtime="node"),400)
        for runtime in ["python","python-venv","node","dotnet"]:
            requirements=machine(self.owner,token,path,dict(method="systemd",runtime=runtime))
            self.assertIn("local Arivo executor",requirements["reason"])
            self.assertEqual(requirements["labels"]["reason"]["key"],"server.prerequisite.executor")
        self.owner.node("package-requirements",dict(method="systemd",git="yes"),400)
        self.owner.node("package-requirements",dict(method="systemd",command="unexpected"),400)
        self.owner.node("package-requirements",dict(method="systemd",git=False,ssh=True),400)
        for component in ["tree","unzip","--force","smartmontools","openssh-client","https://example.test/untrusted"]:
            machine(self.owner,token,"control/nodes/local/package-install-plan",dict(component=component),403)
        req=dict(request_id=str(uuid.uuid4()),component="restic",confirm=True)
        proposal=machine(self.owner,token,"control/nodes/local/package-install",req,202)
        self.assertEqual(proposal["state"],"pending")
        machine(self.owner,token,"control/nodes/local/server-reboot",{},403)
        status=machine(self.owner,token,"control/panel/app-update-status",{})
        self.assertIsNone(status["plan"])
        self.assertTrue(machine(self.owner,token,"control/panel/app-update-options",{})["servers"])
        def call(key,name,arguments):
            body=dict(jsonrpc="2.0",id=5,method="tools/call",params=dict(name=name,arguments=arguments))
            return machine(self.owner,key,"mcp",body)["result"]
        for op in ("package-configure-plan", "package-configure", "package-configure-checked-plan",
                   "package-configure-checked", "package-install-checked", "package-upgrade-checked"):
            self.assertNotIn("/nodes/{node}/"+op,spec)
            machine(self.owner,token,"control/nodes/local/"+op,{},403)
            self.assertTrue(call(token,"node_"+op.replace("-","_"),{"node":"local"})["isError"])
        guest=Panel(self.owner.base)
        code=self.owner.send("panel/team",dict(action="invite",name="package-operator",role="operator",
            policy=policy(zones=["components","os-updates"],rights=["read","change"],mode="allow")))["code"]
        guest.token=guest.send("auth/join",dict(name="package-operator",password="test-only-member-2026",code=code))["token"]
        for op in ("package-configure-plan", "package-configure"):
            guest.node(op,operation(),403)
        for op,args in [("node_package_list",{"node":"local"}),("node_package_requirements",dict(node="local",**check)),
                        ("node_system_boot",{"node":"local"}),("panel_app_update_status",{})]:
            self.assertTrue(call(apps,op,args)["isError"])
            self.assertFalse(call(token,op,args)["isError"])
        self.owner.send("panel/app-update-plan",{"targets":[]},400)
        target={"node":"local","id":"shop:prod"}
        self.owner.send("panel/app-update-plan",{"targets":[target,target]},400)
        self.owner.send("panel/app-update-plan",{"targets":[target]},400)
        self.owner.send("panel/app-update-stop",dict(id="stale",confirm=True),400)
        self.owner.send("panel/api-keys",dict(action="create",name="blocked",
            policy=policy(packages=["anything;else"])),400)

    def test_all_zones_have_matching_http_and_mcp_schemas_and_restricted_tools(self):
        registry = self.owner.send("panel/operations")
        ops = registry["operations"]
        zones = sorted({row["zone"] for row in ops})
        _, full = self.issue(policy(zones=zones, rights=["read", "change", "install", "delete"],
                                    mode="allow", full_spec=True, packages=registry["components"]))

        def tools(token):
            rpc = dict(jsonrpc="2.0", id=3, method="tools/list", params={})
            entries = machine(self.owner, token, "mcp", rpc)["result"]["tools"]
            result = {entry["name"]: entry["inputSchema"] for entry in entries}
            self.assertEqual(len(result), len(entries))
            return result

        spec = machine(self.owner, full, "openapi.json")
        self.assertEqual(spec["x-operation-count"], len(ops))
        schemas = tools(full)
        self.assertIn("id", schemas["node_docker_logs"]["required"])
        for name in ("node_preview", "node_deploy"):
            rotation=schemas[name]["properties"]["config"]["properties"]["log_rotation"]
            self.assertEqual(set(rotation["required"]),{"size_mib","files"})
            self.assertFalse(rotation["additionalProperties"])
        for row in ops:
            node = row["scope"] == "node"
            name = row["scope"] + "_" + row["name"].replace("-", "_")
            path = ("/nodes/{node}/" if node else "/panel/") + row["name"]
            with self.subTest(operation=name):
                http = spec["paths"][path]["post"]["requestBody"]["content"]["application/json"]["schema"]
                tool = schemas[name]
                for schema in [http, tool]:
                    required = schema.get("required", [])
                    self.assertEqual(len(set(required)), len(required))
                    self.assertTrue(set(required) <= set(schema["properties"]))
                for field in ["properties", "required"]:
                    expected = set(http.get(field, []))
                    if node:
                        expected.add("node")
                    self.assertEqual(set(tool.get(field, [])), expected)
        # Only human-facing summaries can vary. Compare the entire remaining
        # protocol, including types, required fields and destructive flags.
        def contract(value):
            if isinstance(value, list):
                return [contract(v) for v in value]
            if isinstance(value, dict):
                return {k: contract(v) for k, v in value.items()
                        if not (k in ("summary", "description") and isinstance(v, str))}
            return value

        request = dict(jsonrpc="2.0", id=3, method="tools/list", params={})
        english = machine(self.owner, full, "mcp", request)["result"]
        for tag in ("en", "de", "ru"):
            headers = {"X-Arivo-Language": tag}
            panel = self.owner.send("panel/operations", **headers)["operations"]
            http = machine(self.owner, full, "openapi.json", **headers)
            mcp = machine(self.owner, full, "mcp", request, **headers)["result"]
            self.assertEqual(contract(http), contract(spec))
            self.assertEqual(contract(mcp), contract(english))
            self.assertEqual(len(panel), len(ops))
            descriptions = {v["name"]: v["description"] for v in mcp["tools"]}
            labels = json.loads((Path(__file__).resolve().parents[1] / "i18n" / "locales" /
                                 tag / "server.json").read_text(encoding="utf-8"))
            check = http["paths"]["/nodes/{node}/bind-domains"]["post"]["requestBody"]
            schema = check["content"]["application/json"]["schema"]
            self.assertEqual(schema["properties"]["direct_running"]["description"],
                             labels["server.protocol.direct_running"])
            self.assertIn("X-Arivo-Language", http["info"]["description"])
            self.assertEqual(http["info"]["description"], labels["server.protocol.info"])

            def localized_rpc(method, params=None):
                body = dict(jsonrpc="2.0", id=3, method=method, params=params or {})
                return machine(self.owner, full, "mcp", body, **headers)

            init = localized_rpc("initialize")["result"]
            self.assertEqual(init["instructions"], labels["server.protocol.instructions"])
            resource = localized_rpc("resources/read", {"uri":"arivo://openapi"})["result"]
            self.assertEqual(json.loads(resource["contents"][0]["text"]), http)
            self.assertEqual(localized_rpc("tasks/not-registered")["error"],
                             {"code": -32601, "message": labels["server.protocol.method"]})
            self.assertEqual(localized_rpc("resources/read", {"uri":"invalid"})["error"],
                             {"code": -32602, "message": labels["server.protocol.unknown_resource"]})
            bad = machine(self.owner, full, "mcp", {"jsonrpc":"1.0", "id":3}, **headers)
            self.assertEqual(bad["error"], {"code": -32600, "message": labels["server.protocol.jsonrpc"]})
            unknown = localized_rpc("tools/call", {"name":"node_not_registered"})["result"]
            self.assertIs(unknown["isError"], True)
            self.assertEqual(unknown["content"][0]["text"], labels["server.protocol.unknown_tool"])
            self.assertNotIn("L-", json.dumps([http, mcp, init]))
            for entry, baseline in zip(panel, ops):
                self.assertEqual(entry | {"title": baseline["title"]}, baseline)
                name = entry["name"]
                key = "server.op." + entry["scope"] + "." + name.replace("-", "_")
                self.assertEqual(entry["title_key"], key)
                self.assertEqual(entry["title"], labels[key])
                if tag == "en":
                    self.assertEqual(entry["title"], baseline["title"])
                path = ("/nodes/{node}/" if entry["scope"] == "node" else "/panel/") + name
                self.assertEqual(http["paths"][path]["post"]["summary"], labels[key])
                self.assertEqual(descriptions[entry["scope"]+"_"+name.replace("-", "_")], labels[key])
        _, limited = self.issue(policy(zones=["disks"], full_spec=True))
        self.assertEqual(machine(self.owner, limited, "openapi.json")["x-operation-count"], len(ops))
        visible = tools(limited)
        self.assertIn("node_disk_overview", visible)
        for op in ["node_unit_apply", "node_disk_scan", "node_cleanup_run", "node_deploy",
                   "node_package_install", "node_disk_mount"]:
            self.assertNotIn(op, visible)
            rpc = dict(jsonrpc="2.0", id=4, method="tools/call",
                       params=dict(name=op, arguments=dict(node="local")))
            self.assertTrue(machine(self.owner, limited, "mcp", rpc)["result"]["isError"])

    def test_full_schema_is_not_authority_key_rotation_and_protocol(self):
        identifier,token=self.issue(policy(zones=["servers"],full_spec=True))
        def api(path,body=None,expected=200,**extra):
            return machine(self.owner,token,path,body,expected,**extra)
        def rpc(method,params=None):
            return api("mcp",dict(jsonrpc="2.0",id=3,method=method,params=params or {}))["result"]
        spec=api("openapi.json")
        self.assertGreaterEqual(spec["x-operation-count"],80)
        self.assertIn("/nodes/{node}/deploy",spec["paths"])
        assert "arivo_k_" not in json.dumps(spec)
        api("control/nodes/local/overview",{})
        api("control/nodes/local/deploy",{"config":{"project":"shop","instance":"prod"}},403)
        api("control/nodes/local/system-update",{},403)
        api("control/panel/api-keys",{"action":"list"},403)
        api("control/nodes/unknown/overview",{},403)
        api("control/capabilities")
        api("control/capabilities",expected=403,Origin="https://other.invalid")
        api("mcp",dict(jsonrpc="2.0",method="notifications/initialized"),202)
        self.assertIn("tools",rpc("initialize")["capabilities"])
        self.assertEqual(rpc("ping"),{})
        self.assertEqual(rpc("resources/list")["resources"][0]["uri"],"arivo://openapi")
        self.assertEqual(json.loads(rpc("resources/read",{"uri":"arivo://openapi"})["contents"][0]["text"]),spec)
        self.assertTrue(rpc("resources/templates/list")["resourceTemplates"])
        self.assertTrue(json.loads(rpc("resources/read",{"uri":"arivo://openapi/servers"})["contents"][0]["text"])["paths"])
        names={x["name"] for x in rpc("tools/list")["tools"]}
        self.assertIn("node_overview",names)
        self.assertNotIn("node_deploy",names)
        self.assertFalse(rpc("tools/call",{"name":"node_overview","arguments":{"node":"local"}})["isError"])
        self.assertTrue(rpc("tools/call",{"name":"node_deploy","arguments":{"node":"local","config":{}}})["isError"])
        changed=self.owner.send("panel/api-keys",dict(action="rotate",id=identifier))
        api("control/capabilities",expected=401)
        machine(self.owner,changed["token"],"control/capabilities")
        self.owner.send("panel/api-keys",dict(action="revoke",id=identifier))
        machine(self.owner,changed["token"],"control/capabilities",expected=401)

    def pause_plan(self, operation_kind="inventory"):
        job = self.owner.send("panel/job-save", {"job": dict(title="Review", action=operation_kind,
            cron=f"0 {(time.gmtime().tm_hour + 6) % 24} * * *", zone="UTC", targets=["local"])})
        _, key = self.issue(policy(zones=["automation"], rights=["read", "change"], mode="ask"))
        action = "control/panel/job-pause"
        query = operation(id=job["id"], revision=job["revision"], paused=True)
        proposal = machine(self.owner, key, action, query, 202)
        self.assertEqual(proposal["state"], "pending")
        return key, action, query, dict(id=proposal["operation_id"], approve=True)

    def test_key_rotation_and_its_audit_commit_together(self):
        identifier, original = self.issue(policy())
        def current():
            return self.owner.send("panel/api-keys", {"action":"list"})["keys"][0]
        before = current()
        rotate = dict(action="rotate", id=identifier, version=before["version"])
        with sqlite3.connect(self.db) as db:
            db.execute("""CREATE TRIGGER reject_rotation BEFORE INSERT ON events
                WHEN NEW.kind='security' BEGIN SELECT RAISE(FAIL,'audit unavailable'); END""")
        failed = self.owner.send("panel/api-keys", rotate, 400)
        self.assertNotIn("token", failed)
        self.assertEqual(current(), before)
        machine(self.owner, original, "control/capabilities")
        with sqlite3.connect(self.db) as db:
            db.execute("DROP TRIGGER reject_rotation")
        issued = self.owner.send("panel/api-keys", rotate)
        self.assertEqual(current()["version"], before["version"] + 1)
        self.owner.send("panel/api-keys", rotate, 400)
        machine(self.owner, original, "control/capabilities", expected=401)
        machine(self.owner, issued["token"], "control/capabilities")
        with sqlite3.connect(self.db) as db:
            for table, field in [("kv", "v"), ("events", "message"), ("operations", "result")]:
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table} WHERE instr({field},?)",
                                            (issued["token"],)).fetchone()[0], 0)

    def test_job_receipt_replay_survives_revision_change_and_deletion(self):
        access = policy(zones=["automation"], rights=["read", "change", "delete"], mode="ask")
        identifier, key = self.issue(access)
        _, other = self.issue(access)
        saved = self.owner.send("panel/job-save", {"job": dict(title="Review", action="inventory",
            cron=f"0 {(time.gmtime().tm_hour + 6) % 24} * * *", zone="UTC", targets=["local"])})
        requests = []
        for action in ("job-save", "job-pause", "job-delete"):
            path = "control/panel/" + action
            job = self.owner.send("panel/jobs")["jobs"][0]
            body = operation(id=job["id"], revision=job["revision"])
            if action == "job-save":
                body = operation(job=job | dict(title="Revised"))
            if action == "job-pause":
                body["paused"] = True
            queued = machine(self.owner, key, path, body, 202)
            status = "control/operations/" + queued["operation_id"]
            self.assertEqual(machine(self.owner, key, path, body, 202)["state"], "pending")
            done = self.owner.send("panel/decision", dict(id=queued["operation_id"], approve=True))
            self.assertEqual(done["state"], "done")
            requests.append((path, body, status, done))
            self.assertEqual(machine(self.owner, key, path, body), done)
            self.assertEqual(machine(self.owner, key, status), done)
            machine(self.owner, key, path, body | {"request_id": str(uuid.uuid4())}, 403)
            machine(self.owner, other, path, body, 403)
            machine(self.owner, key, path, body | {"extra": True}, 403)
            machine(self.owner, other, status, expected=400)
        self.assertEqual(self.owner.send("panel/jobs")["jobs"], [])
        for path, body, status, done in requests:
            self.assertEqual(machine(self.owner, key, path, body), done)
        with sqlite3.connect(self.db) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM events WHERE kind='schedule'").fetchone()[0], 4)
            self.assertIsNone(db.execute("SELECT v FROM kv WHERE k=?", ("job:" + saved["id"],)).fetchone())
            # Narrow a grant without changing the generation or the right to
            # perform these three actions. Only the original scope matches.
            slot = "api-key:" + identifier
            original = db.execute("SELECT json_extract(v,'$.policy.operations') FROM kv WHERE k=?",
                                  (slot,)).fetchone()[0]
            narrower = ["panel.job-save", "panel.job-pause", "panel.job-delete"]
            self.assertTrue(set(narrower) < set(json.loads(original)))
            db.execute("UPDATE kv SET v=json_set(v,'$.policy.operations',json(?)) WHERE k=?",
                       (json.dumps(narrower), slot))
        for path, body, status, done in requests:
            machine(self.owner, key, path, body, 403)
            machine(self.owner, key, status, expected=400)
        with sqlite3.connect(self.db) as db:
            db.execute("UPDATE kv SET v=json_set(v,'$.policy.operations',json(?)) WHERE k=?", (original, slot))
        self.assertEqual(machine(self.owner, key, status), done)
        # A rotated key has the same ID but a different authorization generation.
        new_key = self.owner.send("panel/api-keys", dict(action="rotate", id=identifier))["token"]
        for path, body, status, done in requests:
            machine(self.owner, new_key, path, body, 403)
            machine(self.owner, new_key, status, expected=400)

    def test_schedule_audit_failure_preserves_approved_job_and_its_revision(self):
        key, action, query, decision = self.pause_plan()
        self.owner.send("panel/decision", decision)
        def current():
            return self.owner.send("panel/jobs")["jobs"][0]
        paused = current()
        self.assertTrue(paused["paused"])
        # Older callers may omit revision. Approval still binds this exact job.
        resume = operation(id=query["id"], paused=False)
        proposal = machine(self.owner, key, action, resume, 202)
        decision = dict(id=proposal["operation_id"], approve=True)
        with sqlite3.connect(self.db) as db:
            db.execute("""CREATE TRIGGER reject_schedule BEFORE INSERT ON events
                WHEN NEW.kind='schedule' BEGIN SELECT RAISE(FAIL,'audit unavailable'); END""")
        self.owner.send("panel/decision", decision, 400)
        self.assertEqual(machine(self.owner, key, action, resume)["state"], "failed")
        self.assertEqual(current(), paused)
        self.owner.send("panel/job-save", {"job":paused | {"title":"Edited"}}, 400)
        self.owner.send("panel/job-delete", {"id":paused["id"]}, 400)
        self.assertEqual(current(), paused)
        with sqlite3.connect(self.db) as db:
            db.execute("DROP TRIGGER reject_schedule")
        self.owner.send("panel/decision", decision, 400)
        self.assertEqual(machine(self.owner, key, action, resume)["state"], "failed")
        self.assertEqual(current(), paused)

    def test_decision_audit_failure_never_consumes_or_starts_the_approval(self):
        key, action, query, decision = self.pause_plan()
        with sqlite3.connect(self.db) as db:
            db.execute("""CREATE TRIGGER reject_review BEFORE INSERT ON event_text
                WHEN json_extract(NEW.meta,'$.presentation.key') IN ('server.receipt.approve','server.receipt.reject')
                BEGIN SELECT RAISE(FAIL,'review unavailable'); END""")
        try:
            for approve in (True, False):
                self.owner.send("panel/decision", decision | dict(approve=approve), 400)
                self.assertFalse(self.owner.send("panel/jobs")["jobs"][0]["paused"])
                self.assertEqual(machine(self.owner, key, action, query, 202)["state"], "pending")
                self.assertEqual(self.owner.send("panel/inbox")["decisions"], 1)
        finally:
            with sqlite3.connect(self.db) as db:
                db.execute("DROP TRIGGER reject_review")
        completed = self.owner.send("panel/decision", decision)
        self.assertEqual(completed["state"], "done")
        self.assertEqual(machine(self.owner, key, action, query)["state"], "done")
        self.assertTrue(self.owner.send("panel/jobs")["jobs"][0]["paused"])

    def test_completion_retries_only_the_receipt_and_reports_unrecoverable_writes(self):
        from concurrent.futures import ThreadPoolExecutor
        for persistent in (False, True):
            with self.subTest(persistent=persistent):
                key, action, query, decision = self.pause_plan("updates" if persistent else "inventory")
                status = "control/operations/" + decision["id"]
                with sqlite3.connect(self.db) as db:
                    db.execute("""CREATE TRIGGER block_receipt BEFORE UPDATE ON kv
                        WHEN OLD.k GLOB 'receipt:*' AND json_extract(OLD.v,'$.state')='running'
                        BEGIN SELECT RAISE(FAIL,'result unavailable'); END""")
                try:
                    with ThreadPoolExecutor(max_workers=1) as pool:
                        request = pool.submit(self.owner.send, "panel/decision", decision)
                        deadline = time.monotonic() + 6
                        while time.monotonic() < deadline:
                            with sqlite3.connect(self.db) as db:
                                paused = db.execute("SELECT json_extract(v,'$.paused') FROM kv WHERE k=?",
                                                    ("job:" + query["id"],)).fetchone()[0]
                            if paused:
                                break
                            time.sleep(.015)
                        self.assertTrue(paused)
                        if not persistent:
                            time.sleep(.1)
                            self.assertEqual(machine(self.owner,key,status)["state"],"running")
                            with sqlite3.connect(self.db) as db:
                                db.execute("DROP TRIGGER block_receipt")
                        reply = request.result(timeout=6)
                finally:
                    with sqlite3.connect(self.db) as db:
                        db.execute("DROP TRIGGER IF EXISTS block_receipt")
                expected = "unknown" if persistent else "done"
                self.assertEqual(reply["state"], expected)
                self.assertEqual(machine(self.owner,key,status)["state"],expected)
                self.assertEqual(machine(self.owner,key,action,query)["state"],expected)
                self.owner.send("panel/decision",decision,400)
                inbox = self.owner.send("panel/inbox")
                row = next(item for item in inbox["items"] if item.get("operation_id") == decision["id"])
                self.assertEqual(row["state"],expected)
                self.assertEqual(row["id"], decision["id"] + "-" + expected)
                self.assertFalse(row["can_decide"])
                if persistent:
                    self.assertIn("Check the actual result", row["result"]["error"])
                    for tag, hint in [("de","nicht erneut"),("ru","Не отправляйте"),("en","Do not send")]:
                        observed=machine(self.owner,key,status,**{"X-Arivo-Language":tag})
                        self.assertEqual(observed["state"],"unknown")
                        self.assertEqual(observed["operation_id"],decision["id"])
                        self.assertEqual(observed["result_error_key"],"server.receipt.verify")
                        self.assertIn(hint,observed["result"]["error"])
                        self.assertEqual(list(observed["result"]),["error"])
                with sqlite3.connect(self.db) as db:
                    self.assertEqual(db.execute("SELECT count(*) FROM events JOIN event_text ON event_id=events.id WHERE kind='schedule' AND json_extract(meta,'$.presentation.key')='server.scheduled_run.paused'").fetchone()[0],
                                     2 if persistent else 1)

    def test_read_receipt_never_approves_and_retries_are_idempotent(self):
        rights=policy(zones=["panel"],rights=["read","change"],mode="ask")
        identifier,token=self.issue(rights)
        path="control/panel/save-settings"
        number=str(uuid.uuid4())
        body={"request_id":number,"style":"light"}
        proposal=machine(self.owner,token,path,body,202)
        self.assertEqual(proposal["state"],"pending")
        self.assertNotIn("style",self.owner.send("panel/settings"))
        inbox=self.owner.send("panel/inbox",{"action":"read-all"})
        self.assertEqual(inbox["unread"],0)
        self.assertEqual(inbox["decisions"],1)
        self.assertEqual(machine(self.owner,token,path,body,202)["operation_id"],number)
        machine(self.owner,token,path,body|{"style":"dark"},400)
        machine(self.owner,token,"control/panel/decision",dict(id=number,approve=True),403)
        decision=dict(id=number,approve=True)
        self.owner.send("panel/decision",decision)
        self.assertEqual(self.owner.send("panel/settings"),{"style":"light"})
        self.owner.send("panel/decision",decision,400)
        self.assertEqual(machine(self.owner,token,"control/operations/"+number)["state"],"done")
        self.assertEqual(machine(self.owner,token,path,body)["state"],"done")
        pending=machine(self.owner,token,path,dict(style="dark",request_id=str(uuid.uuid4())),202)
        self.owner.send("panel/api-keys",dict(action="revoke",id=identifier))
        self.owner.send("panel/decision",dict(id=pending["operation_id"],approve=True),400)
        self.assertEqual(self.owner.send("panel/settings"),{"style":"light"})

    def test_direct_write_filtered_discovery_and_expiry(self):
        rights=policy(zones=["servers"],rights=["read","change"],mode="allow")
        key,token=self.issue(rights)
        spec=machine(self.owner,token,"openapi.json")
        self.assertNotIn("/nodes/{node}/deploy",spec["paths"])
        path="control/nodes/local/save-storage"
        req=str(uuid.uuid4())
        self.assertEqual(machine(self.owner,token,path,dict(minutes=5),**{"Idempotency-Key":req})["state"],"done")
        self.assertEqual(self.owner.node("storage")["minutes"],5)
        self.owner.node("save-storage",dict(minutes=1,request_id=str(uuid.uuid4())))
        self.assertEqual(machine(self.owner,token,path,dict(minutes=5,request_id=req))["state"],"done")
        self.assertEqual(self.owner.node("storage")["minutes"],1)
        version=next(v["version"] for v in self.owner.send("panel/api-keys", {"action":"list"})["keys"] if v["id"]==key)
        self.owner.send("panel/api-keys",dict(action="edit",id=key,name="readonly",version=version,policy=policy()))
        machine(self.owner,token,path,dict(minutes=1,request_id=str(uuid.uuid4())),403)
        self.owner.send("panel/api-keys",dict(action="create",name="past",expires=int(time.time())-10,policy=policy()),400)


if __name__=="__main__":
    from identity_scenarios import Identities
    from http_scenarios import run_scenarios
    run_scenarios()
