"""Isolated API contracts for reports, history, observers and diagnosis."""
import json
from pathlib import Path
import sqlite3
import time
import unittest
import uuid
from control_scenarios import machine, policy
from http_scenarios import serve, operation


class Insights(unittest.TestCase):
    def setUp(self):
        fixture=serve()
        self.owner, code, args=fixture.__enter__()
        self.addCleanup(fixture.__exit__,None,None,None)
        self.owner.enroll(code)
        self.db=Path(args[-1])/"arivo.sqlite"
        self.now=int(time.time())
        self.app="store:prod"
        self.commit="4"*40
        self.release="a"*32
        self.set_active(self.release,self.commit)

    def set_active(self,release,commit):
        config=dict(project="store",instance="prod",method="docker",source="Dockerfile",
                    repo="https://git.example.org/team/shop",branch="main",env={"TOKEN":"never-public"})
        runtime=dict(release=release,revision=commit,targets=["docker:store"],running=True,changed=self.now)
        with sqlite3.connect(self.db) as con:
            con.execute("INSERT OR REPLACE INTO kv VALUES(?,?)",("instance:"+self.app,json.dumps(dict(config=config,runtime=runtime))))

    def token(self,zones,scope=False):
        target={"node":"local"}
        if scope:
            target.update(project="store",instance="prod")
        return self.owner.send("panel/api-keys",dict(action="create",name="reader-"+uuid.uuid4().hex[:8],
            policy=policy(zones=zones,targets=[target],full_spec=True)))["token"]

    def test_host_chart_matches_only_recorded_service_cpu_on_the_same_boot(self):
        overview=self.owner.node("overview")
        cores=overview["logical_cpus"]
        self.assertGreater(cores,0)
        self.assertEqual(cores,overview["host"]["cores"])
        at=(overview["ts"]//60-1)*60
        # The host, a complete child series, a partial row and a synthetic
        # project parent share this timestamp. No actual processes are polled.
        with sqlite3.connect(self.db) as con:
            con.executemany("INSERT INTO samples(resolution,ts,series,cpu,elapsed) VALUES (60,?,?,?,?)",[
                (at,"host",25,60),(at,"docker:child",100,60),
                (at,"docker:partial",99,10),(at,"project:store:prod",100,60)])
        points=self.owner.node("history",{"range":21600})
        selected=next(row for row in points if row["ts"]==at)
        self.assertEqual((selected["step"],selected["cpu"]),(60,25))
        result=self.owner.node("cpu-interval",dict(ts=at,step=selected["step"]))
        if at>=overview["ts"]-overview["uptime"]:
            self.assertEqual(result["cpu"],selected["cpu"])
            self.assertEqual(result["recorded"],1)
            self.assertEqual(result["items"][0]["id"],"docker:child")
            self.assertAlmostEqual(result["items"][0]["host"],100/cores)
        else:
            self.assertEqual(result["items"],[])
        self.assertTrue(result["partial"])
        self.assertEqual(self.owner.node("cpu-interval",dict(ts=at-60,step=60))["items"],[])
        self.owner.node("cpu-interval",dict(ts=at+1,step=60),400)

    def test_dns_read_is_bound_to_the_deployed_name_and_is_not_https_issuance(self):
        with sqlite3.connect(self.db) as con:
            row=json.loads(con.execute("SELECT v FROM kv WHERE k=?",("instance:"+self.app,)).fetchone()[0])
            row["config"]["domains"]=["shop.invalid"]
            con.execute("UPDATE kv SET v=? WHERE k=?",(json.dumps(row),"instance:"+self.app))
        cfg={"id":self.app,"domain":"shop.invalid","release":self.release}
        observed=self.owner.node("domain-dns",cfg)
        self.assertEqual(observed["status"],"unknown")
        self.assertEqual(observed["a"]+observed["aaaa"],[])
        self.assertIsNone(observed["expected"])
        self.assertTrue(observed["observed"] and observed["resolver"])
        self.assertFalse(any(k in observed for k in ("tls","http_status","ready","retry")))
        self.owner.node("domain-dns",cfg|{"domain":"other.invalid"},400)
        self.owner.node("domain-dns",cfg|{"release":"b"*32},400)
        self.owner.node("domain-check",operation(**(cfg|{"release":"b"*32}),report=True),400)
        limited=self.token(["applications","network"],True)
        machine(self.owner,limited,"control/nodes/local/domain-dns",cfg,403)
        with sqlite3.connect(self.db) as con:
            after=json.loads(con.execute("SELECT v FROM kv WHERE k=?",("instance:"+self.app,)).fetchone()[0])
        self.assertEqual(row,after)

    def test_personal_templates_and_code_profiles(self):
        reader=self.token(["applications","personal"])
        denied=self.token(["applications"])
        unrelated=self.token(["servers"])
        limited=self.token(["applications","personal"],True)
        writer=self.owner.send("panel/api-keys",dict(action="create",name="my-templates",policy=policy(
            zones=["applications","personal"],rights=["read","change","delete"],mode="allow")))["token"]
        def api(key,op,body,status=200):
            return machine(self.owner,key,"control/"+op,body,status)
        def rpc(key,name,body,error=False):
            packet=dict(jsonrpc="2.0",id=19,method="tools/call",params=dict(name=name,arguments=body))
            result=machine(self.owner,key,"mcp",packet)["result"]
            self.assertEqual(result["isError"],error,result)
            if not error:
                return json.loads(result["content"][0]["text"])
        template=dict(id=self.app,release=self.release)
        scope=dict(node="local")
        for key in [denied,limited,unrelated]:
            api(key,"nodes/local/personal-preview",template,403)
            api(key,"panel/personal-templates",scope,403)
            rpc(key,"node_personal_preview",scope|template,True)
            rpc(key,"panel_personal_templates",scope,True)
        profiles=api(reader,"nodes/local/code-profiles",{})
        self.assertIn("python-bot",[r["id"] for r in profiles["profiles"]])
        self.assertEqual(profiles,rpc(reader,"node_code_profiles",scope))
        for tag,worker in [("en","Background worker"),("ru","Фоновый обработчик"),("de","Hintergrundprozess")]:
            headers={"X-Arivo-Language":tag}
            direct=machine(self.owner,reader,"control/nodes/local/code-profiles",{},**headers)
            body=dict(jsonrpc="2.0",id=19,method="tools/call",params=dict(name="node_code_profiles",arguments=scope))
            response=machine(self.owner,reader,"mcp",body,**headers)["result"]
            self.assertFalse(response["isError"])
            self.assertEqual(json.loads(response["content"][0]["text"]),direct)
            self.assertEqual(direct,self.owner.node("code-profiles",{},**headers))
            for source,row in zip(profiles["profiles"],direct["profiles"],strict=True):
                for key in ("id","mode","port","build","start","reason","method","labels"):
                    self.assertEqual(row[key],source[key])
                if row["mode"]=="worker":
                    self.assertIn(worker,row["label"])
        api(unrelated,"nodes/local/code-profiles",{},403)
        rpc(unrelated,"node_code_profiles",scope,True)
        preview=api(reader,"nodes/local/personal-preview",template)
        self.assertEqual(preview,rpc(reader,"node_personal_preview",scope|template))
        self.assertNotIn("never-public",json.dumps(preview))
        self.assertEqual(preview["recipe"]["config"]["env"],{})
        self.assertIn("TOKEN",preview["recipe"]["fields"])
        self.assertEqual(api(reader,"panel/personal-templates",scope)["items"],[])
        create=dict(**scope,**template,plan=preview["plan"],name="Web app",confirm=True)
        for override in [dict(confirm=False),dict(plan="stale"),dict(release="stale"),dict(config=dict(start="wrong"))]:
            self.owner.send("panel/personal-save",create|override,400)
        request=operation(**create)
        api(reader,"panel/personal-save",request,403)
        rpc(reader,"panel_personal_save",request,True)
        proposal=rpc(writer,"panel_personal_save",request)
        self.assertEqual(proposal["state"],"pending")
        self.assertEqual(api(reader,"panel/personal-templates",scope)["items"],[])
        self.owner.send("panel/decision",dict(id=request["request_id"],approve=True))
        items=rpc(reader,"panel_personal_templates",scope)["items"]
        self.assertEqual(len(items),1)
        item=items[0]
        self.assertEqual(item["name"],"Web app")
        self.assertEqual(item["secrets"],["TOKEN"])
        self.assertEqual(item["fields"],{})
        self.assertEqual(item["category"],"My templates")
        self.assertEqual(item["metadata_keys"]["notice"],"server.personal.notice")
        self.assertEqual(self.owner.send("panel/personal-save",create)["id"],item["id"])
        target=dict(**scope,id=item["id"])
        saved=api(reader,"panel/personal-template",target)
        self.assertEqual(saved,rpc(reader,"panel_personal_template",target))
        self.assertEqual(saved["recipe"],preview["recipe"])
        self.assertEqual(saved["recipe"]["fields"]["TOKEN"],"Токен")
        self.assertEqual(saved["display"]["fields"]["TOKEN"],"Token")
        for tag,category,label in [("de","Meine Vorlagen","Token"),("en","My templates","Token"),("ru","Мои","Токен")]:
            headers={"X-Arivo-Language":tag}
            details=machine(self.owner,reader,"control/panel/personal-template",target,**headers)
            packet=dict(jsonrpc="2.0",id=12,method="tools/call",
                params=dict(name="panel_personal_template",arguments=target))
            answer=machine(self.owner,reader,"mcp",packet,**headers)["result"]
            self.assertFalse(answer["isError"])
            self.assertEqual(details,json.loads(answer["content"][0]["text"]))
            self.assertEqual(details,self.owner.send("panel/personal-template",target,**headers))
            self.assertEqual(details["plan"],preview["plan"])
            self.assertEqual(details["recipe"],preview["recipe"])
            self.assertEqual(details["name"],"Web app")
            self.assertEqual(details["category"],category)
            self.assertEqual(details["display"]["fields"]["TOKEN"],label)
            self.assertNotIn("never-public",json.dumps(details))
        self.assertNotIn("never-public",json.dumps(saved))
        catalog=self.owner.node("templates")
        self.assertTrue(catalog)
        self.assertFalse(any(row["id"]==item["id"] for row in catalog))
        # A corrupt saved row must not become deployable or return its values.
        with sqlite3.connect(self.db) as con:
            storage_key="personal:"+item["id"]
            original=con.execute("SELECT v FROM kv WHERE k=?",(storage_key,)).fetchone()[0]
            self.assertNotIn("never-public",original)
            changed=json.loads(original)
            changed["recipe"]["config"]["env"]={"TOKEN":"not-to-be-returned"}
            con.execute("UPDATE kv SET v=? WHERE k=?",(json.dumps(changed),storage_key))
        self.assertNotIn("not-to-be-returned",json.dumps(api(reader,"panel/personal-template",target,400)))
        with sqlite3.connect(self.db) as con:
            con.execute("UPDATE kv SET v=? WHERE k=?",(original,storage_key))
        self.assertEqual(self.owner.node("dependencies",dict(id=self.app))["release"],self.release)
        self.set_active("f"*32,"5"*40)
        self.owner.send("panel/personal-save",create,400)
        self.assertEqual(api(reader,"panel/personal-template",target),saved)
        delete=operation(**target,confirm=True,plan=saved["plan"])
        self.owner.send("panel/personal-delete",delete|dict(plan="stale"),400)
        rpc(denied,"panel_personal_delete",delete,True)
        api(denied,"panel/personal-delete",delete,403)
        self.assertEqual(api(writer,"panel/personal-delete",delete,202)["state"],"pending")
        self.owner.send("panel/decision",dict(id=delete["request_id"],approve=True))
        self.assertEqual(self.owner.send("panel/personal-templates")["items"],[])
        cfg=dict(project="new",instance="prod",method="systemd",repo="https://git.example.test/team/bot",
                 branch="main",start="exec python3 bot.py")
        for mode,properties in [("webhook",{}),("worker",{"port":8080}),("polling",{"port":8080,"domains":["app.example.test"]})]:
            self.owner.node("preview",operation(config=cfg|properties,delivery=mode),400)

    def test_saved_personal_templates_enforce_origin_exceptions_in_http_mcp_and_groups(self):
        import secrets
        from http_smoke import Panel

        def save(source, name):
            draft = self.owner.node("personal-preview", dict(id=source, release=self.release))
            return self.owner.send("panel/personal-save", dict(node="local", id=source,
                release=self.release, name=name, plan=draft["plan"], confirm=True))

        def rights(blocked, operation="node.projects", write=False):
            return policy(zones=["applications", "personal"],
                          rights=["read", "delete"] if write else ["read"], mode="allow",
                          rules=[dict(operation=operation, node="local", resource=blocked, mode="deny")])

        def issue(access):
            return self.owner.send("panel/api-keys", dict(action="create",
                name="templates-"+uuid.uuid4().hex[:6], policy=access))["token"]

        def api(token, name, args, status=200):
            return machine(self.owner, token, "control/panel/personal-"+name, args, status)

        def rpc(token, name, args, denied=False):
            packet = dict(jsonrpc="2.0", id=11, method="tools/call",
                params=dict(name="panel_personal_"+name, arguments=args))
            result = machine(self.owner, token, "mcp", packet)["result"]
            self.assertEqual(result["isError"], denied)
            if not denied:
                return json.loads(result["content"][0]["text"])

        def member(direct, group_policy):
            name = "reader"+uuid.uuid4().hex[:8]
            group = self.owner.send("panel/team", dict(action="group-create", name=name,
                role="operator", policy=group_policy))["group"]
            invitation = self.owner.send("panel/team", dict(action="invite", name=name,
                role="operator", policy=direct, groups=[group["id"]]))
            guest = Panel(self.owner.base)
            guest.token = guest.send("auth/join", dict(name=name, code=invitation["code"],
                password=secrets.token_urlsafe(24)))["token"]
            return guest

        hidden = save(self.app, "Private origin")
        sibling = "store:test"
        with sqlite3.connect(self.db) as db:
            record = json.loads(db.execute("SELECT v FROM kv WHERE k=?", ("instance:"+self.app,)).fetchone()[0])
            record["config"]["instance"] = "test"
            db.execute("INSERT INTO kv VALUES(?,?)", ("instance:"+sibling, json.dumps(record)))
            # The saved origin, not a live instance or caller-supplied value, anchors access.
            db.execute("DELETE FROM kv WHERE k=?", ("instance:"+self.app,))
        visible = save(sibling, "Allowed origin")
        scope = dict(node="local")
        private = dict(**scope, id=hidden["id"])
        public = dict(**scope, id=visible["id"])
        remove = operation(**private, plan=hidden["plan"], confirm=True)
        token = issue(rights(self.app, write=True))
        items = api(token, "templates", scope)
        self.assertEqual([row["id"] for row in items["items"]], [visible["id"]])
        self.assertEqual(items, rpc(token, "templates", scope))
        self.assertNotIn("Private origin", json.dumps(items))
        api(token, "template", private | {"origin": sibling}, 403)
        rpc(token, "template", private, True)
        api(token, "delete", remove, 403)
        rpc(token, "delete", remove, True)
        self.assertEqual(api(token, "template", public)["origin"], sibling)
        self.assertEqual(rpc(token, "template", public)["origin"], sibling)
        self.assertEqual(self.owner.send("panel/personal-template", private)["origin"], self.app)
        self.assertEqual(self.owner.send("panel/inbox")["decisions"], 0)

        no_view = issue(rights(self.app, "panel.personal-template", True))
        self.assertEqual(api(no_view, "templates", scope), items)
        api(no_view, "template", private, 403)
        api(no_view, "delete", remove, 403)
        api(issue(rights(self.app, "panel.personal-delete", True)), "delete", remove, 403)
        subset = api(issue(rights(self.app, "panel.personal-templates")), "templates", scope)
        self.assertEqual([row["id"] for row in subset["items"]], [visible["id"]])
        # Each grant is evaluated as a whole. A projects-only group cannot
        # complete an otherwise forbidden personal assignment.
        guest = member(rights(self.app), policy(zones=["applications"]))
        guest.send("panel/personal-template", private, 403)
        self.assertEqual(guest.send("panel/personal-templates", scope), items)
        split = member(rights(self.app), rights(self.app, "panel.personal-template"))
        self.assertEqual(split.send("panel/personal-templates", scope), items)
        split.send("panel/personal-template", private, 403)
        combined = member(rights(self.app), rights(sibling))
        rows = combined.send("panel/personal-templates", scope)["items"]
        self.assertEqual({row["id"] for row in rows}, {hidden["id"], visible["id"]})
        self.assertEqual(combined.send("panel/personal-template", private)["origin"], self.app)
        allowed = operation(**public, plan=visible["plan"], confirm=True)
        self.assertEqual(api(token, "delete", allowed, 202)["state"], "pending")
        self.owner.send("panel/decision", dict(id=allowed["request_id"], approve=True))
        self.assertEqual(api(token, "delete", allowed)["state"], "done")
        self.assertEqual(api(token, "templates", scope)["items"], [])

    def test_old_disk_history_stays_bound_to_the_same_series_after_a_language_change(self):
        import hashlib
        old="Системные журналы"
        key=hashlib.sha256(("logs:"+old+":/var/log").encode()).hexdigest()
        area=dict(name=old,key=key,kind="logs",warning="",project="",source="",filesystem="",used=41)
        current=dict(checked=self.now,cursor=1,items=[area],total=1,visited=1,warnings=[])
        points=[dict(at=self.now-3600,bytes=23),dict(at=self.now,bytes=41)]
        with sqlite3.connect(self.db) as con:
            con.executemany("INSERT INTO kv VALUES(?,?)",[("disk-report",json.dumps(current)),("disk-series",json.dumps({key:points}))])
        reader=self.token(["disks"])
        for tag,title in [("de","Systemprotokolle"),("ru",old),("en","System logs")]:
            headers={"X-Arivo-Language":tag}
            report=machine(self.owner,reader,"control/nodes/local/disk-overview",{},**headers)
            self.assertEqual(report["items"][0]["name"],title)
            self.assertEqual(report["items"][0]["key"],key)
            self.assertEqual(report["checked"],self.now)
            self.assertEqual(report["cursor"],1)
            history=machine(self.owner,reader,"control/nodes/local/disk-history",dict(key=key),**headers)
            self.assertEqual(history,dict(key=key,points=points))
        with sqlite3.connect(self.db) as con:
            self.assertEqual(json.loads(con.execute("SELECT v FROM kv WHERE k='disk-report'").fetchone()[0]),current)

    def test_storage_and_systemd_scopes_do_not_expand_through_jobs_or_mcp(self):
        reader=self.token(["disks"])
        limited=self.token(["disks","systemd"],True)
        denied=self.token(["applications"])
        def api(key,op,body,status=200):
            return machine(self.owner,key,"control/nodes/local/"+op,body,status)
        self.assertEqual(api(reader,"disk-overview",{})["items"],[])
        api(reader,"disk-history",{"key":"missing"},400)
        for key in [limited,denied]:
            api(key,"disk-overview",{},403)
        paths=machine(self.owner,denied,"openapi.json")["paths"]
        ops=["disk-overview","disk-history","disk-scan","disk-devices","disk-mount-plan",
             "disk-mount","unit-info","unit-plan","unit-apply"]
        for op in ops:
            self.assertIn("/nodes/{node}/"+op,paths)
            api(denied,op,{"request_id":str(uuid.uuid4())},403)
        for op in ["disk-scan","disk-mount","unit-apply"]:
            api(reader,op,{"request_id":str(uuid.uuid4())},403)
        for key,allowed in [(reader,True),(denied,False),(limited,False)]:
            rpc=dict(jsonrpc="2.0",id=45,method="tools/call",params=dict(name="node_disk_overview",arguments={"node":"local"}))
            self.assertEqual(machine(self.owner,key,"mcp",rpc)["result"]["isError"],not allowed)
        job=dict(title="Measure",action="disks",targets=["local"],cron="0 5 * * *",zone="UTC",paused=True)
        scheduler=self.owner.send("panel/api-keys",dict(action="create",name="calendar",
            policy=policy(zones=["automation"],rights=["read","change"],mode="allow")))["token"]
        machine(self.owner,scheduler,"control/panel/job-save",dict(job=job,request_id=str(uuid.uuid4())),403)
        saved=self.owner.send("panel/job-save",{"job":job})
        for op in ["job-pause","job-run"]:
            machine(self.owner,scheduler,"control/panel/"+op,dict(id=saved["id"],request_id=str(uuid.uuid4())),403)
        self.owner.send("panel/job-delete",{"id":saved["id"]})

    def test_map_scope_hides_unrelated_vertices_links_and_impact_for_http_and_mcp(self):
        other = "private:prod"
        config = dict(project="private", instance="prod", method="docker", source="postgres:17",
                      env={"DATABASE_URL": "not-a-public-value"})
        runtime = dict(release="b"*32, revision="", targets=["docker:other-db"], running=True, changed=self.now)
        with sqlite3.connect(self.db) as con:
            con.execute("INSERT INTO kv VALUES(?,?)", ("instance:"+other, json.dumps(dict(config=config,runtime=runtime))))
        path, target = "control/panel/infrastructure", {"node":"local"}
        self.owner.node("monitor-infrastructure", {}, 403)
        tree = self.owner.send("panel/infrastructure", target)
        self.assertNotIn("not-a-public-value",json.dumps(tree))
        self.assertNotIn("never-public", json.dumps(tree))
        by_owner = {r["owner"]:k for k,r in tree["objects"].items() if r["kind"]=="instance"}
        link = {"node":"local", "other_node":"local", "action":"add",
                "from":by_owner[other],"to":by_owner[self.app]}
        reader = self.token(["infrastructure"],True)
        denied = self.token(["applications"])
        writer = self.owner.send("panel/api-keys",dict(action="create", name="map-author",
            policy=policy(zones=["infrastructure"],rights=["read","change"],mode="allow")))["token"]
        for key in [reader,denied]:
            machine(self.owner,key,path+"-link",operation(**link),403)
        machine(self.owner,denied,path,target,403)
        proposal=machine(self.owner,writer,path+"-link",operation(**link),202)
        self.assertEqual(proposal["state"],"pending")
        self.assertIn(other,proposal["summary"]["Потребитель"])
        label=proposal["summary_display"]["Потребитель"]["labels"]["value"]
        self.assertEqual(label["key"],"server.map.entry")
        self.assertEqual(label["args"]["label"],{"key":"server.value.literal","args":{"value":other}})
        inspect=target|dict(target_type="instance",target=self.app,impact=True)
        self.assertFalse(machine(self.owner,writer,path,inspect)["affected"])
        self.owner.send("panel/decision",dict(id=proposal["operation_id"],approve=True))
        self.assertEqual(machine(self.owner,writer,path,inspect)["affected"][0]["label"],other)
        for tag,title in [("en","Added manually"),("de","Manuell hinzugefügt"),("ru","Добавлено вручную")]:
            graph=machine(self.owner,writer,path,target,**{"X-Arivo-Language":tag})
            manual=[e for e in graph["links"] if e["evidence"]=="manual"]
            self.assertEqual(len(manual),1)
            self.assertEqual(manual[0]["reason"],title)
            self.assertEqual(manual[0]["from"],link["from"])
            self.assertEqual(manual[0]["to"],link["to"])
        self.assertFalse(machine(self.owner,reader,path,inspect)["affected"])
        selected=machine(self.owner,reader,path,target|dict(all=True,target=other,target_type="instance"))
        self.assertIsNone(selected["selected"])
        self.assertTrue(all(r["owner"]==self.app for r in selected["objects"].values()))
        self.assertNotIn(by_owner[other],json.dumps(selected))
        for key,allowed in [(reader,True),(denied,False)]:
            rpc=dict(jsonrpc="2.0",id=4,method="tools/call",params=dict(name="panel_infrastructure",arguments=target))
            result=machine(self.owner,key,"mcp",rpc)["result"]
            self.assertEqual(result["isError"],not allowed)
            self.assertNotIn(other,json.dumps(result))
        self.owner.send("panel/infrastructure-link",link|dict(action="remove"))
        self.assertFalse(machine(self.owner,writer,path,inspect)["affected"])
        paths=machine(self.owner,reader,"openapi.json")["paths"]
        for op in ["ssh-users","ssh-access","ssh-plan","ssh-apply"]:
            self.assertIn("/nodes/{node}/"+op,paths)
            machine(self.owner,reader,"control/nodes/local/"+op,{},403)

    def test_stopped_instance_is_not_an_outage_and_missing_data_is_scoped_to_its_release(self):
        node = self.owner.node
        with sqlite3.connect(self.db) as db:
            app=json.loads(db.execute("SELECT v FROM kv WHERE k=?",("instance:"+self.app,)).fetchone()[0])
            app["runtime"]["running"]=False
            db.execute("UPDATE kv SET v=? WHERE k=?",(json.dumps(app),"instance:"+self.app))
        node("advisory-check",operation(vendor=False))
        result=node("advisories")
        self.assertNotIn("без ответа",json.dumps(result,ensure_ascii=False))
        self.assertEqual(result["instance_checks"],[dict(id=self.app,stopped=True,unavailable=False)])
        self.assertEqual(result["vendor_state"],"local")
        self.set_active("f"*32,self.commit)
        self.assertFalse(node("advisories")["instance_checks"])

    def test_viewer_language_never_rewrites_component_origins_or_waiver_keys(self):
        package=dict(name="sample",version="2.0.4",ecosystem="npm")
        document={"format":"arivo.ci.v1","artifact":self.commit,"private":"never-public","components":[package]}
        self.owner.node("dependency-attach",operation(id=self.app,document=document,artifact=self.commit,
                        confirm=True,release=self.release))
        key="b"*64
        report={"checked":self.now,"items":[dict(key=key,name="sample",version="2.0.4",fixed="",
                status="review",code="ADV-SAMPLE",confidence="report",artifact=self.commit,instances=[self.app],
                source="Component or CI report",labels={"source":{"key":"server.evidence.source","args":{}}})],
                "releases":{self.app:self.release},"warnings":["Previously saved evidence"],
                "vendor_state":"unavailable","vendor_error":"Temporarily offline",
                "labels":{"vendor_error":{"key":"server.evidence.unavailable","args":{
                    "vendor":"Ubuntu","reason":{"key":"server.evidence.timeout","args":{}}}}}}
        with sqlite3.connect(self.db) as con:
            con.execute("INSERT OR REPLACE INTO kv VALUES(?,?)",("support:observations",json.dumps(report)))
        note="review later · Филиал Ä"
        self.owner.node("advisory-defer",operation(key=key,reason=note,until=self.now+3600))
        def saved():
            with sqlite3.connect(self.db) as con:
                return dict(con.execute("SELECT k,v FROM kv WHERE k LIKE 'dependencies:%' OR k LIKE 'support:%'"))
        original=saved()
        readers=self.token(["dependencies"],True)
        advisories=self.token(["advisories"])
        for tag, ci, source, timeout in [
            ("en","CI report","Component or CI report","timed out"),
            ("ru","Отчёт CI","Отчёт состава или CI","истекло время"),
            ("de","CI-Bericht","Komponenten- oder CI-Bericht","Zeitüberschreitung")]:
            self.owner.send("auth/language",{"language":tag})
            headers={"X-Arivo-Language":tag}
            for data in [self.owner.node("dependencies",dict(id=self.app)),
                         machine(self.owner,readers,"control/nodes/local/dependencies",dict(id=self.app),**headers)]:
                self.assertEqual(data["files"],["Отчёт CI"])
                self.assertEqual(data["display"]["files"],[ci])
                self.assertEqual(data["release"],self.release)
                self.assertEqual(data["artifact"],self.commit)
                self.assertNotIn("never-public",json.dumps(data))
                item=data["items"][0]
                self.assertFalse(item["editable"])
                self.assertEqual(item["source"],"Отчёт CI")
                self.assertEqual(item["display"]["source"],ci)
            data=machine(self.owner,advisories,"control/nodes/local/advisories",dict(status="deferred"),**headers)
            item=data["items"][0]
            self.assertEqual(item["source"],report["items"][0]["source"])
            self.assertEqual(item["display"]["source"],source)
            self.assertEqual(item["key"],key)
            self.assertEqual(item["deferred"]["reason"],note)
            self.assertIn(timeout,data["vendor_error"])
            self.assertEqual(data["warning_labels"][0]["args"]["text"],"Previously saved evidence")
            self.assertEqual(saved(),original)

    def test_build_bound_reports_defer_and_replacement(self):
        node=self.owner.node
        self.assertFalse(node("dependencies",dict(id=self.app))["reported"])
        doc={"format":"arivo.ci.v1","artifact":self.commit,"private":"never-public","components":[
            dict(name="example-lib",version="1.0",ecosystem="npm",advisories=[dict(id="GHSA-test",fixed="1.3",severity="high")])]}
        body=dict(id=self.app,document=doc,artifact=self.commit,confirm=True,release=self.release)
        node("dependency-attach",operation(**(body|dict(artifact="f"*40))),400)
        node("dependency-attach",operation(**(body|dict(document=doc|dict(artifact="5"*40)))),400)
        self.assertEqual(node("dependency-attach",operation(**body))["count"],1)
        full=node("dependencies",dict(id=self.app))
        self.assertEqual(full["items"][0]["findings"][0]["fixed"],"1.3")
        self.assertNotIn("never-public",json.dumps(full))
        node("advisory-check",operation(vendor=False))
        review=node("advisories",dict(status="review",query="example-lib"))
        self.assertEqual(review["items"][0]["instances"],[self.app])
        key=review["items"][0]["key"]
        node("advisory-defer",operation(key=key,reason="",until=self.now+500),400)
        node("advisory-defer",operation(key=key,reason="after review",until=self.now+500))
        self.assertEqual(node("advisories",dict(status="deferred"))["items"][0]["deferred"]["reason"],"after review")
        node("advisory-defer",operation(key=key,resume=True))
        self.assertEqual(node("advisories",dict(status="deferred"))["total"],0)
        self.set_active("b"*32,"3"*40)
        self.assertFalse(node("dependencies",dict(id=self.app))["reported"])
        self.assertEqual(node("advisories",dict(query="example-lib"))["total"],0)
        node("dependency-attach",operation(**body),400)

    def test_review_and_apply_need_the_same_instance_and_separate_deploy_authority(self):
        reader=self.token(["applications","dependencies"],True)
        apps=self.token(["applications"],True)
        reports=self.token(["dependencies"],True)
        installer=self.owner.send("panel/api-keys",dict(action="create",name="dep-updater",
            policy=policy(zones=["applications","dependencies"],rights=["read","install"],mode="allow",
                          targets=[dict(node="local",project="store",instance="prod")],full_spec=True)))["token"]
        check=dict(id=self.app,release=self.release,reference="release/latest")
        apply=operation(**check,expires=self.now+800,plan="stale",confirm=True)
        def api(key,op,body,status):
            return machine(self.owner,key,"control/nodes/local/"+op,body,status)
        def rpc(key,op,args):
            body=dict(jsonrpc="2.0",id=17,method="tools/call",
                      params=dict(name="node_"+op.replace("-","_"),arguments=dict(node="local",**args)))
            return machine(self.owner,key,"mcp",body)["result"]
        spec=machine(self.owner,apps,"openapi.json")["paths"]
        for op,body in [("dependency-plan",check),("dependency-apply",apply)]:
            self.assertIn("/nodes/{node}/"+op,spec)
            for key in [apps,reports]:
                api(key,op,body,403)
                self.assertTrue(rpc(key,op,body)["isError"])
            for key in [reader,installer]:
                api(key,op,body|dict(id="other:prod"),403)
                self.assertTrue(rpc(key,op,body|dict(id="other:prod"))["isError"])
        api(reader,"dependency-apply",apply,403)
        self.assertTrue(rpc(reader,"dependency-apply",apply)["isError"])
        # A checked target with no executor cannot become an approved operation.
        api(reader,"dependency-plan",check,400)
        api(installer,"dependency-apply",apply,400)
        self.assertTrue(rpc(installer,"dependency-apply",apply)["isError"])
        self.owner.node("dependency-plan",check|dict(confirm=True),400)
        self.owner.node("dependency-plan",check|dict(release="old"),400)
        self.owner.node("dependency-plan",check|dict(config={"start":"changed"}),400)
        self.owner.node("dependency-apply",operation(**check,plan="stale",confirm=False,expires=self.now+30),400)
        self.assertEqual(self.owner.node("dependencies",dict(id=self.app))["release"],self.release)

    def test_diagnosis_preserves_evidence_and_scopes_across_viewers_api_and_mcp(self):
        token=self.token(["diagnostics"],True)
        denied=self.token(["applications"])
        request=dict(node="local",id=self.app)
        def verify(report, area):
            self.assertEqual(report["id"], self.app)
            self.assertEqual(report["node"], "local")
            row=next(item for item in report["items"] if item["labels"]["area"]["key"]=="server.diagnosis.process")
            self.assertEqual(row["area"],area)
            self.assertEqual(row["status"],"unknown")
            self.assertEqual(row["labels"]["detail"]["key"],"server.diagnosis.unconfirmed")
            self.assertNotIn("never-public", json.dumps(report))
            self.assertNotIn("L-",json.dumps(report))
            return row["labels"]
        previous=None
        for tag, area in [("en","Process"),("ru","Процесс"),("de","Prozess")]:
            self.owner.send("auth/language",{"language":tag})
            fields=verify(self.owner.send("panel/diagnose",request),area)
            if previous is not None:
                self.assertEqual(fields,previous)
            previous=fields
            headers={"X-Arivo-Language":tag}
            direct=machine(self.owner,token,"control/panel/diagnose",request,**headers)
            self.assertFalse(direct["access_log"])
            self.assertEqual(verify(direct,area),fields)
            rpc=dict(jsonrpc="2.0",id=31,method="tools/call",
                     params={"name":"panel_diagnose","arguments":request})
            packet=machine(self.owner,token,"mcp",rpc,**headers)["result"]
            self.assertFalse(packet["isError"])
            report=json.loads(packet["content"][0]["text"])
            self.assertEqual(verify(report,area),fields)
            machine(self.owner,denied,"control/panel/diagnose",request,403,**headers)
        verify(machine(self.owner,token,"control/panel/diagnose",request),"Process")
        machine(self.owner,token,"control/panel/diagnose",request|dict(id="other:prod"),403)

    def test_scoped_api_mcp_and_time_correlation(self):
        token=self.token(["logs","diagnostics","dependencies"],True)
        denied=self.token(["applications"])
        with sqlite3.connect(self.db) as con:
            for project in [self.app, "other:prod"]:
                con.execute("INSERT INTO events(ts,kind,target,message,outcome,login,method,changes) VALUES(?,?,?,?,?,?,?,?)",
                    [self.now,"deploy",project,"limit","done","agent","MCP",json.dumps([dict(field="memory",before=64,after=128)])])
        def api(key,op,body,status=200):
            return machine(self.owner,key,"control/"+op,body,status)
        events=api(token,"nodes/local/timeline",dict(target=self.app,actor="MCP",**{"from":self.now-40,"to":self.now+20}))
        self.assertEqual(len(events["items"]),1)
        self.assertEqual(events["items"][0]["changes"][0]["after"],128)
        api(token,"nodes/local/timeline",{},403)
        api(token,"nodes/local/timeline",dict(target="other:prod"),403)
        api(token,"nodes/local/timeline",dict(target="docker:store"),403)
        for endpoint in ["panel/diagnose","nodes/local/dependencies"]:
            request=dict(id=self.app,node="local")
            reply=api(token,endpoint,request)
            self.assertNotIn("never-public",json.dumps(reply))
            api(denied,endpoint,request,403)
            api(token,endpoint,request|dict(id="other:prod"),403)
        whole=self.token(["availability","advisories"])
        api(whole,"panel/probe-list",dict(node="local"))
        api(whole,"nodes/local/advisories",{})
        api(denied,"nodes/local/advisories",{},403)
        api(denied,"panel/probe-list",dict(node="local"),403)
        for key,name,ok in [(token,"node_dependencies",True),(token,"panel_diagnose",True),(whole,"panel_probe_list",True),
                            (whole,"node_advisories",True),(denied,"panel_diagnose",False),(denied,"node_dependencies",False)]:
            rpc=dict(jsonrpc="2.0",id=31,method="tools/call",params={"name":name,"arguments":{"id":self.app,"node":"local"}})
            self.assertEqual(machine(self.owner,key,"mcp",rpc)["result"]["isError"],not ok)

    def test_observer_history_follows_the_reader_without_a_new_measurement(self):
        check=str(uuid.uuid4())
        watcher=uuid.uuid4().hex
        request=dict(node="local",id=check)
        site=dict(instance=self.app,kind="tcp",host="shop.invalid",port=443,expected=None,code=0)
        history=[
            dict(at=self.now,ok=True,elapsed_ms=120,status=0,detail="Port available",detail_key="server.ops.port_open"),
            dict(at=self.now-300,ok=None,elapsed_ms=0,status=0,detail="older observer"),
        ]
        data=request|dict(observer=watcher,site=site,interval=5,threshold=2,paused=True,next=self.now+3600,
                          last_verified=self.now,failures=0,down_since=None,last_restored=None,last_duration=0,
                          history=history,last_run=0,worker=None,boot=str(uuid.uuid4()))
        encoded=json.dumps(data)
        key="availability:"+check
        with sqlite3.connect(self.db) as con:
            device=dict(id=watcher,name="Observer",control=True,updates=False,fingerprint="fixture",created=1)
            con.execute("INSERT INTO kv VALUES(?,?)",("device:"+watcher,json.dumps(device)))
            con.execute("INSERT INTO kv VALUES(?,?)",(key,encoded))
        for tag,detail in [("de","Port erreichbar"),("ru","Порт доступен"),("en","Port available")]:
            self.owner.send("auth/language",{"language":tag})
            full=self.owner.send("panel/probe-list",request)["items"][0]
            current=self.owner.send("panel/probe-list",{"node":"local"})["items"][0]
            self.assertNotIn("history", current)
            self.assertEqual(full["last"],current["last"])
            self.assertEqual(full["last"],full["history"][0])
            self.assertEqual(full["last"]["detail"],detail)
            self.assertEqual(full["last"]["at"],self.now)
            self.assertEqual(full["state"],"paused")
            self.assertEqual(full["next"],data["next"])
            self.assertEqual(full["history"][1]["labels"]["detail"]["args"]["text"],"older observer")
            self.assertEqual(full["history"][1]["labels"]["detail"]["key"],"server.detail.original")
            schedule=next(row for row in self.owner.send("panel/jobs",{})["builtin"] if row["id"]==check)
            self.assertEqual(schedule["labels"]["cron"]["args"],{"minutes":5})
            self.assertEqual(schedule["next"],[data["next"]])
        with sqlite3.connect(self.db) as con:
            self.assertEqual(con.execute("SELECT v FROM kv WHERE k=?",(key,)).fetchone()[0],encoded)
            self.assertEqual(con.execute("SELECT count(*) FROM deliveries").fetchone()[0],0)

    def test_unavailable_observer_keeps_history_separate_from_failures(self):
        check=str(uuid.uuid4())
        observer = uuid.uuid4().hex
        target=dict(id=check,node="local",observer=observer)
        site=dict(instance=self.app,kind="https",host="shop.invalid",port=443,expected=None,code=200)
        row=target|dict(site=site,interval=10,threshold=2,paused=True,next=self.now+600,
            last_verified=self.now,failures=0,down_since=None,last_restored=None,last_duration=0,history=[],
            last_run=0,worker=None,boot=str(uuid.uuid4()))
        with sqlite3.connect(self.db) as con:
            # An offline observer is still a registered device. A revoked
            # observer has different lifecycle rules and must remain paused.
            device=dict(id=observer,name="Offline",control=False,updates=False,fingerprint="fixture",created=1)
            con.execute("INSERT INTO kv VALUES(?,?)",("device:"+observer,json.dumps(device)))
            con.execute("INSERT INTO kv VALUES(?,?)",("availability:"+check,json.dumps(row)))
        send=lambda op,data,status=200:self.owner.send("panel/"+op,data,status)
        self.owner.node("monitor-observe",dict(site=site),403)
        self.owner.node("monitor-sites",{},403)
        self.assertEqual(send("probe-options",dict(node="local"))["sites"],[])
        send("probe-save",dict(node="local",observer="local",site=site,interval=1,threshold=2),400)
        self.assertEqual(send("probe-run",target)["last"]["ok"],None)
        send("probe-pause",target|dict(paused=False))
        result=send("probe-list",dict(node="local",id=check))["items"][0]
        self.assertEqual(result["state"],"unknown")
        self.assertEqual(result["failures"],0)
        self.assertEqual(len(result["history"]),1)
        self.assertFalse(result["paused"])
        partial=self.token(["availability"])
        self.assertEqual(machine(self.owner,partial,"control/panel/probe-list",{"node":"local"})["items"],[])
        self.assertTrue(any(v["id"]==check for v in send("jobs",{})["builtin"]))
        send("revoke",dict(id=observer))
        disconnected=send("probe-list",dict(node="local",id=check))["items"][0]
        self.assertTrue(disconnected["paused"] and disconnected["detached"])
        self.assertEqual(len(disconnected["history"]),1)
        send("probe-run",target,400)
        send("probe-pause",target|dict(paused=False),400)
        send("probe-delete",target|dict(confirm=True))
        self.assertFalse(send("probe-list",dict(node="local"))["items"])


if __name__=="__main__":
    from http_scenarios import run_scenarios
    run_scenarios()
