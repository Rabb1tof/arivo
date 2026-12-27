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
        self.assertEqual(item["category"],"Мои")
        self.assertEqual(self.owner.send("panel/personal-save",create)["id"],item["id"])
        target=dict(**scope,id=item["id"])
        saved=api(reader,"panel/personal-template",target)
        self.assertEqual(saved,rpc(reader,"panel_personal_template",target))
        self.assertEqual(saved["recipe"],preview["recipe"])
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

    def test_unavailable_observer_keeps_history_separate_from_failures(self):
        check=str(uuid.uuid4())
        target=dict(id=check,node="local",observer="unavailable")
        site=dict(instance=self.app,kind="https",host="shop.invalid",port=443,expected=None,code=200)
        row=target|dict(site=site,interval=10,threshold=2,paused=True,next=self.now+600,
            last_verified=self.now,failures=0,down_since=None,last_restored=None,last_duration=0,history=[],
            last_run=0,worker=None,boot=str(uuid.uuid4()))
        with sqlite3.connect(self.db) as con:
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
        send("probe-delete",target|dict(confirm=True))
        self.assertFalse(send("probe-list",dict(node="local"))["items"])


if __name__=="__main__":
    unittest.main(verbosity=2)
