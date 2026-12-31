"""Black-box checks against an unprivileged panel and its temporary database."""
import json
from pathlib import Path
import sqlite3
import time
import unittest
import uuid

from control_scenarios import machine, policy
from http_scenarios import serve, raw, operation
from automation_scenarios import Controlled, Workflow
from ssh_identity_scenarios import SshIdentity


class Maintenance(unittest.TestCase):
    def setUp(self):
        fixture=serve()
        self.owner, code, args=fixture.__enter__()
        self.addCleanup(fixture.__exit__,None,None,None)
        self.owner.enroll(code)
        self.db=Path(args[-1])/"arivo.sqlite"

    def panel(self,endpoint,**kw):
        return self.owner.send("panel/"+endpoint,kw)

    def test_second_queue_cannot_overwrite_saved_progress_or_contact_targets(self):
        step=dict(target=dict(node="local",id="shop:prod"),server="local",release="old",template=False,
                  basis="stamp",backup="",warning="",state="failed",after="ready",message="health",at=1,
                  **{"from":"1","to":"2"})
        old=dict(id="existing",created=1,start=1,end=2,steps=[step],boot=str(uuid.uuid4()))
        for state in ("waiting","running","stopping","paused"):
            saved=old|dict(state=state)
            with sqlite3.connect(self.db) as con:
                con.execute("INSERT OR REPLACE INTO kv VALUES(?,?)",("application-wave",json.dumps(saved)))
            refusal=self.owner.send("panel/app-update-start",dict(id="new",confirm=True,
                targets=[dict(node="unreachable",id="shop:test")]),400)
            self.assertIn("current update", refusal["error"])
            self.assertEqual(refusal["presentation"]["key"], "server.automation.finish")
            self.assertEqual(self.panel("app-update-status")["plan"],saved | dict(generation=0))
        stale=dict(id="existing",confirm=True)
        self.owner.send("panel/app-update-stop",stale,400)
        self.owner.send("panel/app-update-stop",stale | dict(intent="pause",generation=1),400)
        self.assertEqual(self.panel("app-update-stop",**stale,intent="pause",generation=0)["state"],"paused")
        self.assertEqual(self.panel("app-update-status")["plan"]["state"],"paused")
        self.assertEqual(self.panel("app-update-stop",**stale,intent="cancel",generation=0)["state"],"cancelled")
        response=self.owner.send("panel/app-update-start",dict(id="new",confirm=True,targets=[]),400)
        self.assertNotIn("current update", response["error"])
        self.assertNotEqual(response.get("presentation", {}).get("key"), "server.automation.finish")

    def test_inventory_and_schedule(self):
        self.assertEqual(self.panel("software",node="local")["checked"],0)
        scan=self.panel("scan-software",node="local")
        self.assertGreaterEqual(scan["count"],3)
        info=self.panel("software",node="local")
        self.assertTrue(info["os"] and info["checked"] and info["arch"])
        self.assertTrue(any(row["kind"]=="panel" and row["managed"] for row in info["rows"]))
        self.panel("scan-updates",node="local",source="packages")
        center=self.panel("update-center")
        self.assertEqual([x["node"] for x in center["servers"]],["local"])
        self.assertTrue(center["servers"][0]["checked"])
        self.owner.send("panel/job-preview",dict(cron="0 35 * * *",zone="UTC"),400)
        self.owner.send("panel/job-preview",dict(cron="* * * * *",zone="Bad/Zone"),400)
        cron={"cron":"15 9 * * 1-5","zone":"Europe/Moscow"}
        preview=self.panel("job-preview",**cron)
        self.assertEqual(len(preview["next"]),3)
        self.assertTrue(all(b>a for a,b in zip(preview["next"],preview["next"][1:])))
        spec=dict(**cron,action="inventory",title="Inventory",targets=["local"])
        self.owner.send("panel/job-save",{"job":spec|{"action":"shell"}},400)
        self.owner.send("panel/job-save",{"job":spec|{"targets":["local","local"]}},400)
        job=self.panel("job-save",job=spec)
        self.owner.send("panel/job-save",{"job":spec},400)
        self.assertEqual(job["next"],preview["next"])
        self.panel("job-pause",id=job["id"],paused=True)
        self.assertTrue(self.panel("jobs")["jobs"][0]["paused"])
        self.panel("job-run",id=job["id"])
        for _ in range(120):
            row=self.panel("jobs")["jobs"][0]
            if not row["running"]:
                break
            time.sleep(.2)
        self.assertEqual(row["last"]["state"],"done",row)
        self.assertTrue(row["paused"])
        self.panel("job-delete",id=job["id"])
        self.assertEqual(self.panel("jobs")["jobs"],[])
        summary=self.panel("job-save",job=spec|{"action":"summary","notify":False})
        self.panel("job-run",id=summary["id"])
        for _ in range(120):
            entry=self.panel("jobs")["jobs"][0]
            if not entry["running"]:
                break
            time.sleep(.1)
        self.assertEqual(entry["last"]["state"],"done",entry)
        self.panel("job-delete",id=summary["id"])
        token=self.panel("api-keys",action="create",name="view",policy=policy(zones=["automation"]))["token"]
        machine(self.owner,token,"control/panel/job-preview",cron)
        machine(self.owner,token,"control/panel/job-save",operation(job=spec),403)
        machine(self.owner,token,"control/panel/software",{"node":"local"},403)

    def test_failed_privacy_reset_keeps_settings_and_history_consistent(self):
        node = self.owner.node
        node("access-log-save", operation(settings=dict(enabled=True, full_ip=True, identify=True), confirm=True))
        node("overview")
        before = node("access-log-settings")
        prior = node("access-log-full")["items"]
        self.assertTrue(any(row["actor"] == "owner" and row["client"] == "127.0.0.1" for row in prior))
        reset = operation(settings=dict(enabled=True), confirm=True,
                          revision=before["revision"], clear_history=True)
        with sqlite3.connect(self.db) as db:
            db.execute("CREATE TRIGGER deny_reset BEFORE DELETE ON requests "
                       "BEGIN SELECT RAISE(FAIL,'controlled'); END")
        try:
            node("access-log-save", reset, 400)
            current = node("access-log-settings")
            self.assertEqual(current["revision"], before["revision"])
            self.assertEqual(current["settings"], before["settings"])
            self.assertEqual(node("access-log-full")["items"], prior)
            with sqlite3.connect(self.db) as db:
                saved, = db.execute("SELECT v FROM kv WHERE k='request-policy'").fetchone()
                self.assertEqual(json.loads(saved), before["settings"])
        finally:
            with sqlite3.connect(self.db) as db:
                db.execute("DROP TRIGGER deny_reset")
        node("access-log-save", reset)
        node("access-log-save", reset, 400)
        self.assertEqual(node("access-log")["items"], [])
        node("overview")
        revision = node("access-log-settings")["revision"]
        node("access-log-save", operation(settings=before["settings"], revision=revision, confirm=True))
        after = node("access-log-full")["items"]
        self.assertEqual(len(after), 1)
        self.assertEqual(after[0]["client"], "127.0.0.×")
        self.assertEqual(after[0]["actor"], "")

    def test_clients_are_claims_and_denied_requests_have_a_verified_stage(self):
        node = self.owner.node
        settings = dict(enabled=True, panel=True, user_agent=True, identify=True)
        node("access-log-save",operation(settings=settings,confirm=True))
        headers={"User-Agent":"Mozilla/5.0 (compatible; Googlebot/2.1; never-log-agent-data)",
                 "Origin":"https://unrelated.invalid", "X-Forwarded-For":"203.0.113.222"}
        with raw(self.owner, "/api/v1/nodes/local/overview?key=never-log-agent-data", b"{}", headers) as r:
            self.assertEqual(r.status,403)
        with raw(self.owner, "/api/v1/nodes/local/projects", b"{}", {"User-Agent":"curl/8.1"},session=False) as r:
            self.assertEqual(r.status,401)
        with raw(self.owner, "/robots.txt?private=never-log-agent-data",headers={"User-Agent":"TelegramBot/1.1"}) as r:
            self.assertIn(r.status,[200,404])
        rows = node("access-log",{"denied":True})["items"]
        self.assertEqual({row["status"] for row in rows},{401,403})
        failed=node("access-log",{"agent":"google"})["items"]
        self.assertEqual(len(failed),1)
        self.assertEqual(failed[0]["user_agent"],"Googlebot")
        self.assertEqual(failed[0]["actor"],"")
        self.assertEqual(failed[0]["stage"], "Arivo panel")
        self.assertIn("API origin", failed[0]["reason"])
        self.assertEqual(failed[0]["labels"]["reason"], "server.request.origin")
        for tag, stage, reason in [("ru","Панель Arivo","источника API"),
                                   ("de","Arivo-Panel","API-Herkunft")]:
            [same] = node("access-log", {"agent":"google"}, **{"X-Arivo-Language":tag})["items"]
            self.assertEqual(same["display"]["stage"], stage)
            self.assertIn(reason, same["display"]["reason"])
            self.assertEqual(same | {"display":failed[0]["display"]}, failed[0])
        self.assertTrue(failed[0]["path"].endswith("/overview"))
        self.assertEqual(failed[0]["client"],"127.0.0.×")
        self.assertEqual(node("access-log",{"agent":"telegrambot"})["items"][0]["path"],"/robots.txt")
        with sqlite3.connect(self.db) as db:
            data=json.dumps(db.execute("SELECT body FROM requests").fetchall())
        for marker in ["never-log-agent-data","203.0.113.222","unrelated.invalid","Mozilla/5.0"]:
            self.assertNotIn(marker,data)
        before = node("access-log-settings")
        less = settings | {"user_agent":False}
        node("access-log-save",operation(settings=less,confirm=True,revision=before["revision"]),400)
        node("access-log-save",operation(settings=less,confirm=True,revision="stale",clear_history=True),400)
        self.assertTrue(node("access-log")["items"])
        node("access-log-save",operation(settings=less,confirm=True,revision=before["revision"],clear_history=True))
        self.assertEqual(node("access-log")["items"],[])
        with raw(self.owner, "/api/v1/nodes/local/overview", b"{}", {"User-Agent":"Googlebot/2.0"}) as r:
            self.assertEqual(r.status,200)
        redacted = node("access-log", **{"X-Arivo-Language":"de"})["items"][0]
        self.assertEqual(redacted["user_agent"], "")
        for key in ("user_agent", "device", "kind", "network"):
            self.assertNotIn(key, redacted.get("display", {}))
            self.assertNotIn(key, redacted.get("labels", {}))
        self.assertEqual(node("access-log",{"agent":"google"})["items"],[])

    def test_request_assets_are_real_calls_and_agent_header_requires_owner_opt_in(self):
        node = self.owner.node
        token = self.panel("api-keys", action="create", name="journal",
            policy=policy(zones=["requests", "addresses"], rights=["read", "change"], mode="allow"))["token"]
        browser = ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
                   "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        headers = {"User-Agent":browser, "Cookie":"private=never-copy"}
        settings = dict(enabled=True, panel=True, user_agent=True, full_ip=True)
        node("access-log-save",operation(settings=settings,confirm=True))
        before = node("access-log-settings")
        self.assertTrue(before["supports_user_agent_raw"])
        self.assertFalse(before["settings"].get("user_agent_raw", False))
        for path in ["/app.js", "/requests.js", "/app.js", "/never-copy"]:
            with raw(self.owner, path+"?token=never-copy", headers=headers) as reply:
                self.assertEqual(reply.status,404 if path=="/never-copy" else 200)
        query = {"agent":"chrome", "include_user_agent_raw":True}
        rows = node("access-log", query)["items"]
        self.assertEqual([r.get("asset") for r in rows],[None,"app.js","requests.js","app.js"])
        self.assertTrue(all(r["path"] == "/…" for r in rows))
        self.assertTrue(all(r["agent_details"] == {"kind":"Browser", "version":"131.0.0.0",
                            "platform":"Windows", "device":"Computer"} for r in rows))
        translated = node("access-log", query, **{"X-Arivo-Language":"ru"})["items"]
        self.assertTrue(all((r["display"]["kind"],r["display"]["device"]) ==
                            ("Браузер","Компьютер") for r in translated))
        self.assertEqual([r["agent_details"] for r in translated], [r["agent_details"] for r in rows])
        self.assertNotIn(browser, json.dumps(translated))
        self.assertNotIn(browser, json.dumps(rows))
        self.assertNotIn("never-copy", json.dumps(rows))
        self.assertEqual(node("access-log", query)["items"], rows)
        enable = operation(settings=settings|dict(user_agent_raw=True),confirm=True,revision=before["revision"])
        machine(self.owner,token,"control/nodes/local/access-log-save",enable,403)
        node("access-log-save",enable|dict(revision="stale"),400)
        node("access-log-save",enable)
        with raw(self.owner,"/app.js?token=never-copy",headers=headers) as reply:
            self.assertEqual(reply.status,200)
        for unsafe in ["Chrome/125.0 (private=never-copy)", "Chrome/125.0 " + "X"*600]:
            with raw(self.owner,"/app.js",headers={"User-Agent":unsafe}) as reply:
                self.assertEqual(reply.status,200)
        rows = node("access-log", query)["items"]
        self.assertEqual(len(rows),7)
        self.assertEqual(rows[2]["user_agent_raw"],browser)
        self.assertTrue(rows[0]["user_agent_hidden"] and rows[1]["user_agent_hidden"])
        self.assertNotIn("never-copy",json.dumps(rows))
        for name in ["access-log","access-log-full"]:
            self.assertNotIn(browser,json.dumps(node(name)["items"]))
            path="control/nodes/local/"+name
            machine(self.owner,token,path,query,403)
            delegated = machine(self.owner,token,path,dict(agent="chrome"))
            self.assertNotIn(browser,json.dumps(delegated))
            self.assertNotIn("user_agent_raw",json.dumps(delegated))
        rpc=machine(self.owner,token,"mcp",dict(jsonrpc="2.0",id=4,method="tools/call",
            params=dict(name="node_access_log",arguments=query|dict(node="local"))))
        self.assertTrue(rpc["result"]["isError"])
        active = node("access-log-settings")
        disable = operation(settings=settings,confirm=True,revision=active["revision"])
        node("access-log-save",disable,400)
        self.assertEqual(node("access-log",query)["items"][2]["user_agent_raw"], browser)
        node("access-log-save", operation(settings=settings,confirm=True,
                                        revision=active["revision"],clear_agent_headers=True))
        scrubbed=node("access-log",query)["items"]
        self.assertEqual(len(scrubbed),7)
        self.assertEqual(scrubbed[2]["agent_details"]["platform"], "Windows")
        self.assertNotIn("user_agent_raw",json.dumps(scrubbed))
        with sqlite3.connect(self.db) as db:
            persisted=json.dumps(db.execute("SELECT body FROM requests").fetchall())
        self.assertNotIn(browser,persisted)
        self.assertNotIn("never-copy",persisted)
        self.assertNotIn("user_agent_raw",persisted)

    def test_traffic_omits_raw_urls_masks_ip_and_requires_distinct_grants(self):
        def set_policy(**kw):
            return self.owner.node("access-log-save",operation(settings=kw,confirm=True))
        self.assertFalse(self.owner.node("access-log-settings")["settings"]["enabled"])
        self.owner.node("projects")
        self.assertEqual(self.owner.node("access-log")["items"],[])
        set_policy(enabled=True,panel=True,identify=True,network=True)
        with raw(self.owner,"/api/v1/nodes/local/projects?private=never-save-this",b"{}",
                 {"X-Forwarded-For":"203.0.113.76","Cookie":"marker=never-save-this"}) as resp:
            self.assertEqual(resp.status,200)
        with raw(self.owner,"/api/v1/nodes/local/overview",b"{}",session=False) as resp:
            self.assertEqual(resp.status,401)
        rows=self.owner.node("access-log")["items"]
        self.assertEqual({row["status"] for row in rows},{200,401})
        self.assertNotIn("never-save-this",json.dumps(rows))
        self.assertNotIn("203.0.113",json.dumps(rows))
        self.assertTrue(all(row["client"]=="127.0.0.×" and not row["trusted_proxy"] for row in rows))
        self.assertEqual(next(row for row in rows if row["status"]==200)["actor"],"owner")
        self.assertEqual(next(row for row in rows if row["status"]==401)["actor"],"")
        self.owner.node("access-log-full",expected=400)
        set_policy(enabled=True,panel=True,identify=True,network=True,full_ip=True)
        self.owner.node("overview")
        self.assertTrue(any(row["client"]=="127.0.0.1" for row in self.owner.node("access-log-full")["items"]))
        token=self.panel("api-keys",action="create",name="logs",policy=policy(zones=["requests"]))["token"]
        machine(self.owner,token,"control/nodes/local/access-log-full",{},403)
        masked=machine(self.owner,token,"control/nodes/local/access-log",{})
        self.assertTrue(all("×" in row["client"] for row in masked["items"]))
        limited=self.panel("api-keys",action="create",name="one-app",policy=policy(zones=["requests"],targets=[{"node":"local","project":"app"}]))["token"]
        self.assertEqual(machine(self.owner,limited,"control/nodes/local/access-log",{})["items"],[])
        revision=self.owner.node("access-log-settings")["revision"]
        self.owner.node("access-log-save",operation(settings=dict(enabled=False),confirm=True),400)
        self.owner.node("access-log-save",operation(settings=dict(enabled=False),confirm=True,
                                                   revision=revision,clear_history=True))
        self.owner.node("overview")
        self.assertEqual(self.owner.node("access-log")["items"],[])
        self.owner.node("access-log-clear",operation(confirm=True))
        with sqlite3.connect(self.db) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM requests").fetchone()[0],0)


if __name__=="__main__":
    from http_scenarios import run_scenarios
    run_scenarios()
