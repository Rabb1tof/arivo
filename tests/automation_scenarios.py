"""Functional tests for profiles, event rules and maintenance.

The hub runs on a private loopback port with a throwaway owner and SQLite
database. No host configuration, real notifier or system service is changed.
"""
from pathlib import Path
import json
import socketserver
import sqlite3
import struct
import tempfile
import threading
import time
import unittest
import uuid

from control_scenarios import machine, policy
from http_scenarios import serve, operation


class PanelCase(unittest.TestCase):

    def open_panel(self, *args):
        fixture = serve(*args)
        self.owner, code, cli = fixture.__enter__()
        self.addCleanup(fixture.__exit__, None, None, None)
        self.credentials=self.owner.enroll(code)
        self.db = Path(cli[-1]) / "arivo.sqlite"

    def panel(self, op, expected=200, **args):
        return self.owner.send("panel/" + op, args, expected)

    def issue(self, zones, rights=None, **extra):
        result = self.panel("api-keys", action="create", name=uuid.uuid4().hex,
                            policy=policy(zones=zones, rights=rights or ["read"],
                                          mode="allow", full_spec=True, **extra))
        return result["key"]["id"], result["token"]

    def api(self, token, op, expected=200, **args):
        return machine(self.owner, token, "control/panel/" + op, args, expected)

    def mcp(self, token, op, success=True, **args):
        params = dict(name="panel_" + op.replace("-", "_"), arguments=args)
        result = machine(self.owner,token,"mcp",dict(jsonrpc="2.0",id=4,method="tools/call",params=params))["result"]
        self.assertEqual(result["isError"], not success)
        if success:
            return json.loads(result["content"][0]["text"])

    def wait_plan(self, state):
        # A checked backup, restore, OS update and app restart include several
        # asynchronous health probes. Bound elapsed time instead of racing the
        # runner with 20 queries per second.
        deadline = time.monotonic() + 60
        while True:
            plan = self.panel("care-status")["plan"]
            if plan["state"] == state:
                return plan
            if plan["state"] in ("paused", "done", "cancelled", "failed") or time.monotonic() >= deadline:
                self.fail((state, plan["state"], plan["message"],
                           [(step["kind"],step["state"]) for step in plan["steps"]]))
            time.sleep(.15)

class Workflow(PanelCase):
    def setUp(self):
        self.open_panel()

    def test_scoped_api_and_mcp_for_all_three_areas(self):
        _, limited = self.issue(["applications"])
        _, granted = self.issue(["profiles","triggers","maintenance","servers"])
        manifest = machine(self.owner, limited, "openapi.json")
        for op, args in [("profile-list", {}), ("trigger-list", {"node":"local"}),
                         ("care-options", {"node":"local"}), ("care-status", {})]:
            self.assertIn("/panel/" + op, manifest["paths"])
            self.api(granted,op,**args)
            self.api(limited,op,403,**args)
            self.mcp(granted,op,**args)
            self.mcp(limited,op,False,**args)
        _, no_source = self.issue(["profiles","maintenance","triggers"],["read","change"])
        current = self.panel("profile-save",settings=dict(name="History",minutes=5))
        args = dict(node="local",id=current["id"])
        self.api(no_source,"profile-review",403,**args)
        self.api(granted,"profile-review",**args)
        self.api(no_source,"trigger-save",403,**operation(node="local",rule=dict(
            name="Restart",signal="service",action="restart",service="docker:fixture",dry_run=False)))
        self.api(no_source,"care-plan",403, servers=[dict(node="local",packages=["curl:amd64"])])
        self.api(granted,"care-plan", servers=[dict(node="local")])
        self.api(granted,"care-plan",403, servers=[dict(node="local",backups=["shop:prod"])])
        self.api(granted,"care-plan",403, servers=[dict(node="local",apps=["shop:prod"])])
        self.api(granted,"care-plan",403, servers=[dict(node="local",channels=["telegram"])])
        self.api(granted,"care-plan",403, servers=[dict(node="other")])
        self.api(granted,"care-plan",403, servers=[dict(node="local",services=["docker:other"])])
        self.api(granted,"care-options",403,node="other")

    def test_profile_keeps_concurrent_retention_change_between_steps(self):
        profile = self.panel("profile-save",settings=dict(name="Retention",minutes=5,retention=14))
        target = dict(node="local",id=profile["id"])
        for days in (60, 30, 14):
            self.owner.node("save-storage",operation(minutes=1))
            self.owner.node("save-cleanup",operation(policy=dict(mode="report",days=[30]*4)))
            review = self.panel("profile-review",**target)
            changed = str(uuid.uuid4())
            # Commit a competing edit as soon as the first step is persisted.
            with sqlite3.connect(self.db) as db:
                db.execute(f"""CREATE TRIGGER change_retention AFTER UPDATE OF v ON kv WHEN NEW.k='flush'
                    BEGIN
                        UPDATE kv SET v=json_set(v,'$.days',json('{json.dumps([days]*4)}')) WHERE k='cleanup';
                        UPDATE kv SET v='"{changed}"' WHERE k='cleanup-revision';
                    END""")
            try:
                result = self.panel("profile-apply",400,**target,plan=review["plan"],created=review["created"],
                                    only=["metrics","retention"],confirm=True)
                self.assertIn("Already checked 1 setting.",result["error"])
                self.assertEqual(result["presentation"]["key"], "server.profile.interrupted")
                self.assertEqual(result["presentation"]["args"]["count"], 1)
                self.assertEqual(self.owner.node("storage")["minutes"],5)
                current = self.owner.node("cleanup-policy")
                self.assertEqual(current["revision"],changed)
                self.assertEqual(current["policy"]["days"],[days]*4)
            finally:
                with sqlite3.connect(self.db) as db:
                    db.execute("DROP TRIGGER change_retention")

    def test_profile_language_changes_leave_the_same_review_and_verified_values(self):
        profile = self.panel("profile-save", settings=dict(name="Backup · {name}", minutes=5, retention=30,
                                                          thresholds=[76, 80, 85], managed_ssh=True))
        self.owner.node("save-storage", operation(minutes=1))
        self.owner.node("save-cleanup", operation(policy=dict(mode="report", days=[30, 30, 30, 30])))
        args = dict(node="local", id=profile["id"], created=int(time.time()))
        views = {}
        for tag, title, value in [("de", "Verlaufsaufzeichnung", "5 Min."),
                                  ("ru", "Запись истории", "5 мин"), ("en", "History recording", "5 min")]:
            view = self.owner.send("panel/profile-review", args, **{"X-Arivo-Language":tag})
            views[tag] = view
            rows = {r["key"]: r for r in view["rows"]}
            self.assertEqual(rows["metrics"]["label"], title)
            self.assertEqual(rows["metrics"]["desired"], value)
            self.assertEqual(rows["metrics"]["labels"]["before"]["args"]["count"], 1)
            self.assertEqual(rows["metrics"]["state"], "change")
            self.assertEqual(rows["retention"]["state"], "matched")
            self.assertEqual(view["profile"]["settings"]["name"], "Backup · {name}")
            self.assertNotIn("request", rows["metrics"])
        self.assertEqual(len({v["plan"] for v in views.values()}), 1)
        result = self.owner.send("panel/profile-apply",
                                 dict(**args, plan=views["de"]["plan"], only=["metrics"], confirm=True),
                                 **{"X-Arivo-Language":"ru"})
        self.assertEqual(result["verified"], ["metrics"])
        self.assertEqual(self.owner.node("storage")["minutes"], 5)

    def test_profile_local_exceptions_drift_and_stale_review(self):
        settings = dict(name="Workers", minutes=5,retention=35,thresholds=[80,85,90],proxy="caddy",
                        managed_ssh=True,backup=dict(cron="0 5 * * 1",zone="UTC",verify=True),
                        packages=["tree"])
        for bad in [{"token":"never-save"}, {"node":"source"}, {"packages":["evil;cmd"]},
                    {"backup":{"password":"secret"}}, {"minutes":2}, {"thresholds":[101,20,20]}]:
            self.panel("profile-save",400,settings=settings|bad)
        profile = self.panel("profile-save",settings=settings)
        args = dict(node="local",id=profile["id"])
        review = lambda: self.panel("profile-review",**args)
        before = review()
        rows = {r["key"]: r for r in before["rows"]}
        self.assertEqual({k for k,r in rows.items() if r["state"]=="change"},{"metrics","retention","alerts"})
        self.assertTrue(all(rows[key]["state"]=="manual" and rows[key]["reason"]
                            for key in ["proxy","ssh","backup","package:tree"]))
        self.assertEqual(self.owner.node("storage")["minutes"],1)
        def confirm(op,review,status=200,**extra):
            return self.panel(op,status,**args,plan=review["plan"],created=review["created"],**extra)
        confirm("profile-apply",before,400,only=["ssh"],confirm=True)
        confirm("profile-apply",before,400,only=["metrics","metrics"],confirm=True)
        confirm("profile-exceptions",before,400,exceptions=["foreign"])
        confirm("profile-exceptions",before,exceptions=["retention"])
        confirm("profile-apply",before,400,only=["metrics"],confirm=True)
        saved = review()
        self.assertEqual(next(row for row in saved["rows"] if row["key"]=="retention")["state"],"excluded")
        applied=confirm("profile-apply",saved,only=["metrics","alerts"],confirm=True)
        self.assertEqual(applied["verified"],["metrics","alerts"])
        self.assertEqual(self.owner.node("storage")["minutes"],5)
        self.assertNotEqual(self.owner.node("cleanup-policy")["policy"]["days"],[35]*4)
        self.assertEqual(self.panel("channels")["rules"]["thresholds"],[80,85,90])
        self.assertFalse(any(row["state"]=="change" for row in review()["rows"]))
        confirm("profile-apply",saved,400,only=["metrics"],confirm=True)
        self.owner.node("save-storage",operation(minutes=1))
        self.assertEqual(next(row for row in review()["rows"] if row["key"]=="metrics")["state"],"change")
        confirm("profile-exceptions",review(),exceptions=[])
        confirm("profile-apply",review(),only=["retention"],confirm=True)
        self.assertEqual(self.owner.node("cleanup-policy")["policy"]["days"],[35]*4)
        self.panel("profile-save",400,id=profile["id"],settings=settings)
        changed = self.panel("profile-save",id=profile["id"],revision=profile["revision"],settings=settings|dict(minutes=1))
        self.panel("profile-delete",400,id=profile["id"],revision=profile["revision"],confirm=True)
        self.panel("profile-delete",id=profile["id"],revision=changed["revision"],confirm=True)
        self.assertEqual(self.panel("profile-list")["profiles"],[])

    def test_rules_dry_run_approval_and_revocation(self):
        # A controlled update inventory. No package manager, registry or Git request.
        self.assertIsNone(self.panel("trigger-test",node="local",
                                      rule=dict(name="Observe",signal="updates"))["active"])
        spec=dict(name="Disk",signal="disk",action="notify",threshold=1,delay=0,cooldown=1,dry_run=True)
        for bad in [{"signal":"shell"},{"action":"restart","service":"systemd:arivo.service"},
                    {"cooldown":0},{"url":"https://example.invalid"},{"threshold":101}]:
            self.panel("trigger-save",400,node="local",rule=spec|bad)
        row=self.panel("trigger-save",node="local",rule=spec)
        def execute(op,row,status=200,**args):
            return self.panel("trigger-"+op,status,id=row["id"],node="local",generation=row["generation"],**args)
        row=execute("check",row)
        self.assertTrue(row["last_sample"])
        self.assertNotIn("api-key",json.dumps(row))
        old=row
        row=execute("pause",row,paused=True)
        execute("check",old,400)
        execute("check",row,400)
        row=execute("pause",row,paused=False)
        row=self.panel("trigger-save",node="local",id=row["id"],generation=row["generation"],rule=spec|dict(name="Changed"))
        execute("delete",row,confirm=True)

        key,token=self.issue(["triggers","servers"],["read","change"])
        pending=self.api(token,"trigger-save",202,**operation(node="local",rule=spec))
        self.assertEqual(self.panel("trigger-list",node="local")["items"],[])
        self.assertIn("Условие и действие",pending["summary"])
        self.assertIn("at least 1%",pending["summary_display"]["Условие и действие"]["value"])
        self.assertNotIn("L-",pending["summary_display"]["Условие и действие"]["value"])
        self.panel("decision",id=pending["operation_id"],approve=True)
        row=self.api(token,"trigger-list",node="local")["items"][0]
        self.panel("api-keys",action="revoke",id=key)
        restored=execute("check",row)
        self.assertEqual(restored["last"]["status"],"revoked")
        self.assertTrue(restored["paused"])
        self.assertTrue(any(e.get("presentation",{}).get("args",{}).get("message",{}).get("key")=="server.trigger.revoked" for e in self.owner.node("events",dict(kind="alert"))))

    def test_trigger_uses_its_authorizing_group_and_pauses_when_that_group_is_removed(self):
        from http_smoke import Panel
        import secrets
        group = self.panel("team", action="group-create", name="Service operations", role="operator",
                           policy=policy(zones=["triggers","servers"], rights=["read","change"],mode="allow"))["group"]
        invitation = self.panel("team", action="invite", name="operator", role="viewer",
                                groups=[group["id"]], policy=policy(zones=["applications"]))
        guest = Panel(self.owner.base)
        guest.token=guest.send("auth/join",dict(name="operator",password=secrets.token_urlsafe(20),
                                                code=invitation["code"]))["token"]
        spec=dict(name="Disk",signal="disk",action="notify",threshold=1,delay=0,cooldown=1,dry_run=True)
        pending=guest.send("panel/trigger-save",operation(node="local",rule=spec),202)
        self.assertEqual(pending["state"],"pending")
        self.panel("decision",id=pending["operation_id"],approve=True)
        row=guest.send("panel/trigger-list",{"node":"local"})["items"][0]
        def check(rule):
            return self.panel("trigger-check", id=rule["id"], node="local",generation=rule["generation"])
        active=check(row)
        self.assertFalse(active["paused"])
        self.assertTrue(active["last_sample"])
        preview=self.panel("team",action="group-delete",id=group["id"],preview=True)
        self.panel("team",action="group-delete",id=group["id"],plan=preview["plan"],confirm=True)
        guest.node("overview",expected=401)
        stopped=check(active)
        self.assertTrue(stopped["paused"])
        self.assertEqual(stopped["last"]["status"],"revoked")

    def test_member_workflow_isolation_and_effective_assignment(self):
        from http_smoke import Panel
        import secrets
        grant=policy(zones=["triggers","servers","profiles","maintenance"],
                     rights=["read","change","delete"],mode="allow")
        group=self.panel("team",action="group-create",name="On call",role="operator",policy=grant)["group"]
        def guest(name):
            person=Panel(self.owner.base)
            code=self.panel("team",action="invite",name=name,role="groups",groups=[group["id"]])["code"]
            person.token=person.send("auth/join",dict(name=name,code=code,password=secrets.token_urlsafe(20)))["token"]
            return person
        first,second=guest("first"),guest("second")
        self.assertEqual(first.send("panel/my-access")["workflows"],[dict(source=group["id"],all=True)])
        node=dict(node="local")
        common=self.panel("profile-save",settings=dict(name="Shared",minutes=5))
        created=first.send("panel/profile-save",operation(settings=dict(name="Personal",minutes=1)))["result"]
        self.assertEqual(len(first.send("panel/profile-list")["profiles"]),2)
        self.assertEqual(second.send("panel/profile-list")["profiles"],[common])
        second.send("panel/profile-review",dict(id=created["id"],**node),403)
        second.send("panel/profile-delete",operation(id=created["id"],revision=created["revision"],confirm=True),403)
        spec=dict(name="Only first",signal="disk",action="notify",threshold=95,delay=5,cooldown=60,dry_run=True)
        proposal=first.send("panel/trigger-save",operation(**node,rule=spec),202)
        self.panel("decision",id=proposal["operation_id"],approve=True)
        row=first.send("panel/trigger-list",node)["items"][0]
        self.assertEqual(second.send("panel/trigger-list",node)["items"],[])
        second.send("panel/trigger-pause",operation(**node,id=row["id"],generation=row["generation"],paused=True),403)
        preview=first.send("panel/care-plan",dict(servers=[node],min_free_mib=1,start=int(time.time())+600))
        request=operation(**preview["spec"],id=preview["id"],confirm=True)
        receipt=first.send("panel/care-start",request,202)
        self.assertEqual(first.send("panel/care-start",request,202)["operation_id"],receipt["operation_id"])
        self.panel("decision",id=receipt["operation_id"],approve=True)
        plan=first.send("panel/care-status")["plan"]
        self.assertEqual(plan["author"],"first")
        self.assertEqual(second.send("panel/care-status"),{"plan":None,"busy":True})
        second.send("panel/care-stop",operation(id=plan["id"],cycle=plan["cycle"],confirm=True),403)
        self.assertNotIn("Only first",json.dumps(second.send("panel/inbox")))
        self.assertEqual(self.panel("care-status")["plan"]["id"],plan["id"])

    def test_plan_is_read_only_until_confirmed_and_time_slot_can_be_cancelled(self):
        source=dict(servers=[dict(node="local")],min_free_mib=1)
        self.assertIsNone(self.panel("care-status")["plan"])
        self.panel("care-plan",400,servers=[{"node":"local","cmd":"unexpected"}])
        self.panel("care-plan",400,servers=[{"node":"local"},{"node":"local"}])
        self.panel("care-plan",400,servers=[{"node":"local","packages":["tree;bad"]}])
        blocked=self.panel("care-plan",servers=[dict(node="local"),dict(node="missing")],min_free_mib=1_000_000_000)
        self.assertEqual(len(blocked["blocked"]),1)
        self.assertIn("local",blocked["blocked"][0])
        self.panel("care-start",400,id=blocked["id"],**blocked["spec"],confirm=True)
        plan=self.panel("care-plan",**source)
        self.assertFalse(plan["blocked"])
        self.assertIsNone(self.panel("care-status")["plan"])
        self.panel("care-start",400,id="stale",confirm=True,**plan["spec"])
        self.panel("care-start",400,id=plan["id"],**plan["spec"])
        self.panel("care-start",id=plan["id"],confirm=True,**plan["spec"])
        done=self.wait_plan("done")
        self.assertTrue(all(s["state"]=="done" for s in done["steps"]))
        self.panel("care-start",400,id=plan["id"],confirm=True,**plan["spec"])
        deferred=self.panel("care-plan",**source,start=int(time.time())+600)
        request={**deferred["spec"],"id":deferred["id"],"confirm":True}
        _,token=self.issue(["maintenance","servers"],["read","change"])
        pending=self.api(token,"care-start",202,**operation(**request))
        self.assertIn("Этапы",pending["summary"])
        self.assertIn("Check free space", pending["summary_display"]["Этапы"]["value"])
        self.panel("decision",id=pending["operation_id"],approve=True)
        self.assertTrue(any(j["builtin"]=="maintenance" and j["next"]==[deferred["spec"]["start"]]
                            for j in self.panel("jobs")["builtin"]))
        self.panel("care-stop",id=deferred["id"],cycle=0,confirm=True)
        self.assertEqual(self.panel("care-status")["plan"]["state"],"paused")
        self.panel("care-resume",400,id=deferred["id"],cycle=0,confirm=True)
        self.panel("care-resume",id=deferred["id"],cycle=1,confirm=True)
        self.panel("care-stop",id=deferred["id"],cycle=2,confirm=True)
        self.panel("care-stop",id=deferred["id"],cycle=3,confirm=True)
        self.assertEqual(self.panel("care-status")["plan"]["state"],"cancelled")

    def test_maintenance_labels_are_reader_specific_and_old_evidence_survives(self):
        plan = self.panel("care-plan", servers=[dict(node="local")], min_free_mib=1, start=int(time.time())+600)
        for tag, wording in [("de", "Freien Speicherplatz"), ("ru", "Проверить место"), ("en", "Check free space")]:
            replay = self.owner.send("panel/care-plan", plan["spec"], **{"X-Arivo-Language":tag})
            self.assertEqual(replay["id"],plan["id"])
            self.assertEqual(replay["risk"],plan["risk"])
            self.assertEqual(replay["steps"][0]["labels"]["label"]["key"],"server.care.check")
            self.assertIn(wording,replay["steps"][0]["label"])
        start = dict(plan["spec"], id=plan["id"],confirm=True)
        self.owner.send("panel/care-start",start,**{"X-Arivo-Language":"de"})
        def stored():
            with sqlite3.connect(self.db) as con:
                return con.execute("SELECT v FROM kv WHERE k='care-plan'").fetchone()[0]
        prior = stored()
        for tag, title in [("ru","План обслуживания"),("en","Maintenance plan"),("de","Wartungsplan")]:
            observed = self.owner.send("panel/care-status", **{"X-Arivo-Language":tag})["plan"]
            self.assertEqual((observed["id"],observed["state"],observed["cycle"]), (plan["id"],"waiting",0))
            builtin=self.owner.send("panel/jobs",**{"X-Arivo-Language":tag})["builtin"]
            job=next(j for j in builtin if j["builtin"]=="maintenance")
            self.assertEqual(job["title"],title)
            self.assertEqual(job["next"],[plan["spec"]["start"]])
            self.assertEqual(stored(),prior)
        legacy=json.loads(prior)
        legacy.pop("labels",None)
        legacy["steps"][0].pop("labels")
        legacy["steps"][0]["label"]="Проверка старого узла {name}"
        with sqlite3.connect(self.db) as con:
            con.execute("UPDATE kv SET v=? WHERE k='care-plan'",(json.dumps(legacy),))
        before=stored()
        read=self.owner.send("panel/care-status", **{"X-Arivo-Language":"de"})["plan"]
        self.assertIn("Originalmeldung · Проверка старого узла {name}",read["steps"][0]["label"])
        self.assertEqual(read["id"],plan["id"])
        self.assertEqual(stored(),before)

    def test_interrupted_plan_has_a_new_cycle_before_any_stop(self):
        plan=self.panel("care-plan",servers=[dict(node="local")],min_free_mib=1,start=int(time.time())+600)
        self.panel("care-start",id=plan["id"],confirm=True,**plan["spec"])
        # A previous panel process stopped before recording the step's result.
        with sqlite3.connect(self.db) as con:
            row=json.loads(con.execute("SELECT v FROM kv WHERE k='care-plan'").fetchone()[0])
            row.update(state="running",boot=str(uuid.uuid4()))
            con.execute("UPDATE kv SET v=? WHERE k='care-plan'",(json.dumps(row),))
        self.panel("care-stop",400,id=row["id"],cycle=row["cycle"],confirm=True)
        recovered=self.panel("care-status")["plan"]
        self.assertEqual(recovered["state"],"paused")
        self.assertGreater(recovered["cycle"],row["cycle"])
        self.assertEqual(self.panel("care-status")["plan"]["cycle"],recovered["cycle"])
        for tag in ("en","ru","de"):
            headers={"X-Arivo-Language":tag}
            self.owner.send("panel/care-stop",dict(id=row["id"],cycle=row["cycle"],confirm=True),400,**headers)
            state=self.owner.send("panel/care-status",**headers)["plan"]
            self.assertEqual((state["state"],state["cycle"]),("paused",recovered["cycle"]))
            self.assertEqual(state["labels"]["message"]["key"],"server.care.interrupted")
        cancelled=self.panel("care-stop",id=row["id"],cycle=recovered["cycle"],confirm=True)
        self.assertEqual(cancelled["state"],"cancelled")


DROP_REPLY = object()


class FakeExecutor:
    """Only deterministic inventory and receipts. No Docker or system calls."""

    def __init__(self):
        self.restored = False
        self.online = True
        self.restarts = 0
        self.units = []
        self.features=["auto-restart","auto-cleanup","services","cleanup"]
        self.failing = False
        self.actions = []
        self.updated = False
        self.managed_containers = set()
        self.stop_after_upgrade = False
        self.installed = False
        self.backup = ""
        self.destination = "d"*64
        self.release = "a"*32
        self.verified = False
        self.version = "1"

    def response(self, msg):
        op = msg["op"]
        if op == "permissions":
            return {"enabled":self.features,"review":False}
        if op == "system_units":
            if self.units is None:
                raise ValueError("fixture refused systemd inventory")
            return self.units
        if op == "inventory":
            # A complete Docker snapshot has a unique ID for each container.
            return [dict(name=name,container=letter*64,image="example:local", manage="docker:"+name in self.managed_containers,
                         state="running" if up else "exited")
                    for name,letter,up in [("fixture","a",self.online),("shop","b",True)]]
        if op == "deployment_index":
            return {}
        if op == "has_custom_routes":
            return False
        if op == "allow_restart":
            return True
        if op == "service_control" and msg["operation"] in ("grant", "revoke"):
            if msg["operation"] == "grant":
                self.managed_containers.add(msg["target"])
            else:
                self.managed_containers.discard(msg["target"])
            return True
        if op == "auto_restart":
            self.restarts += 1
            if self.failing:
                raise ValueError("fixture refused restart")
            if msg["target"] == "systemd:fixture.service":
                self.units = [dict(unit="fixture.service",load="loaded",active="active",sub="running")]
            self.online=True
            return True
        if op == "packages":
            action=msg["action"]
            if action == "package-list":
                return dict(choices=[],updates=[dict(id="tree:amd64",version="2",current="1",trusted=True)],
                            system=dict(reboot_required=False))
            if action in ("package-install","package-upgrade"):
                self.actions.append(action)
                self.installed=True
                if self.stop_after_upgrade:
                    self.online=False
            return dict(changes=[] if self.installed and action=="package-install-plan"
                        else [dict(id="tree:amd64",current="1",version=self.version)],
                        blocked=[],possible_reboot=False,transaction="snapshot",plan="pin-"+self.version,
                        system=dict(reboot_required=False,checked=int(time.time())),applied=action in ("package-install","package-upgrade"),
                        start=msg["data"]["start"],end=msg["data"]["end"])
        if op == "backup":
            action=msg["action"]
            if action=="backup-status":
                return dict(installed=True, data_verification=True, backup_protocol=2, index_protection=True, destination=self.destination,
                            settings=dict(kind="local",namespace="private-value"))
            self.actions.append(action)
            if action=="backup-create":
                assert msg["protect_index"] is True
                assert msg["data"]["running"] and msg["data"]["destination"] == self.destination
                assert msg["data"]["release"] == self.release
                self.backup = "b"*64
                return dict(id=msg["data"]["id"],release=self.release,snapshot=self.backup,
                            index_pending=getattr(self,"index_pending",False))
            self.verified = (msg["data"]["snapshot"]==self.backup)
            return dict(item=dict(id=msg["data"]["id"],snapshot=self.backup,checked=int(time.time())),
                        result=dict(data_verified=self.verified))
        if op == "application_update":
            if msg["refresh"] and not self.verified:
                raise ValueError("copy missing")
            return dict(release=self.release,changed=True,check="app-pin",current="1",next="2",backup=self.backup,
                        basis="copy-"+self.backup,care_basis="build-proof")
        if op == "deploy":
            if not self.verified or msg["check"]!="app-pin":
                raise ValueError("wrong release")
            self.actions.append(op)
            self.release="c"*32
            return dict(config=msg["config"],runtime=dict(release=self.release,revision="",
                        running=True,targets=["docker:shop"],changed=int(time.time())))
        if op == "check_instance":
            self.actions.append(op)
            return True
        raise ValueError("test fixture")

    def start(self, path):
        target = self
        class Handler(socketserver.StreamRequestHandler):
            def handle(self):
                size=self.rfile.read(4)
                if len(size)!=4:
                    return
                msg=json.loads(self.rfile.read(struct.unpack(">I",size)[0]))
                try:
                    if msg.get("op") == "packages":
                        # The mock handles only the new broker protocol. An old
                        # broker must never receive its legacy write command.
                        assert msg["action"] not in ("package-install", "package-upgrade",
                                                     "package-configure", "package-configure-plan")
                        if msg["action"] in ("package-configure-checked", "package-configure-checked-plan"):
                            msg["action"] = msg["action"].replace("-checked", "")
                        if msg["action"] in ("package-install-checked", "package-upgrade-checked"):
                            msg["action"]=msg["action"].removesuffix("-checked")
                    answer=target.response(msg)
                    if answer is DROP_REPLY:
                        return
                    value=dict(data=answer)
                except ValueError as exc:
                    value=dict(error=str(exc))
                response=json.dumps(value).encode()
                self.wfile.write(struct.pack(">I",len(response))+response)
        server=socketserver.ThreadingUnixStreamServer(path,Handler)
        threading.Thread(target=server.serve_forever,daemon=True).start()
        return server


class Controlled(PanelCase):
    def executor(self, name):
        engine=FakeExecutor()
        path=str(self.home/name)
        broker=engine.start(path)
        self.addCleanup(broker.server_close)
        self.addCleanup(broker.shutdown)
        return engine,path

    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home=Path(tmp.name)
        self.engine,sock=self.executor("local.sock")
        self.open_panel("--broker",sock)
        app=dict(config=dict(project="shop",instance="prod",method="compose",
                        source="compose.yaml",service="web",version="1",
                        env={"SECRET":"not-in-reports"}),
                 runtime=dict(release=self.engine.release,revision="",running=True,
                              targets=["docker:shop"],changed=int(time.time())))
        with sqlite3.connect(self.db) as con:
            con.execute("INSERT INTO kv VALUES(?,?)",("instance:shop:prod",json.dumps(app)))
        self.owner.node("services",{"refresh":True})
        self.owner.node("service-config",operation(id="docker:fixture",manage=True,monitor=True))

    def test_package_window_and_cancellation_commit_together(self):
        requests = []
        prior = self.engine.response

        def respond(msg):
            if msg.get("op") == "packages" and msg["action"] == "package-upgrade":
                requests.append(msg["data"]["request_id"])
                return dict(scheduled=True, applied=False, changes=[{"id": "tree:amd64"}])
            return prior(msg)

        self.engine.response = respond
        start = int(time.time()) + 600
        window = dict(packages=["tree:amd64"], start=start, end=start + 1800, confirm=True)
        for table, condition in [("kv", "NEW.k='os-maintenance-window'"),
                                 ("kv", "NEW.k='os-operation-status' AND json_extract(NEW.v,'$.state')='scheduled'"),
                                 ("events", "NEW.kind='update'")]:
            with self.subTest(condition=condition):
                with sqlite3.connect(self.db) as db:
                    db.execute(f"""CREATE TRIGGER reject_window BEFORE INSERT ON {table}
                        WHEN {condition} BEGIN SELECT RAISE(FAIL,'unavailable'); END""")
                query = operation(**window)
                self.owner.node("package-upgrade", query, 400)
                with sqlite3.connect(self.db) as db:
                    db.execute("DROP TRIGGER reject_window")
                self.owner.node("package-upgrade", query, 400)
                listing = self.owner.node("package-list")
                self.assertIsNone(listing["pending"])
                self.assertEqual(listing["activity"]["state"], "failed")
                self.assertEqual(requests.count(query["request_id"]), 1)

        query = operation(**window)
        saved = self.owner.node("package-upgrade", query)["pending"]
        self.assertEqual(self.owner.node("package-upgrade", query)["pending"], saved)
        self.owner.node("package-upgrade", operation(**window), 400)
        self.owner.node("package-cancel", operation(id=str(uuid.uuid4()), confirm=True), 400)
        for event, condition in [("INSERT ON events", "NEW.kind='update'"),
                                 ("DELETE ON kv", "OLD.k='os-maintenance-window'")]:
            with sqlite3.connect(self.db) as db:
                db.execute(f"""CREATE TRIGGER reject_cancel BEFORE {event}
                    WHEN {condition} BEGIN SELECT RAISE(FAIL,'unavailable'); END""")
            cancel = operation(id=saved["id"], confirm=True)
            self.owner.node("package-cancel", cancel, 400)
            with sqlite3.connect(self.db) as db:
                db.execute("DROP TRIGGER reject_cancel")
            self.owner.node("package-cancel", cancel, 400)
            listing = self.owner.node("package-list")
            self.assertEqual(listing["pending"], saved)
            self.assertEqual(listing["activity"]["state"], "scheduled")
        cancel = operation(id=saved["id"], confirm=True)
        for _ in range(2):
            self.assertTrue(self.owner.node("package-cancel", cancel)["cancelled"])
        listing = self.owner.node("package-list")
        self.assertIsNone(listing["pending"])
        self.assertNotEqual((listing["activity"] or {}).get("state"), "scheduled")
        self.assertEqual(len(requests), 4)

    def test_confirmed_package_results_survive_local_write_failures(self):
        requests = []
        prior = self.engine.response
        self.engine.features += ["reboot", "packages"]

        def respond(msg):
            if msg.get("op") != "packages" or msg["action"] == "package-list":
                return prior(msg)
            if msg["action"] == "system-boot":
                return dict(boot="before", restart=accepted)
            requests.append(msg["data"]["request_id"])
            if fault == "refused":
                raise ValueError("fixture refused")
            if fault == "lost":
                return DROP_REPLY
            if fault == "malformed":
                if msg["action"] == "package-refresh":
                    return dict(refreshed=0)
                if msg["action"] == "server-reboot":
                    return dict(state="pending", boot="another-boot")
                return dict(applied=True, scheduled=True)
            return accepted

        self.engine.response = respond
        for action, accepted, audit in [
                ("server-reboot", dict(state="pending", boot="before", at=123), "update"),
                ("package-refresh", dict(refreshed=123, updates=0), "packages"),
                ("package-install", dict(applied=True, changes=[dict(id="tree:amd64", version="2")]), "update"),
                ("package-upgrade", dict(applied=True, changes=[dict(id="tree:amd64", version="2")]), "update")]:
            faults = ["ok", "refused", "lost", "audit", "receipt", "malformed"]
            if action != "server-reboot":
                faults.append("status")
            if action == "package-refresh":
                faults.append("refresh")
            for fault in faults:
                with self.subTest(action=action, fault=fault):
                    trigger = {
                        "audit": f"INSERT ON events WHEN NEW.kind='{audit}'",
                        "status": "INSERT ON kv WHEN NEW.k='os-operation-status' AND json_extract(NEW.v,'$.state')='done'",
                        "refresh": "INSERT ON kv WHEN NEW.k='os-last-refresh'",
                        "receipt": "UPDATE ON operations WHEN NEW.result IS NOT NULL",
                    }.get(fault)
                    if trigger:
                        with sqlite3.connect(self.db) as db:
                            db.execute(f"""CREATE TRIGGER reject_result BEFORE {trigger}
                                BEGIN SELECT RAISE(FAIL,'private fixture'); END""")
                    query = operation(confirm=True, boot="before", confirmation="fixture")
                    expected = 400 if fault in ("refused", "lost", "receipt", "malformed") else 200
                    try:
                        reply = self.owner.node(action, query, expected)
                    finally:
                        with sqlite3.connect(self.db) as db:
                            db.execute("DROP TRIGGER IF EXISTS reject_result")
                    replay = self.owner.node(action, query, expected)
                    self.assertEqual(requests.count(query["request_id"]), 1)
                    for response in (reply, replay):
                        self.assertEqual(response.get("state") == "unknown", fault in ("lost", "receipt", "malformed"))
                        if expected == 200:
                            self.assertEqual(response, replay)
                            self.assertEqual({k: response[k] for k in accepted}, accepted)
                            self.assertEqual(response.get("audit_failed", False), fault == "audit")
                            self.assertEqual(response.get("status_failed", False), fault in ("status", "refresh"))
                            self.assertNotIn("private fixture", json.dumps(response))
                    if action == "server-reboot" and fault == "audit":
                        self.assertEqual(self.owner.node("system-boot")["restart"], accepted)
                    if action != "server-reboot" and fault == "audit":
                        self.assertEqual(self.owner.node("package-list")["activity"]["state"], "done")

    def test_delegated_reboot_receipt_keeps_pending_and_audit_warning(self):
        requests = []
        prior = self.engine.response
        self.engine.features += ["reboot"]

        def respond(msg):
            if msg.get("op") == "packages" and msg["action"] == "server-reboot":
                requests.append(msg["data"]["request_id"])
                return dict(boot="before", state="pending", kernel="fixture", at=123,
                            runtime=dict(release="private"), applied=True, updated=5)
            return prior(msg)

        self.engine.response = respond
        _, token = self.issue(["reboot"], ["read", "change"])
        _, foreign = self.issue(["reboot"], ["read", "change"])
        path = "control/nodes/local/server-reboot"
        for index, fault in enumerate(("update", "operation", "both")):
            query = operation(confirm=True, boot="before", confirmation="fixture")
            proposal = machine(self.owner, token, path, query, 202)
            self.assertEqual(len(requests), index)
            table,condition = ("events","NEW.kind='update'") if fault == "update" else (
                "event_text","json_extract(NEW.meta,'$.presentation.key')='server.receipt.done'")
            with sqlite3.connect(self.db) as db:
                db.execute(f"""CREATE TRIGGER reject_update BEFORE INSERT ON {table} WHEN {condition}
                    BEGIN SELECT RAISE(FAIL,'audit unavailable'); END""")
                if fault == "both":
                    db.execute("""CREATE TRIGGER reject_fallback BEFORE UPDATE ON kv
                        WHEN OLD.k GLOB 'receipt:*' AND json_extract(NEW.v,'$.result.audit_failed')=1
                        BEGIN SELECT RAISE(FAIL,'receipt unavailable'); END""")
            identifier = proposal["operation_id"]
            status = "control/operations/" + identifier
            decision = self.panel("decision", id=identifier, approve=True)
            with sqlite3.connect(self.db) as db:
                db.execute("DROP TRIGGER reject_update")
                db.execute("DROP TRIGGER IF EXISTS reject_fallback")
            if fault == "both":
                self.assertEqual(decision["state"], "unknown")
                self.assertEqual(list(decision["result"]), ["error"])
            else:
                self.assertEqual(decision["state"], "done")
                self.assertEqual(decision["result"], dict(state="pending", audit_failed=True))
            self.assertEqual(machine(self.owner, token, path, query), decision)
            self.assertEqual(machine(self.owner, token, status), decision)
            machine(self.owner, foreign, status, expected=400)
            machine(self.owner, foreign, path, query, 400)
            self.assertEqual(len(requests), index + 1)

    def test_delegated_refresh_keeps_the_final_audit_warning_on_replay(self):
        requests = []
        prior = self.engine.response
        self.engine.features.append("packages")

        def respond(msg):
            if msg.get("op") == "packages" and msg["action"] == "package-refresh":
                requests.append(msg["data"]["request_id"])
                return dict(refreshed=1721599789, updates=7, runtime=dict(release="private"), applied=True)
            return prior(msg)

        self.engine.response = respond
        _, token = self.issue(["os-updates"], ["read", "change"])
        path = "control/nodes/local/package-refresh"
        query = operation()
        # Allow still requires an owner's decision for writes to the OS.
        proposal = machine(self.owner, token, path, query, 202)
        self.assertEqual(proposal["state"], "pending")
        self.assertEqual(proposal["operation_id"], query["request_id"])
        self.assertEqual(requests, [])
        with sqlite3.connect(self.db) as db:
            db.execute("""CREATE TRIGGER reject_refresh_audit BEFORE INSERT ON event_text
                WHEN json_extract(NEW.meta,'$.presentation.key')='server.receipt.done'
                BEGIN SELECT RAISE(FAIL,'audit unavailable'); END""")
        decision = self.panel("decision", id=query["request_id"], approve=True)
        self.assertEqual(decision["state"], "done")
        self.assertEqual(decision["result"], dict(refreshed=1721599789, audit_failed=True))
        self.assertEqual(machine(self.owner, token, path, query), decision)
        self.assertEqual(machine(self.owner, token, "control/operations/" + query["request_id"]), decision)
        self.assertEqual(len(requests), 1)

    def test_owner_recovery_notes_uncertain_outcome_without_replaying(self):
        requests=[]
        respond=self.engine.response

        def partial(msg):
            if msg.get("op") == "packages":
                previous=dict(mode="configure",packages=[dict(id="private:amd64",version="2")])
                if msg["action"] == "package-list":
                    return dict(choices=[],updates=[],manager="apt",recovery=dict(count=1,blocked=[]),
                                system=dict(last=previous),
                                package_states=[dict(id="private:amd64",state="configure")])
                if msg["action"] == "system-boot":
                    return dict(last=previous)
                if msg["action"] == "package-configure-plan":
                    return dict(changes=[dict(id="private:amd64",state="configure")],blocked=[])
                if msg["action"] == "package-configure":
                    requests.append(msg["data"]["request_id"])
                    return DROP_REPLY
            return respond(msg)

        self.engine.response=partial
        _,token=self.issue(["components","os-updates","servers"],["read","change"])
        delegated=machine(self.owner,token,"control/nodes/local/package-list",{})
        self.assertNotIn("recovery",delegated)
        self.assertNotIn("package_states",delegated)
        self.assertTrue(delegated["repair_needed"])
        self.assertNotIn("private:amd64",json.dumps(delegated))
        self.assertIsNone(machine(self.owner,token,"control/nodes/local/system-boot",{})["last"])
        self.assertEqual(self.owner.node("package-list")["recovery"]["count"],1)
        options=self.panel("care-options",node="local")
        self.assertEqual(options["packages"],[])
        self.assertTrue(any("dpkg" in reason for reason in options["warnings"]))
        self.assertEqual(self.owner.node("package-configure-plan")["changes"][0]["id"],"private:amd64")
        query=operation(confirm=True,impact=True)
        for _ in range(2):
            self.assertEqual(self.owner.node("package-configure",query,400)["state"],"unknown")
        self.assertEqual(requests,[query["request_id"]])
        self.assertEqual(self.owner.node("package-list")["activity"]["state"],"unknown")
        self.assertIsNone(machine(self.owner,token,"control/nodes/local/package-list",{})["activity"])

    def test_failed_cleanup_commit_and_replay_cannot_enable_deletion(self):
        before = self.owner.node("cleanup-policy")
        for table, condition in [("kv", "NEW.k='cleanup-since'"), ("events", "NEW.kind='cleanup'")]:
            change = operation(policy=before["policy"] | dict(mode="auto"),expected_revision=before["revision"])
            with sqlite3.connect(self.db) as db:
                db.execute(f"""CREATE TRIGGER reject_policy BEFORE INSERT ON {table} WHEN {condition}
                    BEGIN SELECT RAISE(FAIL,'write unavailable'); END""")
            self.owner.node("save-cleanup",change,400)
            with sqlite3.connect(self.db) as db:
                db.execute("DROP TRIGGER reject_policy")
            self.owner.node("save-cleanup",change,400)
            current = self.owner.node("cleanup-policy")
            self.assertEqual(current["revision"],before["revision"])
            self.assertEqual(current["policy"],before["policy"])
            self.assertIsNone(current["schedule"]["next"])
            self.assertIsNone(current["schedule"]["active_since"])

    def test_log_rotation_is_read_only_scoped_and_excluded_from_old_grants(self):
        requests = []
        prior = self.engine.response
        self.engine.features.append("logs")
        def respond(msg):
            if msg["op"] == "docker_logs":
                requests.append(msg)
                return dict(id=msg["target"], driver="json-file", size_bytes=5*1024**2, files=2,
                            source="arivo" if msg.get("instance") else "external", instance=msg.get("instance"))
            return prior(msg)
        self.engine.response = respond
        self.owner.node("docker-logs", {"id":"systemd:fixture.service"}, expected=400)
        self.owner.node("docker-logs", {"id":"docker:missing"}, expected=400)
        path="control/nodes/local/docker-logs"
        query=dict(id="docker:fixture")
        key_id,key=self.issue(["services"])
        _,app=self.issue(["services"], targets=[dict(node="local",project="shop")])
        _,other=self.issue(["applications"])
        for secret in (app,other):
            machine(self.owner,secret,path,query,403)
        self.assertEqual(requests,[])
        actual=machine(self.owner,key,path,query)
        self.assertEqual(actual["driver"],"json-file")
        self.assertEqual(actual["source"],"external")
        self.assertEqual(actual["files"],2)
        op=dict(name="node_docker_logs",arguments=dict(node="local",id="docker:shop"))
        rpc=dict(jsonrpc="2.0",id=2,method="tools/call",params=op)
        result=machine(self.owner,key,"mcp",rpc)["result"]
        self.assertFalse(result["isError"])
        self.assertEqual(json.loads(result["content"][0]["text"])["instance"],"shop:prod")
        self.assertEqual([x.get("instance") for x in requests],[None,"shop:prod"])
        self.assertTrue(all(set(x)<= {"op","target","instance"} for x in requests))
        # Simulate the policy of a key issued before docker-logs existed.
        with sqlite3.connect(self.db) as db:
            slot="api-key:"+key_id
            ops=json.loads(db.execute("SELECT json_extract(v,'$.policy.operations') FROM kv WHERE k=?", (slot,)).fetchone()[0])
            ops.remove("node.docker-logs")
            db.execute("UPDATE kv SET v=json_set(v,'$.policy.operations',json(?)) WHERE k=?", (json.dumps(ops),slot))
        self.assertTrue(machine(self.owner,key,"control/nodes/local/services",{})["items"])
        machine(self.owner,key,path,query,403)
        self.assertTrue(machine(self.owner,key,"mcp",rpc)["result"]["isError"])
        self.assertEqual(len(requests),2)
        self.assertEqual(self.engine.actions,[])

    def test_docker_episode_replay_read_and_recovery_are_independent(self):
        prior=self.engine.response
        tick=int(time.time())
        signals=[]
        def sample(i,code):
            return dict(action="die",hash="a"*64,name="fixture",ns=tick*1000000000+i,exit=code)
        def events(msg):
            if msg["op"]=="docker_events":
                return dict(to=tick,events=signals[:])
            data=prior(msg)
            if msg["op"]=="inventory":
                data[0]["engine"]="fixture-engine"
            return data
        self.engine.response=events
        def read():
            self.owner.node("services",{"refresh":True})
            return [r for r in self.panel("inbox")["items"] if r.get("container")=="a"*64]
        signals.extend(sample(i,137) for i in range(8))
        rows=read()
        self.assertEqual(len(rows),1)
        self.assertEqual(rows[0]["repeats"],8)
        self.assertEqual(len(rows[0]["times"]),8)
        self.panel("inbox",action="read",id=rows[0]["id"])
        same=read()
        self.assertEqual([x["id"] for x in same],[rows[0]["id"]])
        self.assertTrue(same[0]["read"])
        self.assertIsNone(same[0]["resolved"])
        signals.extend([sample(9,0),sample(10,137)])
        fresh=read()
        self.assertEqual(len(fresh),2)
        self.assertEqual(sum(r["resolved"] is None for r in fresh),1)
        self.assertEqual(len(set(r["id"] for r in fresh)),2)

    def test_log_history_batches_are_capped_and_independent_from_live_readers(self):
        from concurrent.futures import ThreadPoolExecutor
        prior=self.engine.response
        calls=[]
        gate=threading.Lock()
        count=peak=0
        self.engine.features.append("logs")
        def respond(msg):
            nonlocal count,peak
            if msg["op"]=="inventory":
                return [dict(name="log-"+str(i),state="running" if i%2 else "exited",
                        container=f"{i+1:064x}",image="app:1",service="web",stack="shop") for i in range(20)]
            if msg["op"]=="log_history":
                with gate:
                    calls.append(msg["target"])
                    count+=1
                    peak=max(peak,count)
                try:
                    self.assertEqual(msg["to"]-msg["from"],900)
                    time.sleep(.025)
                    return {"lines":[msg["target"]],"from":msg["from"],"to":msg["to"]}
                finally:
                    with gate:
                        count-=1
            if msg["op"]=="logs":
                raise AssertionError("a history read attempted to subscribe")
            return prior(msg)
        self.engine.response=respond
        items=[s for s in self.owner.node("services",{"refresh":True})["items"] if s["kind"]=="docker"]
        self.assertEqual(len(items),20)
        def history(s):
            return self.owner.node("service-log-read",{"id":s["id"],"container":s["docker"]["id"],"period":900})
        with ThreadPoolExecutor(max_workers=6) as pool:
            result=list(pool.map(history,items))
        self.assertLessEqual(peak,3)
        self.assertEqual(len(set(calls)),20)
        self.assertEqual([r["lines"][0] for r in result],["docker:"+s["docker"]["id"] for s in items])
        self.assertTrue(all(r["free"]==4 for r in result))
        self.owner.node("service-log-read",{"id":items[0]["id"],"container":"f"*64,"period":900},400)
        self.assertEqual(len(calls),20)

    def test_closed_tab_second_device_reads_the_same_safe_operation_without_replay(self):
        from http.client import HTTPConnection
        from urllib.parse import urlparse
        from http_smoke import Panel,code_for
        phone = Panel(self.owner.base)
        password,secret=self.credentials
        phone.token=phone.send("auth/login",dict(name="owner",password=password,otp=code_for(secret)))["token"]
        accepted,done=threading.Event(),threading.Event()
        previous=self.engine.response
        calls=[]
        def respond(msg):
            if msg["op"]=="service_control" and msg["operation"]=="restart":
                calls.append(msg["target"])
                accepted.set()
                if not done.wait(timeout=12):raise ValueError("fixture not released")
                return {"ok":True}
            return previous(msg)
        self.engine.response=respond
        body=operation(id="docker:fixture",action="restart",phase="running",container="a"*64)
        def read():
            rows=phone.node("deployment-tasks",{"recent":True})
            found=[r for r in rows if r["id"]==body["request_id"]]
            self.assertEqual(len(found),1)
            self.assertNotIn("result",found[0])
            self.assertEqual(found[0]["container"],"a"*64)
            self.assertEqual(found[0]["summary"], {"action": "restart"})
            return found[0]["state"]
        tab=HTTPConnection(urlparse(self.owner.base).netloc,timeout=12)
        try:
            tab.request("POST","/api/v1/nodes/local/service-control",json.dumps(body),{
              "Authorization":"Bearer "+self.owner.token,"X-Arivo":"1","Content-Type":"application/json","Origin":self.owner.base})
            self.assertTrue(accepted.wait(10))
            tab.close()
            self.assertEqual(read(),"running")
        finally:
            done.set()
            tab.close()
        deadline=time.monotonic()+15
        while read()!="done":
            self.assertLess(time.monotonic(),deadline)
            time.sleep(.05)
        self.owner.node("service-control",body)
        self.assertEqual(read(),"done")
        self.assertEqual(calls,["docker:fixture"])
        _,token=self.issue(["applications"])
        machine(self.owner,token,"control/nodes/local/deployment-tasks",{"recent":True},403)

    def test_owner_container_update_summary_preserves_only_checked_evidence(self):
        previous = self.engine.response
        updates = []

        def respond(msg):
            if msg["op"] == "service_control" and msg["operation"] == "update":
                updates.append(msg["target"])
                return response
            return previous(msg)

        self.engine.response = respond
        for response, proof in [
            (dict(updated=1, retained=["private-worker"]), {"updated": 1, "backup_retained": True}),
            (dict(updated=1, retained=[]), {"updated": 1, "backup_retained": False}),
            (dict(updated=1), {"updated": 1}),
            (dict(updated=1, retained="unconfirmed"), {"updated": 1}),
            (dict(ok=True), {}),
        ]:
            with self.subTest(proof=proof):
                body = operation(id="docker:fixture", action="update", check="private-check",
                                 container="a" * 64, phase="running")
                self.assertEqual(self.owner.node("service-control", body), response)
                # Reopening Operations reads the saved status without the live result.
                rows = self.owner.node("deployment-tasks", {"recent": True})
                found = [row for row in rows if row["id"] == body["request_id"]]
                self.assertEqual(len(found), 1)
                row = found[0]
                self.assertEqual(row["state"], "done" if proof else "unknown")
                self.assertEqual(row.get("summary"), {"action": "update", **proof})
                self.assertNotIn("result", row)
                self.assertNotIn("private-", json.dumps(row))
                self.assertEqual(self.owner.node("service-control", body), response)
        self.assertEqual(updates, ["docker:fixture"] * 5)

        # Older subject entries lack the action. A positive stored count
        # confirms an image update, without revealing the raw reply.
        with sqlite3.connect(self.db) as db:
            subjects = json.loads(db.execute("SELECT v FROM kv WHERE k='operation-subjects'").fetchone()[0])
            linked = [row for row in subjects if row["operation"] == "service-control"]
            self.assertEqual(len(linked), 5)
            first = linked[-1]
            first.pop("summary")
            db.execute("UPDATE kv SET v=? WHERE k='operation-subjects'", [json.dumps(subjects)])
        again = self.owner.node("deployment-tasks", {"recent": True})
        earlier = next(row for row in again if row["id"] == first["id"])
        self.assertEqual(earlier["summary"], {"action": "update", "updated": 1, "backup_retained": True})
        self.assertNotIn("private-", json.dumps(earlier))
        self.assertNotIn("result", earlier)
        self.assertEqual(updates, ["docker:fixture"] * 5)

    def test_delegated_container_update_retains_only_the_backup_status(self):
        previous = self.engine.response
        updates = []

        def respond(msg):
            if msg["op"] == "service_control" and msg["operation"] == "update":
                updates.append(msg["target"])
                return response
            return previous(msg)

        self.engine.response = respond
        _, token = self.issue(["services"], ["read", "change", "install"])
        for response, saved in [
            (dict(updated=1, retained=["private-worker"]), dict(updated=1, backup_retained=True)),
            (dict(updated=1, retained=[]), dict(updated=1, backup_retained=False)),
            (dict(updated=1), dict(updated=1)),
        ]:
            with self.subTest(saved=saved):
                body = operation(id="docker:fixture", action="update", check="private-check",
                                 container="a" * 64, phase="running")
                endpoint = "control/nodes/local/service-control"
                live = machine(self.owner, token, endpoint, body)
                self.assertEqual(live["operation_id"], body["request_id"])
                self.assertEqual(live["result"], response)
                row = machine(self.owner, token, "control/operations/" + live["operation_id"])
                self.assertEqual(row["summary"]["action"], "update")
                self.assertEqual(row["state"], "done")
                self.assertEqual(row["result"], saved)
                self.assertNotIn("private-", json.dumps(row))
                self.assertEqual(machine(self.owner, token, endpoint, body), row)
        self.assertEqual(updates, ["docker:fixture"] * 3)

    def test_docker_access_scope_mount_redaction_and_stale_mode(self):
        target="docker:fixture"
        prior=self.engine.response
        self.engine.restart_only=False
        def respond(msg):
            if msg["op"]=="allow_restart":
                self.engine.restart_only=msg["allowed"]
            if msg["op"]=="restart":
                self.assertEqual(msg["expected"]["container"],"a"*64)
                return True
            rows=prior(msg)
            if msg["op"]=="inventory":
                rows[0].update(restart=self.engine.restart_only, mounts=[
                    dict(kind="bind",source="/srv/private-path",destination="/mnt",write=False),
                    dict(kind="volume",source="shop-store",destination="/data",key="private-key")])
                rows[1].update(mounts=[dict(kind="volume",source="shop-store",destination="/data")])
            return rows
        self.engine.response=respond
        self.owner.node("services",{"refresh":True})
        self.owner.node("service-config",operation(id=target, restart=True, manage=True),400)
        self.owner.node("service-config",operation(id=target, expected_access="manage", restart=True, manage=False,container="a"*64))
        self.owner.node("service-config",operation(id=target, expected_access="manage", manage=True),400)
        self.owner.node("service-config",operation(id=target, expected_access="restart", container="b"*64, manage=True),400)
        self.owner.node("service-control",operation(id=target,action="stop"),400)
        self.owner.node("service-control",operation(id=target,action="update"),400)
        self.panel("trigger-save",400,rule=dict(name="Not automatic",signal="service",service=target,
                   action="restart",dry_run=False),node="local",confirm=True)
        operator,token=self.issue(["services"],["read","change"],rules=[
            dict(node="local",operation="node.services",resource="docker:shop",mode="deny"),
            dict(node="local",operation="node.service-control",mode="deny"),
            dict(node="local",operation="node.service-config",mode="deny")])
        query="control/nodes/local/"
        result=machine(self.owner,token,query+"services",{})
        self.assertTrue(result["limited"])
        self.assertEqual([x["id"] for x in result["items"]],[target])
        self.assertNotIn("private-",json.dumps(result))
        self.assertTrue(result["items"][0]["restart"])
        self.assertFalse(result["items"][0]["manage"])
        machine(self.owner,token,query+"service-control",operation(id=target,action="stop"),403)
        receipt=machine(self.owner,token,query+"service-restart",operation(id=target,container="a"*64,phase="running"))
        link="control/operations/"+receipt["operation_id"]
        self.assertEqual(machine(self.owner,token,link)["state"],"done")
        version=next(v["version"] for v in self.panel("api-keys",action="list")["keys"] if v["id"]==operator)
        self.panel("api-keys",action="edit",id=operator,name="reader",version=version,policy=policy(zones=["services"]))
        machine(self.owner,token,link,expected=400)
        self.owner.node("service-config",operation(id=target,restart=False))
        self.owner.node("service-restart",operation(id=target,container="a"*64,phase="running"),400)

    def test_monitoring_only_does_not_confer_control_to_owner_member_api_or_mcp(self):
        target = "docker:fixture"
        self.owner.node("service-config", operation(id=target, manage=False, monitor=False))
        self.engine.features = [
            "app-deploy",
            "app-logs",
            "connections",
            "app-backups",
            "monitoring",
        ]
        writes = []
        prior = self.engine.response

        def observe(msg):
            if msg["op"] in ("allow_restart", "service_control", "restart"):
                writes.append(msg["op"])
            return prior(msg)

        self.engine.response = observe
        self.owner.node("service-config", operation(id=target, monitor=True))
        for key in ["manage", "restart"]:
            denied = self.owner.node("service-config", operation(id=target, **{key: True}), 400)
            self.assertIn("enable services", str(denied))
        _, token = self.issue(["services"], ["read", "change"])
        for transport in ("control", "mcp"):
            query = operation(id=target, manage=True, container="a" * 64)
            if transport == "control":
                pending = machine(
                    self.owner, token, "control/nodes/local/service-config", query, 202
                )
            else:
                params = dict(name="node_service_config", arguments=query | {"node": "local"})
                body = dict(jsonrpc="2.0", id=4, method="tools/call", params=params)
                reply = machine(self.owner, token, "mcp", body)["result"]
                self.assertFalse(reply["isError"])
                pending = json.loads(reply["content"][0]["text"])
            self.assertEqual(pending["state"], "pending")
            result = self.panel("decision", 400, id=pending["operation_id"], approve=True)
            self.assertIn("enable services", str(result))
        from http_smoke import Panel

        invite = self.panel(
            "team",
            action="invite",
            name="observer",
            role="viewer",
            policy=policy(zones=["services"], mode="allow"),
        )
        reader = Panel(self.owner.base)
        reader.token = reader.send(
            "auth/join", dict(name="observer", code=invite["code"], password="fixture-viewer-2026")
        )["token"]
        reader.node("service-config", operation(id=target, monitor=False), 403)
        self.engine.features.remove("monitoring")
        denied = self.owner.node("service-config", operation(id=target, monitor=False), 400)
        self.assertIn("enable monitoring", str(denied))
        row = next(
            r for r in self.owner.node("services", {"refresh": True})["items"] if r["id"] == target
        )
        self.assertTrue(row["monitor"])
        self.assertFalse(row["restart"] or row["manage"])
        self.assertEqual(writes, [])

    def test_log_view_is_pinned_and_does_not_confer_export_or_control(self):
        from http_smoke import Panel
        from http_scenarios import raw
        self.engine.features.append("logs")
        calls = []
        prior = self.engine.response
        def respond(msg):
            if msg["op"]=="inventory":
                return prior(msg) + [dict(name=name,container=letter*64,image="demo/shop:1.4",
                      state="running",ports=[dict(address="127.0.0.1",port=80,host=port,protocol="tcp")])
                      for name,letter,port in [("db","c",5432),("backend","d",18080),("frontend","e",8080)]]
            if msg["op"] == "logs":
                calls.append(msg["target"])
                return True
            return prior(msg)
        self.engine.response = respond
        def guest(name, rules):
            invited = self.panel("team", action="invite", name=name, role="viewer",
                policy=policy(zones=["logs","services"],rules=rules))
            member = Panel(self.owner.base)
            member.token = member.send("auth/join", dict(name=name,code=invited["code"],
                                      password="test-only-member-2026"))["token"]
            return member
        self.owner.node("services",{"refresh":True})
        reader = guest("logviewer",[dict(node="local",operation="node.service-log-export",mode="deny")])
        denied = guest("excluded",[dict(node="local",operation="node.service-log-read",
                                        resource="shop:prod",mode="deny")])
        target = "docker:shop"
        query = "/api/v1/nodes/local/logs/"+target+"?container="
        with raw(reader,query+"b"*64) as response:
            self.assertEqual(response.status,200)
            self.assertIn(b'"end":true',response.read())
        reader.node("service-log-export", dict(target=target,lines=500),403)
        reader.node("service-control", operation(id=target,action="stop"),403)
        for who, key, status in [(reader,"a",404),(denied,"b",403)]:
            with raw(who,query+key*64) as response:
                self.assertEqual(response.status,status)
        self.assertEqual(calls,["docker:"+"b"*64])
        inventory = reader.node("services")["items"]
        for name in ("db","backend","frontend"):
            if name=="frontend":
                calls.clear()
                selected = next(v for v in inventory if any(b["host"]==8080 for b in v["docker"]["ports"] or []))
                self.assertEqual(selected["id"], "docker:frontend")
            else:
                selected=next(v for v in inventory if v["name"]==name)
            with reader.stream("logs/"+selected["id"]+"?container="+selected["docker"]["id"]) as response:
                self.assertIn(b'"end":true',response.read())
        self.assertEqual(calls,["docker:"+"e"*64])

    def test_direct_port_restarts_discard_inventory_taken_while_container_was_down(self):
        self.engine.features.extend(["apps","network"])
        with sqlite3.connect(self.db) as db:
            item=json.loads(db.execute("SELECT v FROM kv WHERE k='instance:shop:prod'").fetchone()[0])
            item["config"].update(port=8080, direct=True)
            db.execute("UPDATE kv SET v=? WHERE k='instance:shop:prod'",(json.dumps(item),))
        observed = "running"
        sent = []
        respond = self.engine.response
        def switch(msg):
            nonlocal observed
            if msg["op"] == "bind":
                # The discovery loop sees exit between the old and new process.
                # This transient sample must not represent a completed restart.
                observed = "exited"
                pending = self.owner.node("services", {"refresh":True})
                self.assertFalse(pending["control"])
                self.assertEqual(pending["version"], 0)
                self.assertEqual(pending["items"], [])
                self.assertEqual(pending["warning_presentation"]["key"], "server.services.busy")
                for source in ("docker", "systemd"):
                    self.assertFalse(pending["sources"][source]["complete"])
                during = self.owner.node("projects")[0]
                self.assertEqual(during["id"], current["id"])
                self.assertEqual(during["config_version"], current["config_version"])
                self.assertTrue(during["runtime"]["busy"])
                self.assertTrue(during["runtime"]["unknown"])
                self.assertFalse(during["runtime"]["running"])
                self.assertNotIn("env", during)
                self.assertNotIn("compose_yaml", during)
                self.assertNotIn("not-in-reports", json.dumps(during))
                observed = "running"
                sent.append(msg["publish"])
                item["config"].update(publish=msg["publish"], direct_public=msg["direct_public"])
                return item
            rows = respond(msg)
            if msg["op"] == "inventory":
                next(row for row in rows if row["name"]=="shop")["state"]=observed
            return rows

        self.engine.response=switch
        current=self.owner.node("projects")[0]
        for port in (18083,18084,0):
            changed=self.owner.node("bind-domains", operation(id=current["id"],publish=port,
                     direct_public=bool(port),direct_running=True,expected_config=current["config_version"]))
            current=self.owner.node("projects")[0]
            self.assertTrue(changed["runtime"]["running"])
            self.assertTrue(current["runtime"]["running"])
            self.assertNotIn("busy", current["runtime"])
            inventory = self.owner.node("services")
            self.assertGreater(inventory["version"], 0)
            self.assertTrue(inventory["sources"]["docker"]["complete"])
            self.assertTrue(next(row for row in inventory["items"] if row["name"] == "shop")["running"])
            self.assertEqual(current["publish"],port)
            self.assertEqual(current["config_version"],changed["config_version"])
        self.assertEqual(sent,[18083,18084,0])

    def test_direct_publication_binds_confirmed_downtime_through_api_and_mcp(self):
        access = policy(zones=["applications", "network"], rights=["read", "change"], mode="ask")
        self.engine.features.extend(["apps", "network"])
        token = self.panel("api-keys", action="create", name="direct-port", policy=access)["token"]
        http = machine(self.owner, token, "openapi.json")["paths"]["/nodes/{node}/bind-domains"]
        schema = http["post"]["requestBody"]["content"]["application/json"]["schema"]
        tools = machine(self.owner, token, "mcp",
                        dict(jsonrpc="2.0", id=3, method="tools/list", params={}))["result"]["tools"]
        mcp = next(v for v in tools if v["name"] == "node_bind_domains")["inputSchema"]
        for contract in (schema, mcp):
            self.assertIn("expected_config", contract["required"])
            field = contract["properties"]["direct_running"]
            self.assertEqual(field["type"], "boolean")
            self.assertIn("immediate restart", field["description"])
            self.assertIn("runtime.running", field["description"])
            self.assertIn("runtime.unknown=true", field["description"])

        observed = "running"
        sent = []
        respond = self.engine.response
        with sqlite3.connect(self.db) as db:
            item = json.loads(db.execute("SELECT v FROM kv WHERE k='instance:shop:prod'").fetchone()[0])
        item["config"].update(port=8080, direct=True)

        def save():
            with sqlite3.connect(self.db) as db:
                db.execute("UPDATE kv SET v=? WHERE k='instance:shop:prod'", (json.dumps(item),))
            self.owner.node("services", {"refresh": True})

        def observe(msg):
            if msg["op"]=="network" and msg.get("action")=="proxy":
                return {"engine":"none","pending":None,"trial":None}
            if msg["op"] == "bind":
                sent.append((msg["publish"], msg.get("direct_running")))
                item["config"].update(publish=msg["publish"], direct_public=msg["direct_public"])
                return item
            rows = respond(msg)
            if msg["op"] == "inventory":
                next(row for row in rows if row["name"] == "shop")["state"] = observed
            return rows

        self.engine.response = observe
        save()
        project = self.owner.node("projects")[0]
        body = dict(id=project["id"], publish=18083, direct_public=True,
                    expected_config=project["config_version"])
        for missing in ({}, {"direct_running":None}, {"direct_running":"false"}, {"direct_running":False}):
            self.owner.node("bind-domains", operation(**(body | missing)), 400)
        path = "control/nodes/local/bind-domains"
        pending = machine(self.owner, token, path, operation(**body, direct_running=True), 202)
        self.assertIn("перезапуститься", pending["summary"]["Простой"])
        observed = "unknown"
        save()
        self.assertTrue(self.owner.node("projects")[0]["runtime"]["unknown"])
        self.owner.node("bind-domains", operation(**body, direct_running=True), 400)
        self.panel("decision", 400, id=pending["operation_id"], approve=True)
        self.assertEqual(sent, [])
        observed = "running"
        save()
        pending = machine(self.owner, token, path, operation(**body, direct_running=True), 202)
        self.panel("decision", id=pending["operation_id"], approve=True)
        self.assertEqual(sent, [(18083, True)])
        observed = "exited"
        item["runtime"]["running"] = False
        save()
        stopped = self.owner.node("projects")[0]
        query = operation(node="local", id=project["id"], publish=0, direct_running=False,
                          expected_config=stopped["config_version"])
        rpc = dict(jsonrpc="2.0", id=7, method="tools/call",
                   params=dict(name="node_bind_domains", arguments=query))
        result = machine(self.owner, token, "mcp", rpc)["result"]
        self.assertFalse(result["isError"])
        removal = json.loads(result["content"][0]["text"])
        self.assertIn("остановленного", removal["summary"]["Простой"])
        self.panel("decision", id=removal["operation_id"], approve=True)
        self.assertEqual(sent, [(18083, True), (0, False)])

    def test_delegated_binding_requires_a_live_mode_and_exact_revision_before_approval(self):
        access = policy(zones=["applications", "network"], rights=["read", "change"], mode="allow")
        self.engine.features.extend(["apps", "network"])
        token = self.panel("api-keys", action="create", name="check-bindings", policy=access)["token"]
        path="control/nodes/local/bind-domains"
        proxy={"engine":"none","pending":None,"trial":None}
        sent=[]
        observed="running"
        respond=self.engine.response
        def fake(msg):
            if msg["op"]=="network" and msg.get("action")=="proxy":
                return dict(proxy)
            if msg["op"]=="bind":
                sent.append(msg)
                return item
            result=respond(msg)
            if msg["op"]=="inventory":
                next(row for row in result if row["name"]=="shop")["state"]=observed
            return result
        self.engine.response=fake
        with sqlite3.connect(self.db) as db:
            item=json.loads(db.execute("SELECT v FROM kv WHERE k='instance:shop:prod'").fetchone()[0])
        item["config"].update(port=8080, direct=True)
        def save():
            with sqlite3.connect(self.db) as db:
                db.execute("UPDATE kv SET v=? WHERE k='instance:shop:prod'",(json.dumps(item),))
            self.owner.node("services",{"refresh":True})
            return self.owner.node("projects")[0]
        project=save()
        self.assertTrue(project["runtime"]["running"])
        valid=dict(id=project["id"],publish=18082,direct_public=True,direct_running=True,
                   expected_config=project["config_version"])
        def rejected(query):
            machine(self.owner,token,path,operation(**query),400)
            rpc=dict(jsonrpc="2.0",id=4,method="tools/call",
                     params=dict(name="node_bind_domains",arguments=operation(node="local",**query)))
            reply=machine(self.owner,token,"mcp",rpc)["result"]
            self.assertTrue(reply["isError"])
            self.assertEqual(sent,[])
        for field in ("expected_config","direct_running"):
            missing=valid.copy()
            del missing[field]
            rejected(missing)
        for value in (None,"",0,"1"*63,"x"*64,"0"*64):
            rejected(valid|dict(expected_config=value))
        for value in (None,"",0,"false",False):
            rejected(valid|dict(direct_running=value))
        rejected(valid|dict(direct_public=False))
        for observation in ("exited","unknown"):
            observed=observation
            latest=save()
            self.assertFalse(latest["runtime"]["running"])
            rejected(valid)
            if observation=="unknown":
                self.assertTrue(latest["runtime"]["unknown"])
                rejected(valid|dict(direct_running=False))
        observed="running"
        for field,value in (("publication_pending",True),("recovery","stop")):
            item["runtime"][field]=value
            save()
            rejected(valid)
            del item["runtime"][field]
        save()
        for state in ({"engine":"caddy"},{"engine":"traefik"},{"engine":"unsupported"},
                      {"engine":"none","pending":{"ticket":"trial"}},{"engine":"none","managed":False}):
            proxy.clear()
            proxy.update(state)
            rejected(valid)
        self.assertEqual(self.panel("inbox",action="list")["decisions"],0)
        proxy.clear()
        proxy["engine"]="none"
        changed=machine(self.owner,token,path,operation(**valid),202)
        observed="exited"
        save()
        self.panel("decision",400,id=changed["operation_id"],approve=True)
        self.assertEqual(sent,[])
        observed="running"
        save()
        proposal=machine(self.owner,token,path,operation(**valid),202)
        proxy["engine"]="caddy"
        self.panel("decision",400,id=proposal["operation_id"],approve=True)
        self.assertEqual(sent,[])
        # A proxied edit does not request a restart and does not send the
        # direct-only flag. Switching engines still invalidates its approval.
        item["config"]["direct"]=False
        project=save()
        normal=dict(id=project["id"],publish=18082,expected_config=project["config_version"])
        rejected(normal|dict(direct_running=True))
        rejected(normal|dict(direct_public=True))
        rejected(normal|dict(previous_domains=["stale.example.test"]))
        rejected(normal|dict(domains=["current.example.test"],redirect_aliases=True))
        rejected(normal|dict(domains=["current.example.test","current.example.test"]))
        proposal=machine(self.owner,token,path,operation(**normal),202)
        proxy["engine"]="traefik"
        self.panel("decision",400,id=proposal["operation_id"],approve=True)
        self.assertEqual(sent,[])
        domains=[f"site{i}.example.test" for i in range(34)]
        proposal=machine(self.owner,token,path,operation(**normal,domains=domains,redirect_aliases=True),202)
        self.assertEqual(proposal["summary"]["domains"],domains)
        self.assertEqual(proposal["summary"]["Переход на основной домен"],"Включить")
        self.panel("decision",id=proposal["operation_id"],approve=True)
        self.assertEqual(len(sent),1)
        self.assertEqual(sent[0]["expected_config"],normal["expected_config"])
        self.assertNotIn("direct_running",sent[0])
        self.assertEqual(sent[0]["domains"],domains)
        self.assertTrue(sent[0]["redirect_aliases"])

    def test_backup_create_asks_owner_and_rechecks_the_exact_destination(self):
        access = policy(zones=["applications", "backups"], rights=["read", "change"], mode="ask")
        grant = self.panel("api-keys", action="create", name="approve-backup", policy=access)
        token = grant["token"]
        path = "control/nodes/local/backup-create"
        project = self.owner.node("projects")[0]
        self.assertEqual(project["publish"], 0)
        self.assertTrue(project["runtime"]["running"])
        body = dict(id=project["id"], release=project["runtime"]["release"],
                    destination=self.engine.destination, running=True, confirm=True)
        for override in ({"release": "9"*32}, {"destination": "f"*64}, {"running": False}):
            machine(self.owner, token, path, operation(**(body | override)), 400)
        pending = machine(self.owner, token, path, operation(**body), 202)
        self.assertEqual(pending["state"], "pending")
        self.assertIn(body["destination"][:12], pending["summary"].values())
        self.assertTrue(any("Остановка" in str(v) for v in pending["summary"].values()))
        self.assertEqual(pending["summary_display"]["Настройки · Простой"]["value"],"The app will be unavailable while Arivo takes the snapshot.")
        reviewed=machine(self.owner,token,"control/operations/"+pending["operation_id"],**{"X-Arivo-Language":"de"})
        self.assertEqual(reviewed["summary"],pending["summary"])
        self.assertEqual(reviewed["summary_display"]["Настройки · Простой"]["name"],"Einstellungen · Ausfallzeit")
        self.assertIn("stoppt die Anwendung",reviewed["summary_display"]["Настройки · Простой"]["value"])
        self.assertIn("nicht erreichbar",reviewed["summary_display"]["Настройки · Простой"]["value"])
        self.assertEqual(self.engine.actions, [])
        self.engine.destination = "e"*64
        self.panel("decision", 400, id=pending["operation_id"], approve=True)
        for tag,hint in [("en","Check permissions"), ("de","Berechtigungen"), ("ru","Проверьте права")]:
            failed=machine(self.owner,token,"control/operations/"+pending["operation_id"],**{"X-Arivo-Language":tag})
            self.assertEqual(failed["state"], "failed")
            self.assertEqual(failed["result_error_key"],"server.receipt.failed")
            self.assertIn(hint,failed["result"]["error"])
            self.assertEqual(list(failed["result"]),["error"])
        self.assertEqual(self.engine.actions, [])
        query = operation(**(body | dict(destination=self.engine.destination)))
        fresh = machine(self.owner, token, path, query, 202)
        self.assertEqual(fresh["state"], "pending")
        self.assertEqual(self.engine.actions, [])
        self.engine.index_pending = True
        reply = self.panel("decision", id=fresh["operation_id"], approve=True)
        expected = dict(snapshot=self.engine.backup, index_pending=True)
        self.assertEqual(reply["result"], expected)
        self.assertEqual(self.engine.actions, ["backup-create"])
        repeated = machine(self.owner, token, path, query)
        self.assertEqual(repeated["state"], "done")
        self.assertEqual(repeated["result"], expected)
        status = "control/operations/" + fresh["operation_id"]
        self.assertEqual(machine(self.owner, token, status)["result"], expected)
        access["rules"] = [dict(operation="node.backup-status", node="local", resource=project["id"], mode="deny")]
        self.panel("api-keys", action="edit", id=grant["key"]["id"], version=grant["key"]["version"], policy=access)
        self.assertEqual(machine(self.owner, token, status)["result"], {})
        # A legacy failure can contain additional fields. Projection must
        # enforce current read permissions independently of the explanation.
        with sqlite3.connect(self.db) as db:
            db.execute("UPDATE kv SET v=json_set(v,'$.state','failed','$.result.error',?) WHERE k=?",
                       ("Original legacy failure", "receipt:"+fresh["operation_id"]))
        for tag in ("en","ru","de"):
            status_result=machine(self.owner, token, status, **{"X-Arivo-Language":tag})
            self.assertEqual(status_result["state"],"failed")
            self.assertEqual(list(status_result["result"]),["error"])
            self.assertIn("Original legacy failure",status_result["result"]["error"])
            self.assertNotIn(self.engine.backup,json.dumps(status_result))
        self.assertEqual(self.engine.actions, ["backup-create"])

    def test_backup_create_cannot_be_reviewed_when_runtime_is_unknown(self):
        access = policy(zones=["applications", "backups"], rights=["read", "change"], mode="ask")
        token = self.panel("api-keys", action="create", name="unknown-backup", policy=access)["token"]
        respond = self.engine.response

        def missing_shop(msg):
            result = respond(msg)
            if msg["op"] == "inventory":
                return dict(partial=True, items=[item for item in result if item["name"] != "shop"])
            return result

        self.engine.response = missing_shop
        self.owner.node("services", {"refresh": True})
        project = self.owner.node("projects")[0]
        self.assertTrue(project["runtime"]["unknown"])
        self.assertFalse(project["runtime"]["running"])
        args = operation(id=project["id"], release=project["runtime"]["release"],
                         destination=self.engine.destination, running=False, confirm=True)
        reply = machine(self.owner, token, "control/nodes/local/backup-create", args, 400)
        self.assertIn("Instance state not confirmed", reply["error"])
        self.assertEqual(self.panel("inbox")["decisions"], 0)
        self.assertEqual(self.engine.actions, [])

    def test_external_compose_binds_only_an_owner_review_and_never_resurrects_it(self):
        from concurrent.futures import ThreadPoolExecutor
        engine = "a"*64
        ids = ["1"*64, "2"*64]
        selection = dict(project="external", engine=engine, ids=ids)
        query = dict(project="external", selection=selection)
        basis = "e"*64
        history = []
        original = self.engine.response
        revoke = False
        def respond(msg):
            if msg["op"] != "compose_review":
                return original(msg)
            history.append(msg)
            if revoke:
                self.engine.features.remove("compose-link")
            return dict(basis=basis, report=dict(source=dict(files=["compose.yaml"]), service_files={},
                        issues=[], members=[dict(service="worker", id=v) for v in ids]))
        self.engine.response = respond
        self.owner.node("compose-review",query,400)
        self.assertEqual(history,[])
        self.engine.features.append("compose-link")
        self.assertEqual(self.owner.node("compose-links")["links"], [])
        _,token = self.issue(["applications","services"], ["read","change","install"])
        for name in ("compose-links","compose-review","compose-link","compose-draft","compose-plan","compose-unlink"):
            machine(self.owner,token,"control/nodes/local/"+name,query,403)
            packet = dict(jsonrpc="2.0",id=3,method="tools/call",
                params=dict(name="node_"+name.replace("-","_"),arguments=dict(query,node="local")))
            result = machine(self.owner,token,"mcp",packet)
            self.assertTrue("error" in result or result["result"]["isError"])
        self.assertEqual(history,[])
        data = self.owner.node("compose-review",query)
        self.assertTrue(data["ready"])
        self.assertNotIn(basis,json.dumps(data))
        args = dict(query,token=data["token"],confirm=True)
        for different in (dict(engine="b"*64),dict(project="elsewhere"),
                          dict(ids=["3"*64]),dict(source=dict(files=["new.yaml"]))):
            dirty = args | dict(selection=selection | different)
            self.owner.node("compose-link",operation(**dirty),400)
        self.owner.node("compose-link",operation(**(args | dict(confirm=False))),400)
        revoke=True
        self.owner.node("compose-link",operation(**args),400)
        revoke=False
        self.engine.features.append("compose-link")
        self.assertEqual(self.owner.node("compose-links")["links"],[])
        basis = "f"*64
        self.owner.node("compose-link",operation(**args),400)
        args["token"] = self.owner.node("compose-review",query)["token"]
        accepted = operation(**args)
        with ThreadPoolExecutor(max_workers=3) as pool:
            jobs=[pool.submit(self.owner.node,"compose-link",req) for req in [accepted,accepted,operation(**args)]]
            replies=[job.result() for job in jobs]
        self.assertEqual(replies,[replies[0]]*3)
        link,=self.owner.node("compose-links")["links"]
        self.assertEqual(link["ids"],ids)
        self.assertEqual(link["source"]["files"],["compose.yaml"])
        self.assertNotIn(basis,json.dumps(link))
        self.assertNotIn(args["token"],json.dumps(link))
        ref = dict(project=selection["project"],version=link["version"])
        checked = self.owner.node("compose-review",ref)
        draft = dict(service="worker",replicas=3)
        self.owner.node("compose-draft",operation(**ref,token=checked["token"],draft=dict(draft,env={"TOKEN":"fake"})),400)
        saved = self.owner.node("compose-draft",operation(**ref,token=checked["token"],draft=draft))
        self.owner.node("compose-unlink",operation(**ref,confirm=True),400)
        ref["version"]=saved["version"]
        proposal=self.owner.node("compose-plan",ref)
        self.assertEqual(proposal["plan"]["affected"],ids)
        self.assertFalse(proposal["plan"]["can_apply"])
        basis = "a"*64
        changed=self.owner.node("compose-plan",ref)
        self.assertFalse(changed["ready"] or changed["plan"]["current"] or changed["token"])
        self.owner.node("compose-unlink",operation(**ref,confirm=True))
        basis = "f"*64
        self.owner.node("compose-link",operation(**args),400)
        self.assertEqual(self.owner.node("compose-link",accepted),replies[0])
        self.assertEqual(self.owner.node("compose-links")["links"],[])
        self.assertFalse(self.engine.actions)
        with sqlite3.connect(self.db) as con:
            self.assertEqual(con.execute("select count(*) from events where target='external' and kind='project'").fetchone()[0],3)

    def test_blocked_connection_stays_blocked_for_repository_detection(self):
        self.engine.features.extend(["apps","connections"])
        calls=[]
        saved=self.engine.response
        def track(msg):
            if msg["op"]=="detect":calls.append("detect")
            return saved(msg)
        self.engine.response=track
        for mode in ["deny","ask"]:
            _,token=self.issue(["applications","integrations"],["read","install"],rules=[
                dict(node="local",resource="",operation="node.source-access",mode=mode)])
            machine(self.owner,token,"control/nodes/local/detect",dict(repo="https://fixture.invalid/review.git",
                project="shop",branch="main",git_access="test-connection"),403)
        self.assertEqual(calls,[])

    def test_workflow_options_and_nested_actions_exclude_explicitly_hidden_instances(self):
        zones=["profiles","maintenance","servers","applications","backups","automation","app-updates"]
        _,token=self.issue(zones,["read","change","install"],rules=[
            dict(operation="node.projects",node="local",resource="shop:prod",mode="deny")])
        profile=self.panel("profile-save",settings=dict(name="Hidden",backup=dict(cron="0 8 * * 2",zone="UTC",verify=True)))
        self.assertEqual(self.api(token,"care-options",node="local")["instances"],[])
        data=dict(id=profile["id"],node="local")
        self.assertEqual(self.api(token,"profile-review",**data)["instances"],[])
        self.api(token,"profile-review",403,**data,instance="shop:prod")
        for key in ["apps","backups"]:
            self.mcp(token,"care-plan",False,servers=[{"node":"local",key:["shop:prod"]}],min_free_mib=1)
        self.assertEqual(self.engine.actions,[])

    def test_profile_explanations_do_not_revise_the_plan_or_override_an_exception(self):
        profile=self.panel("profile-save",settings=dict(name="Fixture {fields}",packages=["tree"],managed_ssh=True))
        args=dict(id=profile["id"],node="local",created=int(time.time()))
        old=self.engine.response
        labels=True
        def respond(msg):
            if msg["op"]=="ssh_access" and msg["action"]=="ssh-users":
                reply=dict(managed=False,reason="legacy SSH {name}",users=[])
                if labels:
                    reply["labels"]=dict(reason=dict(key="server.ssh_check.sources",args={}))
                return reply
            answer=old(msg)
            if msg["op"]=="packages" and msg["action"]=="package-install-plan":
                answer["blocked"]=["first refusal","second refusal"]
                if labels:
                    answer["blocked_labels"]=[dict(key="server.package.busy",args={}),
                                              dict(key="server.package.held",args=dict(package="tree"))]
            return answer
        self.engine.response=respond
        snapshot=None
        for tag, package, ssh in [("de","Paketmanager","Schlüsselquellen"),
                                  ("en","package manager","Custom key sources"),
                                  ("ru","Пакетный менеджер","источники ключей")]:
            review=self.owner.send("panel/profile-review",args,**{"X-Arivo-Language":tag})
            rows={v["key"]:v for v in review["rows"]}
            self.assertIn(package,rows["package:tree"]["reason"])
            self.assertEqual(rows["package:tree"]["labels"]["reason"]["key"],"server.package.busy")
            self.assertIn(ssh,rows["ssh"]["reason"])
            self.assertEqual(rows["ssh"]["labels"]["reason"]["args"]["reason"]["key"],"server.ssh_check.sources")
            self.assertEqual([r["state"] for r in review["rows"]],["manual","manual"])
            snapshot=snapshot or review["plan"]
            self.assertEqual(review["plan"],snapshot)
        labels=False
        legacy=self.panel("profile-review",**args)
        self.assertEqual(legacy["plan"],snapshot)
        self.assertIn("first refusal",legacy["rows"][0]["reason"])
        self.assertIn("legacy SSH {name}",legacy["rows"][1]["reason"])
        labels=True
        self.panel("profile-exceptions",**args,plan=snapshot,exceptions=["ssh","package:tree"])
        changed=self.owner.send("panel/profile-review",args,**{"X-Arivo-Language":"de"})
        self.assertNotEqual(changed["plan"],snapshot)
        for row in changed["rows"]:
            self.assertEqual(row["state"],"excluded")
            self.assertEqual(row["labels"]["reason"]["key"],"server.profile.exception")
        self.assertFalse(self.engine.actions)

    def test_profile_only_applies_approved_components_and_target_backup(self):
        profile=self.panel("profile-save",settings=dict(name="Prepare",packages=["tree"],
                            backup=dict(cron="0 8 * * 2",zone="UTC",verify=True)))
        spec=dict(id=profile["id"],node="local")
        unbound=self.panel("profile-review",**spec)
        self.assertIn("shop:prod",unbound["instances"])
        self.assertEqual(next(r for r in unbound["rows"] if r["key"]=="backup")["state"],"manual")
        spec["instance"]="shop:prod"
        preview=self.panel("profile-review",**spec)
        self.assertEqual([r["state"] for r in preview["rows"]],["change","change"])
        self.assertNotIn("not-in-reports",json.dumps(preview))
        self.assertNotIn("private-value",json.dumps(preview))
        args=spec|dict(plan=preview["plan"],created=preview["created"],only=["package:tree","backup"],
                       impact=True,confirm=True)
        self.engine.version="2"
        self.panel("profile-apply",400,**args)
        self.assertEqual(self.engine.actions,[])
        self.engine.version="1"
        self.panel("profile-apply",400,**(args|dict(impact=False)))
        _,limited=self.issue(["profiles","automation","package-install","backups","applications"],["read","change","install"])
        self.api(limited,"profile-review",403,**spec)
        _,token=self.issue(["profiles","automation","package-install","backups","applications"],
                           ["read","change","install"],packages=["tree"])
        self.mcp(token,"profile-review",**spec)
        request=operation(**args)
        proposal=machine(self.owner,token,"control/panel/profile-apply",request,202,**{"X-Arivo-Language":"de"})
        replay=machine(self.owner,token,"control/panel/profile-apply",request,202,**{"X-Arivo-Language":"ru"})
        self.assertEqual(replay["operation_id"],proposal["operation_id"])
        self.assertEqual(replay["summary"],proposal["summary"])
        self.assertNotEqual(replay["summary_display"]["Изменения"]["value"],proposal["summary_display"]["Изменения"]["value"])
        self.assertIn("tree",proposal["summary"]["Изменения"])
        self.assertIn("tree",proposal["summary_display"]["Изменения"]["value"])
        self.assertFalse(self.engine.actions)
        self.panel("decision",id=proposal["operation_id"],approve=True)
        self.assertEqual(self.engine.actions,["package-install"])
        unchanged=self.panel("profile-review",**spec)
        self.assertEqual([r["state"] for r in unchanged["rows"]],["matched","matched"])
        response=self.panel("jobs")
        created=[j for j in response["jobs"] if j["instance"]=="shop:prod"]
        self.assertEqual(len(created),1)
        job=created[0]
        self.assertEqual(job["title"],"Backup · shop:prod")
        for tag,prefix in [("de","Sicherung"),("ru","Резервная копия"),("en","Backup")]:
            current=self.owner.send("panel/jobs",**{"X-Arivo-Language":tag})
            self.assertEqual(current["jobs"],response["jobs"])
            title=current["job_titles"][job["id"]]
            self.assertEqual(title["presentation"]["key"],"server.profile.backup")
            self.assertEqual(title["title"],prefix+" · shop:prod")
            saved=next(r for r in current["events"] if r.get("presentation",{}).get("key")=="server.profile_job.saved")
            self.assertIn(title["title"],saved["display"]["message"])
        self.assertEqual(self.engine.actions,["package-install"])

    def restart(self, ask=False):
        self.engine.online=False
        rule=dict(name="Worker",signal="service",service="docker:fixture",action="restart",
                  delay=0,cooldown=1,dry_run=False,ask=ask)
        return self.panel("trigger-save",rule=rule,node="local",confirm=True)

    def check_rule(self,r):
        return self.panel("trigger-check",node="local",id=r["id"],generation=r["generation"])

    def test_revoked_rule_is_owner_only_and_cannot_follow_a_reused_node_name(self):
        def register():
            node=uuid.uuid4().hex
            device=dict(id=node,name="Mirror",control=True,updates=False,fingerprint="fixture",created=1)
            with sqlite3.connect(self.db) as con:
                con.execute("INSERT INTO kv(k,v) VALUES(?,?)",("device:"+node,json.dumps(device)))
            return node
        node=register()
        spec=dict(name="Original",signal="disk",action="notify",threshold=95,dry_run=True)
        rule=self.panel("trigger-save",node=node,rule=spec)
        self.panel("revoke",id=node)
        replacement=register()
        self.assertEqual(self.panel("trigger-list",node=replacement)["items"],[])
        stale=self.panel("trigger-list",node=node)["items"][0]
        self.assertEqual(stale["former_node"],"Mirror")
        self.assertTrue(stale["paused"])
        self.assertGreater(stale["generation"],rule["generation"])
        _,token=self.issue(["triggers","servers"])
        self.assertNotIn("detached",self.api(token,"trigger-list",node="local"))
        self.mcp(token,"trigger-list",False,node=node)
        request=dict(node=node,id=rule["id"],generation=stale["generation"])
        self.panel("trigger-pause",400,**request,paused=False)
        self.panel("trigger-check",400,**request)
        self.panel("trigger-delete",400,**(request|dict(generation=rule["generation"])),confirm=True)
        self.panel("trigger-delete",**request,confirm=True)
        self.assertEqual(self.panel("trigger-list",node="local")["detached"],[])
        with sqlite3.connect(self.db) as con:
            self.assertEqual(con.execute("SELECT COUNT(*) FROM kv WHERE k GLOB 'trigger:*'").fetchone()[0],0)
        self.assertEqual(self.engine.actions,[])

    def test_explicit_pause_survives_a_stale_edit_and_duplicate_requests(self):
        spec=dict(title="Nightly",action="backup",instance="shop:prod",targets=["local"],
                  cron="0 3 * * *",zone="UTC",notify=True,window_minutes=7)
        self.panel("job-save",400,job=spec)
        spec["backup"] = dict(destination=self.engine.destination, running=True, release=self.engine.release)
        self.panel("job-save",400,job=spec)
        spec["backup"]["lineage"] = self.engine.release
        for stale in [dict(running=False),dict(destination="e"*64),dict(release="c"*32),dict(lineage="b"*32)]:
            self.panel("job-save",400,job=spec | {"backup": spec["backup"] | stale})
        saved=self.panel("job-save",job=spec)
        self.assertEqual(saved["revision"],1)
        old={"id":saved["id"],"revision":saved["revision"]}
        self.panel("job-pause",paused=True,**old)
        self.panel("job-save",400,job=spec|old|dict(title="stale",paused=False))
        self.panel("job-save",400,job=spec|dict(id=saved["id"],paused=False))
        self.panel("job-pause",400,paused=False,**old)
        self.panel("job-run",400,**old)
        self.panel("job-delete",400,**old)
        paused=self.panel("jobs")["jobs"][0]
        self.assertTrue(paused["paused"])
        current=dict(id=paused["id"],revision=paused["revision"])
        renamed=self.panel("job-save",job=spec|current|dict(title="New",paused=False))
        self.assertTrue(renamed["paused"])
        self.assertEqual(renamed["title"],"New")
        self.assertEqual(renamed["window_minutes"],7)
        self.panel("job-save",400,job=spec|current|dict(title="Conflicting edit"))
        self.panel("job-pause",id=renamed["id"],revision=renamed["revision"],paused=False)
        active=self.panel("jobs")["jobs"][0]
        self.assertFalse(active["paused"])
        self.assertGreater(active["next"][0],time.time())
        self.assertEqual(active["title"],"New")
        self.assertEqual(self.engine.actions,[])

    def test_a_disabled_local_policy_blocks_active_restart_but_accepts_reports(self):
        self.engine.features.remove("auto-restart")
        rule=dict(name="Disabled",signal="service",service="docker:fixture",action="restart",
                  delay=0,ask=False,dry_run=False)
        self.panel("trigger-save",400,rule=rule,node="local",confirm=True)
        self.panel("trigger-save",rule=rule|dict(dry_run=True),node="local")
        self.assertEqual(self.engine.restarts,0)

    def test_partial_or_failed_systemd_inventory_never_triggers_a_restart(self):
        target="systemd:fixture.service"
        service=dict(unit="fixture.service",load="loaded",active="active",sub="running")
        self.engine.units=[service]
        self.owner.node("services",{"refresh":True})
        self.owner.node("service-config",operation(id=target,restart=True,monitor=True))
        spec=dict(name="Guard",signal="service",service=target,action="restart",
                  delay=0,ask=False,dry_run=False)
        row=self.panel("trigger-save",rule=spec,node="local",confirm=True)
        for units in [None,None,[],[{}]*2048+[service],[service|dict(sub="exited")]]:
            self.engine.units=units
            if units is None:
                for tag, hint in [("de","Keine systemd-Daten"),("en","No systemd data"),("ru","Нет данных systemd")]:
                    seen=self.owner.node("services",{"refresh":True},**{"X-Arivo-Language":tag})
                    self.assertIn(hint,seen["warning"])
                    self.assertFalse(seen["sources"]["systemd"]["complete"])
                    self.assertTrue(seen["sources"]["docker"]["complete"])
                    self.assertEqual(self.engine.restarts,0)
            row=self.check_rule(row)
            self.assertEqual(self.engine.restarts,0)
        self.assertEqual(len([v for v in self.panel("inbox")["items"] if
            v.get("kind")=="alert" and "Guard" in v["title"] and "No reading" in v["title"]]),1)
        self.engine.units=[service|dict(active="failed",sub="failed")]
        row=self.check_rule(row)
        self.assertEqual(row["last"]["status"],"done")
        self.check_rule(row)
        self.assertEqual(self.engine.restarts,1)

    def test_unconfirmed_automatic_restart_never_rearms_without_recovery(self):
        previous=self.engine.response
        def respond(msg):
            if msg["op"]=="auto_restart":
                self.engine.restarts+=1
                return DROP_REPLY
            return previous(msg)
        self.engine.response=respond
        row=self.check_rule(self.restart())
        self.assertEqual(row["last"]["status"],"unknown")
        self.assertIn("Check server state",row["last"]["message"])
        original=row["last"]["at"]
        for tag,hint in [("de","Keine Bestätigung"),("en","No confirmation"),("ru","Сверьте")]:
            remote=self.owner.send("panel/trigger-list",{"node":"local"},**{"X-Arivo-Language":tag})["items"][0]
            self.assertEqual(remote["last"]["at"],original)
            self.assertEqual(remote["last"]["labels"]["message"]["key"],"server.trigger.uncertain")
            self.assertIn(hint,remote["last"]["message"])
            self.assertEqual(remote["generation"],row["generation"])
            self.assertEqual(self.engine.restarts,1)
        self.check_rule(row)
        self.assertEqual(self.engine.restarts,1)
        with sqlite3.connect(self.db) as con:
            events=con.execute("SELECT outcome,message FROM events WHERE kind='alert' AND message LIKE '%Worker%'").fetchall()
        self.assertEqual([x[0] for x in events],["unknown"])
        self.assertIn("Check server state",events[0][1])

    def test_failed_action_notifies_once_and_latches_until_recovery(self):
        self.engine.failing=True
        row=self.check_rule(self.restart())
        self.assertEqual(row["last"]["status"],"failed")
        for _ in range(3):
            row=self.check_rule(row)
        self.assertEqual(self.engine.restarts,1)
        alerts=[x for x in self.panel("inbox")["items"] if x.get("kind")=="alert" and "fixture refused" in x["title"]]
        self.assertEqual(len(alerts),1)
        self.engine.online=True
        self.engine.failing=False
        row=self.check_rule(row)
        self.engine.online=False
        self.check_rule(row)
        self.assertEqual(self.engine.restarts,1)

    def test_active_signal_does_not_duplicate_a_pending_confirmation(self):
        row=self.check_rule(self.restart(ask=True))
        pending=row["pending"]
        self.assertTrue(pending)
        self.assertEqual(self.check_rule(row)["pending"],pending)
        self.assertTrue(any(r.get("operation_id")==pending and r["can_decide"]
                            for r in self.panel("inbox")["items"]))
        self.assertEqual(self.engine.restarts,0)
        self.panel("decision",id=pending,approve=True)
        self.assertEqual(self.engine.restarts,1)
        self.panel("decision",400,id=pending,approve=True)
        self.assertEqual(self.panel("trigger-list",node="local")["items"][0]["last"]["status"],"done")

    def test_pause_cancels_the_inbox_ticket(self):
        row=self.check_rule(self.restart(ask=True))
        self.panel("trigger-pause",id=row["id"],node="local",generation=row["generation"],paused=True)
        self.panel("decision",400,id=row["pending"],approve=True)
        self.assertEqual(self.engine.restarts,0)
        self.assertFalse(any(i.get("operation_id")==row["pending"] and i["can_decide"]
                             for i in self.panel("inbox")["items"]))

    def test_signal_recovery_withdraws_pending_approval(self):
        row=self.check_rule(self.restart(ask=True))
        self.engine.online=True
        updated=self.check_rule(row)
        self.assertIsNone(updated["pending"])
        self.assertEqual(updated["last"]["status"],"expired")
        self.panel("decision",400,id=row["pending"],approve=True)
        self.assertEqual(self.engine.restarts,0)

    def test_scheduled_permission_rechecked_even_after_owner_authorization(self):
        key,token=self.issue(["services","triggers"],["read","change"])
        self.engine.online=False
        spec=dict(name="Delegated restart",signal="service",action="restart",service="docker:fixture",
                  delay=0,ask=True,dry_run=False)
        request=self.api(token,"trigger-save",202,**operation(node="local",rule=spec,confirm=True))
        self.panel("decision",id=request["operation_id"],approve=True)
        row=self.check_rule(self.panel("trigger-list",node="local")["items"][0])
        self.assertIsNotNone(row["pending"])
        self.panel("api-keys",action="revoke",id=key)
        self.panel("decision",400,id=row["pending"],approve=True)
        self.assertEqual(self.engine.restarts,0)

    def test_recovery_before_approval_prevents_stale_restart(self):
        row=self.check_rule(self.restart(ask=True))
        self.engine.online=True
        self.panel("decision",400,id=row["pending"],approve=True)
        self.assertEqual(self.engine.restarts,0)

    def test_revoked_service_grant_disables_automation(self):
        row=self.restart()
        self.owner.node("service-config",operation(id="docker:fixture",manage=False))
        row=self.check_rule(row)
        self.assertEqual(row["last"]["status"],"revoked")
        self.assertTrue(row["paused"])
        self.assertEqual(self.engine.restarts,0)

    def test_managed_service_never_restartable_by_rule(self):
        self.panel("trigger-save",400,rule=dict(name="Forbidden",signal="service",service="docker:shop",
                                    action="restart",dry_run=False),node="local",confirm=True)
        run=self.check_rule(self.restart())
        self.assertEqual(run["last"]["status"],"done")
        self.assertEqual(self.engine.restarts,1)

    def block_final_write(self,key):
        self.assertIn(key,("application-wave","care-plan"))
        with sqlite3.connect(self.db) as con:
            con.execute(f"""CREATE TRIGGER paused_write BEFORE UPDATE ON kv WHEN OLD.k='{key}'
                AND json_extract(OLD.v,'$.state') IN ('running','stopping')
                AND json_extract(NEW.v,'$.state') NOT IN ('running','stopping')
                BEGIN SELECT RAISE(FAIL,'temporarily unavailable'); END""")

    def allow_final_write(self):
        with sqlite3.connect(self.db) as con:
            con.execute("DROP TRIGGER IF EXISTS paused_write")

    def test_completed_work_survives_failed_final_write_without_replaying_the_package_operation(self):
        applied=threading.Event()
        respond=self.engine.response
        def fail_final(msg):
            result=respond(msg)
            if msg.get("action")=="package-upgrade":
                self.block_final_write("care-plan")
                applied.set()
            return result
        self.engine.response=fail_final
        self.engine.verified=True
        server=dict(node="local",packages=["tree:amd64"],apps=["shop:prod"])
        draft=self.panel("care-plan",servers=[server],min_free_mib=1)
        self.panel("care-start",id=draft["id"],confirm=True,impact=True,**draft["spec"])
        try:
            self.assertTrue(applied.wait(20))
            time.sleep(.35)
            current=self.panel("care-status")["plan"]
            self.assertEqual(current["state"],"running")
            self.panel("care-stop",id=current["id"],cycle=current["cycle"],confirm=True)
            self.assertEqual(self.panel("care-status")["plan"]["state"],"stopping")
        finally:
            self.allow_final_write()
        settled=self.wait_plan("paused")
        self.assertEqual(settled["steps"][1]["state"],"done")
        self.assertEqual(self.engine.actions,["package-upgrade"])
        self.panel("care-resume",id=draft["id"],cycle=settled["cycle"],confirm=True,impact=True)
        self.wait_plan("done")
        self.assertEqual(self.engine.actions,["package-upgrade","deploy","check_instance"])

    def test_template_queues_keep_the_reviewed_digest_and_ignore_discovery(self):
        with sqlite3.connect(self.db) as con:
            row = json.loads(con.execute("SELECT v FROM kv WHERE k='instance:shop:prod'").fetchone()[0])
            row["config"].update(template="it-tools", source="templates/it-tools/compose.yaml",
                                 image_tag="1.2.3", port=80, service="app")
            con.execute("UPDATE kv SET v=? WHERE k='instance:shop:prod'", (json.dumps(row),))
        target = dict(id="shop:prod", node="local")
        status = dict(pin="2"*64, offer="1.2.4", unknown=False, major=False)
        respond = self.engine.response
        def template(msg):
            if msg["op"] != "recipe_update":
                return respond(msg)
            req = msg["request"]
            if req.get("approval") or req.get("image_tag"):
                self.engine.actions.append("unexpected template update")
                raise ValueError("unapproved update")
            ref = "corentinth/it-tools:1.2.3"
            service = {"service":"app","from":ref,"to":ref,"change":"digest",
                       "current_digest":"sha256:"+"1"*64,"next_digest":"sha256:"+status["pin"],
                       "was":[], "needs":[]}
            return dict(id=target["id"], template="it-tools", release=self.engine.release, current="1", next="1",
                        changed=True, added=[], generated=[], volumes_before=[], volumes_after=[],
                        services=[service], template_images={"enabled":True}, blocked=[], legacy=False,
                        major=status["major"], unknown_version=status["unknown"], selection_only=False,
                        tag_offers={"tag":status["offer"]}, basis=status["pin"], care_basis="care-"+status["pin"])
        self.engine.response = template
        batch = dict(targets=[target], start=int(time.time())+600)
        maintenance = dict(servers=[dict(node="local",apps=[target["id"]],backups=[target["id"]])],
                           min_free_mib=1, start=batch["start"])
        review = self.panel("app-update-plan", **batch)
        batch.update(created=review["created"], end=review["end"])
        care = self.panel("care-plan", **maintenance)
        self.assertFalse(care["blocked"])
        for preview in [review, care]:
            self.assertIn("corentinth/it-tools:1.2.3", json.dumps(preview))
            self.assertIn("sha256:"+status["pin"], json.dumps(preview))
            self.assertNotIn(status["offer"], json.dumps(preview))
            self.assertNotIn("not-in-reports", json.dumps(preview))
        status["offer"] = "1.2.5"
        self.assertEqual(self.panel("app-update-plan", **batch)["id"], review["id"])
        self.assertEqual(self.panel("care-plan", **care["spec"])["id"], care["id"])
        zones = ["maintenance", "servers", "applications", "backups", "app-updates"]
        _, token = self.issue(zones, ["read", "change", "install"])
        _, no_review = self.issue(["app-updates"], ["install"])
        start = operation(**batch, id=review["id"], confirm=True)
        self.api(no_review, "app-update-start", 403, **start)
        pending = [
            self.api(token, "app-update-start", 202, **start),
            self.mcp(token, "care-start", **operation(**care["spec"], id=care["id"], confirm=True, impact=True))
        ]
        status["pin"] = "3"*64
        for request in pending:
            self.assertEqual(request["state"], "pending")
            self.assertIn("sha256:" + "2"*64, json.dumps(request["summary"]))
            self.assertNotIn("not-in-reports", json.dumps(request))
            self.panel("decision", 400, id=request["operation_id"], approve=True)
        stale = self.panel("app-update-start", 400, **batch, id=review["id"], confirm=True)
        self.assertEqual(stale["presentation"]["key"], "server.automation.order_changed")
        stale = self.panel("care-start", 400, **care["spec"], id=care["id"], confirm=True, impact=True)
        self.assertEqual(stale["presentation"]["key"], "server.automation.actions_changed")
        for key in ["unknown", "major"]:
            status[key] = True
            self.panel("app-update-plan", 400, **batch)
            self.assertTrue(self.panel("care-plan", **maintenance)["blocked"])
            status[key] = False
        self.assertEqual(self.engine.actions, [])

    def test_wave_confirmation_uses_v1_warning_and_order_with_or_without_a_caption(self):
        self.engine.verified=True
        respond=self.engine.response
        label={}
        source="Проверьте изменения коммита и отсутствие миграций данных."
        def legacy(msg):
            result=respond(msg)
            if msg.get("op")=="application_update":
                result=dict(result,warning=source,**label)
            return result
        self.engine.response=legacy
        now=int(time.time())
        body=dict(targets=[dict(node="local",id="shop:prod")],start=now+300,end=now+1200)
        old=self.panel("app-update-plan",**body)
        self.assertNotIn("labels",old["steps"][0])
        body["created"]=old["created"]
        label["warning_key"]="server.wave.images"
        mismatched=self.panel("app-update-plan",**body)
        self.assertEqual(mismatched["id"],old["id"])
        self.assertNotIn("labels",mismatched["steps"][0])
        label["warning_key"]="server.wave.commit"
        for tag,part in [("de","Änderungen des Commits"),("ru","Проверьте изменения"),("en","Review the commit")]:
            review=self.owner.send("panel/app-update-plan",body,**{"X-Arivo-Language":tag})
            self.assertEqual(review["id"],old["id"])
            self.assertEqual(review["steps"][0]["warning"],source)
            self.assertIn(part,review["steps"][0]["display"]["warning"])
        body.update(id=old["id"],confirm=True)
        refused=self.panel("app-update-start",400,**body)
        self.assertEqual(refused["presentation"]["key"],"server.automation.review")
        plan=self.panel("app-update-start",reviewed=True,**body)
        self.assertEqual(plan["id"],old["id"])
        self.assertEqual(plan["steps"][0]["warning"],source)
        self.assertEqual(self.panel("app-update-status")["plan"]["generation"],plan["generation"])
        self.assertEqual(self.engine.actions,[])

    def test_wave_retries_failed_status_across_a_pause_then_verifies_the_same_release(self):
        self.engine.verified=True
        checked=threading.Event()
        respond=self.engine.response
        def fail_check(msg):
            result=respond(msg)
            if msg.get("op")=="check_instance" and not checked.is_set():
                self.block_final_write("application-wave")
                checked.set()
                raise ValueError("controlled health check failure")
            return result
        self.engine.response=fail_check
        targets=[dict(node="local",id="shop:prod")]
        review=self.panel("app-update-plan",targets=targets)
        self.panel("app-update-start",id=review["id"],targets=targets,created=review["created"],
                   start=review["start"],end=review["end"],confirm=True,reviewed=True)
        def until(state):
            deadline=time.monotonic()+15
            while time.monotonic()<deadline:
                current=self.panel("app-update-status")["plan"]
                if current["state"]==state:return current
                time.sleep(.08)
            self.fail((state,current["state"]))
        try:
            self.assertTrue(checked.wait(20))
            time.sleep(.35)
            current=until("running")
            self.panel("app-update-stop",id=current["id"],intent="pause",generation=current["generation"],confirm=True)
            until("stopping")
        finally:
            self.allow_final_write()
        settled=until("paused")
        self.assertEqual(settled["steps"][0]["state"],"failed")
        self.assertEqual(settled["steps"][0]["after"],self.engine.release)
        self.panel("app-update-resume",id=review["id"],generation=settled["generation"],confirm=True)
        completed=until("done")
        self.assertEqual(completed["steps"][0]["labels"]["message"]["key"],"server.wave.verified")
        self.assertEqual(self.engine.actions,["deploy","check_instance","check_instance"])
        # Completion is persisted before writing to the journal.
        deadline=time.monotonic()+5
        while time.monotonic()<deadline:
            with sqlite3.connect(self.db) as con:
                row=con.execute("""SELECT e.message,t.meta FROM events e JOIN event_text t ON e.id=t.event_id
                    WHERE e.kind='update' AND e.actor='batch' AND e.target='local'
                    AND e.outcome='done' ORDER BY e.id DESC LIMIT 1""").fetchone()
            if row:
                break
            time.sleep(.05)
        self.assertTrue(row)
        self.assertIn("shop:prod",row[0])
        meta=json.loads(row[1])
        self.assertEqual(meta["destination"],"updates")
        self.assertEqual(meta["presentation"]["key"],"server.wave.step")
        self.assertEqual(meta["presentation"]["args"]["notice"]["key"],"server.wave.verified")

    def test_wave_lost_deploy_result_requires_reconciliation_before_a_new_plan(self):
        self.engine.verified=True
        respond=self.engine.response
        def lose_reply(msg):
            result=respond(msg)
            if msg.get("op")=="deploy":
                raise ValueError("controlled unconfirmed result")
            return result
        self.engine.response=lose_reply
        targets=[dict(node="local",id="shop:prod")]
        review=self.panel("app-update-plan",targets=targets)
        self.panel("app-update-start",id=review["id"],targets=targets,created=review["created"],
                   start=review["start"],end=review["end"],confirm=True,reviewed=True)
        for _ in range(150):
            state=self.panel("app-update-status")["plan"]
            if state["state"]=="paused":break
            time.sleep(.1)
        self.assertEqual(state["state"],"paused")
        self.assertTrue(state["steps"][0]["unconfirmed"])
        self.assertEqual(state["steps"][0]["state"],"unknown")
        self.assertEqual(state["steps"][0]["labels"]["message"]["key"],"server.wave.unconfirmed")
        self.panel("app-update-resume",400,id=state["id"],generation=state["generation"],confirm=True)
        cancelled=self.panel("app-update-stop",id=state["id"],generation=state["generation"],intent="cancel",confirm=True)
        self.assertEqual(cancelled["state"],"cancelled")
        self.assertEqual(self.engine.actions,["deploy"])

    def test_incomplete_restore_receipt_stops_maintenance_without_recapturing(self):
        responder = self.engine.response
        self.engine.index_pending = True
        def partial(msg):
            reply = responder(msg)
            if msg.get("action") == "backup-verify":
                reply["result"]["data_verified"] = False
            return reply
        self.engine.response = partial
        server = dict(node="local", backups=["shop:prod"], packages=["tree:amd64"])
        draft = self.panel("care-plan", servers=[server], min_free_mib=1)
        self.assertFalse(draft["blocked"])
        self.panel("care-start", id=draft["id"], confirm=True, impact=True, **draft["spec"])
        paused = self.wait_plan("paused")
        for attempt in range(2):
            step = next(s for s in paused["steps"] if s["kind"] == "verify")
            self.assertEqual(step["recovery"], "unknown")
            self.assertFalse(step["applied"])
            self.assertEqual(self.engine.actions, ["backup-create", "backup-verify"])
            if not attempt:
                self.panel("care-resume", id=draft["id"], cycle=paused["cycle"], confirm=True, impact=True)
                paused = self.wait_plan("paused")

    def test_ordered_copies_verification_packages_and_application(self):
        server=dict(node="local",services=["docker:fixture"],backups=["shop:prod"],
                    packages=["tree:amd64"],apps=["shop:prod"])
        preview=self.panel("care-plan",servers=[server],min_free_mib=1)
        self.assertFalse(preview["blocked"])
        self.assertNotIn("not-in-reports",json.dumps(preview))
        self.assertNotIn("private-value",json.dumps(preview))
        self.assertTrue(preview["risk"])
        self.assertEqual(self.engine.actions,[])
        params=preview["spec"]|dict(id=preview["id"],confirm=True)
        self.panel("care-start",400,**params)
        self.engine.version="2"
        self.panel("care-start",400,**params,impact=True)
        self.engine.version="1"
        self.assertEqual(self.engine.actions,[])
        self.panel("care-start",**params,impact=True)
        done=self.wait_plan("done")
        self.assertEqual(self.engine.actions,["backup-create","backup-verify","package-upgrade","deploy","check_instance"])
        self.assertTrue(all(i["state"]=="done" for i in done["steps"]))
        self.assertNotIn("not-in-reports",json.dumps(done))

    def test_occupied_write_slot_allows_fresh_attempt_only_after_explicit_resume(self):
        # Hold a different local write after the last package preflight. The
        # operation must fail before contacting the installer, not because of
        # any particular error message returned by the fake installer.
        from concurrent.futures import ThreadPoolExecutor
        server=dict(node="local",packages=["tree:amd64"])
        checking,proceed,occupied,release=(threading.Event() for _ in range(4))
        respond=self.engine.response
        sent=[]
        def delayed(msg):
            action=msg.get("action")
            if action=="package-refresh":
                occupied.set()
                if not release.wait(25):
                    raise ValueError("fixture refresh timeout")
                return dict(refreshed=int(time.time()))
            if action=="package-upgrade-plan" and not checking.is_set():
                with sqlite3.connect(self.db) as con:
                    active=con.execute("SELECT v FROM kv WHERE k='care-plan'").fetchone()
                if active and json.loads(active[0])["state"]=="running":
                    checking.set()
                    if not proceed.wait(25):
                        raise ValueError("fixture plan timeout")
            if action=="package-upgrade":
                sent.append(msg["data"]["request_id"])
            return respond(msg)
        self.engine.response=delayed
        draft=self.panel("care-plan",servers=[server],min_free_mib=1)
        self.panel("care-start",id=draft["id"],confirm=True,impact=True,**draft["spec"])
        with ThreadPoolExecutor(max_workers=1) as pool:
            try:
                self.assertTrue(checking.wait(20))
                held=pool.submit(self.owner.node,"package-refresh",operation())
                self.assertTrue(occupied.wait(15))
                proceed.set()
                paused=self.wait_plan("paused")
                self.assertEqual(paused["steps"][1]["recovery"],"not_started")
                self.assertEqual(self.engine.actions,[])
                with sqlite3.connect(self.db) as con:
                    rejected=[key for key,body in con.execute("SELECT id,result FROM operations WHERE result IS NOT NULL")
                              if json.loads(body).get("before_send")]
                self.assertEqual(len(rejected),1)
            finally:
                proceed.set()
                release.set()
            held.result(timeout=15)
        self.panel("care-resume",id=draft["id"],cycle=paused["cycle"],confirm=True,impact=True)
        self.wait_plan("done")
        self.assertEqual(self.engine.actions,["package-upgrade"])
        self.assertNotEqual(sent[0],rejected[0])

    def test_remote_backup_and_automatic_restart_keep_unconfirmed_state_over_mtls(self):
        import socket
        from agent_scenarios import agent, join
        remote,sock=self.executor("uncertain.sock")
        remote.features.extend(["backups","apps"])
        original=remote.response
        def respond(msg):
            if msg["op"]=="auto_restart":
                remote.restarts+=1
                return DROP_REPLY
            if msg["op"]=="backup":
                result=original(msg)
                if msg["action"]=="backup-status":
                    return dict(result,backup_window=True)
                return DROP_REPLY
            return original(msg)
        remote.response=respond
        with socket.socket() as available:
            available.bind(("127.0.0.1",0))
            address=f"127.0.0.1:{available.getsockname()[1]}"
        invite=self.panel("invite",name="unconfirmed",address=address,local=True,control=True,updates=False)
        join(self.home,invite["code"],"--control")
        with agent(self.home,"--broker",sock):
            for _ in range(150):
                peer=next((v for v in self.panel("nodes") if v["id"]!="local" and v["online"] and v["snapshot"]["ts"]),None)
                if peer:
                    break
                time.sleep(.1)
            self.assertTrue(peer)
            node=peer["id"]
            prefix="nodes/"+node+"/"
            with sqlite3.connect(self.db) as source, sqlite3.connect(self.home/"arivo.sqlite") as db:
                row=source.execute("SELECT k,v FROM kv WHERE k='instance:shop:prod'").fetchone()
                db.execute("INSERT INTO kv(k,v) VALUES(?,?)",row)
            self.owner.send(prefix+"services",{"refresh":True})
            self.owner.send(prefix+"service-config",operation(id="docker:fixture",manage=True,monitor=True))
            remote.online=False
            rule=dict(name="Remote",signal="service",service="docker:fixture",action="restart",
                      delay=0,cooldown=1,dry_run=False,ask=False)
            saved=self.panel("trigger-save",rule=rule,node=node,confirm=True)
            for _ in range(2):
                saved=self.panel("trigger-check",id=saved["id"],node=node,generation=saved["generation"])
                self.assertEqual(saved["last"]["status"],"unknown",saved)
            self.assertEqual(remote.restarts,1)
            job=dict(title="Remote copy",action="backup",instance="shop:prod",targets=[node],
                     cron="0 3 * * *",zone="UTC",notify=True,window_minutes=7,
                     backup=dict(destination=remote.destination,running=True,
                                 release=remote.release,lineage=remote.release))
            saved=self.panel("job-save",job=job)
            self.panel("job-run",id=saved["id"],revision=saved["revision"])
            for _ in range(150):
                current=self.panel("jobs")["jobs"][0]
                if not current["running"]:
                    break
                time.sleep(.1)
            self.assertEqual(current["last"]["state"],"unknown",current)
            target = current["last"]["targets"][0]
            self.assertIn("check the latest snapshot", target["message"])
            self.assertEqual(target["presentation"], {"key": "server.schedule.unknown", "args": {}})
            for tag, term in [("ru", "сверьте последний снимок"), ("de", "letzten Snapshot")]:
                viewed = self.owner.send("panel/jobs", **{"X-Arivo-Language": tag})["jobs"][0]
                self.assertEqual(viewed["last"]["state"], "unknown")
                self.assertEqual(viewed["last"]["targets"][0]["presentation"], target["presentation"])
                self.assertIn(term, viewed["last"]["targets"][0]["message"])
                self.assertEqual(viewed["next"], current["next"])
                self.assertEqual(viewed["backup"], current["backup"])
            self.assertEqual(remote.actions,["backup-create"])
            with sqlite3.connect(self.home/"arivo.sqlite") as db:
                row=db.execute("SELECT outcome FROM events WHERE kind='backup' ORDER BY id DESC LIMIT 1").fetchone()
                self.assertEqual(row,("unknown",))
            with sqlite3.connect(self.db) as db:
                for kind in ["schedule","alert"]:
                    row=db.execute("SELECT outcome FROM events WHERE kind=? AND message LIKE 'Remote%' ORDER BY id DESC LIMIT 1",(kind,)).fetchone()
                    self.assertEqual(row,("unknown",))

    def test_sent_delegated_deploy_loses_reply_without_repeating_the_request(self):
        from concurrent.futures import ThreadPoolExecutor
        import socket
        from agent_scenarios import agent, join
        remote, sock = self.executor("decision.sock")
        remote.features.append("apps")
        with socket.socket() as available:
            available.bind(("127.0.0.1",0))
            address=f"127.0.0.1:{available.getsockname()[1]}"
        invite=self.panel("invite",name="workbench",address=address,local=True,control=True,updates=False)
        join(self.home,invite["code"],"--control")
        started,release=threading.Event(),threading.Event()
        previous=remote.response
        sent=[]
        def intercept(msg):
            if msg["op"]=="preview":
                return dict(deployment_review={"Образ":"demo:stable"},changes=[],service="demo")
            if msg["op"]=="deploy":
                sent.append(msg["config"]["project"])
                started.set()
                if not release.wait(25):
                    raise ValueError("fixture wait exceeded")
                return DROP_REPLY
            return previous(msg)
        remote.response=intercept
        with ThreadPoolExecutor(max_workers=1) as pool:
            try:
                with agent(self.home,"--broker",sock):
                    for _ in range(150):
                        peer=next((v for v in self.panel("nodes") if v["id"]!="local" and v["online"] and v["snapshot"]["ts"]),None)
                        if peer: break
                        time.sleep(.1)
                    self.assertTrue(peer)
                    rights=policy(zones=["applications"],rights=["read","install"],mode="ask",
                                  targets=[dict(node=peer["id"])])
                    key=self.panel("api-keys",action="create",name="worker",policy=rights)["token"]
                    path="control/nodes/"+peer["id"]+"/deploy"
                    data=operation(config=dict(project="worker",instance="prod",method="docker",
                                   source="demo:stable",env={"TOKEN":"not-in-receipt"}))
                    proposal=machine(self.owner,key,path,data,202)
                    identifier=proposal["operation_id"]
                    decision=dict(id=identifier,approve=True)
                    pending=pool.submit(self.owner.send,"panel/decision",decision)
                    self.assertTrue(started.wait(10))
                # The agent is now offline. Its executor already accepted the
                # only command, and no completion can reach this connection.
            finally:
                release.set()
            result=pending.result(timeout=12)
        self.assertEqual(result["state"],"unknown")
        self.assertEqual(machine(self.owner,key,"control/operations/"+identifier)["state"],"unknown")
        self.assertEqual(machine(self.owner,key,path,data)["state"],"unknown")
        self.panel("decision",400,**decision)
        inbox=self.panel("inbox")
        row=next(i for i in inbox["items"] if i.get("operation_id")==identifier)
        self.assertEqual(row["state"],"unknown")
        self.assertFalse(row["can_decide"])
        self.assertEqual(sent,["worker"])
        with sqlite3.connect(self.db) as db:
            audit=db.execute("""SELECT outcome,message,event_text.meta
                FROM events JOIN event_text ON event_text.event_id=events.id
                WHERE kind='operation' ORDER BY events.id DESC LIMIT 1""").fetchone()
            saved=db.execute("SELECT v FROM kv WHERE k=?",("receipt:"+identifier,)).fetchone()[0]
        self.assertEqual(audit[0],"unknown")
        self.assertIn("Check the result",audit[1])
        self.assertEqual(json.loads(audit[2])["presentation"]["key"],"server.receipt.unknown")
        self.assertNotIn("not-in-receipt",audit[2])
        for tag, hint in [("en","Do not send"),("ru","Не отправляйте"),("de","nicht erneut")]:
            observed=machine(self.owner,key,"control/operations/"+identifier,**{"X-Arivo-Language":tag})
            self.assertEqual(observed["state"],"unknown")
            self.assertIn(hint,observed["result"]["error"])
            self.assertEqual(observed["operation_id"],identifier)
            self.assertEqual(sent,["worker"])
        self.assertNotIn("not-in-receipt",saved+json.dumps(row))

    def test_unconfirmed_restart_is_distinct_from_an_explicit_executor_error(self):
        original=self.engine.response
        def uncertain(msg):
            if msg["op"]=="auto_restart":
                self.engine.restarts+=1
                return DROP_REPLY
            if msg["op"]=="preview":
                return dict(deployment_review={"Образ":"demo:stable"},changes=[],service="demo")
            if msg["op"]=="deploy":
                raise ValueError("explicit refusal")
            return original(msg)
        self.engine.response=uncertain
        row=self.check_rule(self.restart(ask=True))
        decision=self.panel("decision",id=row["pending"],approve=True)
        self.assertEqual(decision["state"],"unknown")
        current=self.panel("trigger-list",node="local")["items"][0]
        self.assertEqual(current["last"]["status"],"unknown")
        self.assertIn("Check server state",current["last"]["message"])
        self.assertNotIn("action failed",current["last"]["message"])
        self.check_rule(current)
        self.panel("decision",400,id=row["pending"],approve=True)
        self.assertEqual(self.engine.restarts,1)
        rights=policy(zones=["applications"],rights=["read","install"],mode="ask")
        key=self.panel("api-keys",action="create",name="denied",policy=rights)["token"]
        path="control/nodes/local/deploy"
        data=operation(config=dict(project="trial",instance="prod",method="docker",source="demo:stable"))
        proposal=machine(self.owner,key,path,data,202)
        self.panel("decision",400,id=proposal["operation_id"],approve=True)
        self.assertEqual(machine(self.owner,key,path,data)["state"],"failed")

    def test_unknown_broker_outcome_never_reissues_a_write(self):
        server=dict(node="local",packages=["tree:amd64"])
        respond=self.engine.response
        attempted=[]
        def uncertain(msg):
            if msg.get("action")=="package-upgrade":
                attempted.append(msg["data"]["request_id"])
                raise ValueError("Команда не начиналась")
            return respond(msg)
        self.engine.response=uncertain
        draft=self.panel("care-plan",servers=[server],min_free_mib=1)
        self.panel("care-start",id=draft["id"],confirm=True,impact=True,**draft["spec"])
        paused=self.wait_plan("paused")
        self.assertEqual(paused["steps"][1]["recovery"],"unknown")
        for tag, marker in [("en","will not repeat"),("ru","Команду не повторяем"),("de","wiederholt den Befehl nicht")]:
            view=self.owner.send("panel/care-status", **{"X-Arivo-Language":tag})["plan"]
            self.assertIn(marker,view["steps"][1]["message"])
            self.assertEqual(view["steps"][1]["recovery"],"unknown")
            self.assertEqual(view["cycle"],paused["cycle"])
            self.assertNotIn("dispatch",view["steps"][1])
        self.assertEqual(len(attempted),1)
        # Even if the node no longer has the record, a resume may only query
        # the previous request, not send it again with either UUID.
        with sqlite3.connect(self.db) as con:
            con.execute("DELETE FROM operations WHERE id=?",(attempted[0],))
        self.panel("care-resume",id=draft["id"],cycle=paused["cycle"],confirm=True,impact=True)
        again=self.wait_plan("paused")
        self.assertEqual(again["steps"][1]["recovery"],"unknown")
        with sqlite3.connect(self.db) as con:
            stored=json.loads(con.execute("SELECT v FROM kv WHERE k='care-plan'").fetchone()[0])
        self.assertEqual(stored["steps"][1]["dispatch"][1]["request_id"],attempted[0])
        self.assertEqual(len(attempted),1)

    def test_lost_agent_acknowledgement_is_recovered_by_receipt_only(self):
        import socket
        from agent_scenarios import agent, join
        remote,sock=self.executor("receipt.sock")
        with socket.socket() as available:
            available.bind(("127.0.0.1",0))
            address=f"127.0.0.1:{available.getsockname()[1]}"
        invite=self.panel("invite",name="receipt",address=address,local=True,control=True,updates=False)
        join(self.home,invite["code"],"--control")
        with agent(self.home,"--broker",sock):
            for _ in range(150):
                peer=next((v for v in self.panel("nodes") if v["id"]!="local" and v["online"] and v["snapshot"]["ts"]),None)
                if peer:
                    break
                time.sleep(.1)
            self.assertTrue(peer)
            server=dict(node=peer["id"],services=["docker:fixture"],packages=["tree:amd64"])
            draft=self.panel("care-plan",servers=[server],min_free_mib=1)
            snapshots=[]
            respond=remote.response
            def capture(msg):
                if msg.get("action")=="package-upgrade":
                    with sqlite3.connect(self.db) as con:
                        running=json.loads(con.execute("SELECT v FROM kv WHERE k='care-plan'").fetchone()[0])
                    snapshots.append(running["steps"][1]["dispatch"])
                return respond(msg)
            remote.response=capture
            remote.stop_after_upgrade=True
            self.panel("care-start",id=draft["id"],confirm=True,impact=True,**draft["spec"])
            paused=self.wait_plan("paused")
            self.assertEqual(paused["steps"][1]["recovery"],"applied")
            self.assertEqual(len(snapshots),1)
            self.owner.send('nodes/'+peer['id']+'/care-receipt',dict(action=snapshots[0][0],payload=snapshots[0][1]),400)
            remote.online=True
            # Roll only the hub checkpoint back to immediately before the
            # agent reply. The actual signed-in agent still holds its receipt.
            for matching in [False,True]:
                op,payload=snapshots[0]
                if not matching:
                    payload=payload|dict(transaction="mismatched")
                with sqlite3.connect(self.db) as con:
                    saved=json.loads(con.execute("SELECT v FROM kv WHERE k='care-plan'").fetchone()[0])
                    saved["steps"][1].update(receipt=None,dispatch=[op,payload])
                    con.execute("UPDATE kv SET v=? WHERE k='care-plan'",(json.dumps(saved),))
                self.panel("care-resume",id=draft["id"],cycle=paused["cycle"],confirm=True,impact=True)
                paused=self.wait_plan("done" if matching else "paused")
                if not matching:
                    self.assertEqual(paused["steps"][1]["recovery"],"unknown")
                self.assertEqual(remote.actions,["package-upgrade"])
                for tag in ("ru","de","en"):
                    view=self.owner.send("panel/care-status",**{"X-Arivo-Language":tag})["plan"]
                    self.assertEqual(view["cycle"],paused["cycle"])
                    self.assertEqual(view["steps"][1]["recovery"],paused["steps"][1]["recovery"])
                    self.assertEqual(view["steps"][1]["applied"],matching)
                    self.assertEqual(remote.actions,["package-upgrade"])
            self.assertTrue(paused["steps"][1]["applied"])
            self.assertEqual(len(snapshots),1)

    def test_stale_pause_confirmation_never_cancels_after_failed_postcheck(self):
        server=dict(node="local",services=["docker:fixture"],packages=["tree:amd64"])
        _,token=self.issue(["maintenance","servers","services","components","os-updates"],["read","change"])
        plan=self.api(token,"care-plan",servers=[server],min_free_mib=1)
        self.assertFalse(plan["blocked"])
        entered,release=threading.Event(),threading.Event()
        respond=self.engine.response
        def delayed(msg):
            if msg.get("op")=="packages" and msg.get("action")=="package-upgrade":
                entered.set()
                if not release.wait(25):
                    raise ValueError("fixture timed out")
            return respond(msg)
        self.engine.response=delayed
        self.engine.stop_after_upgrade=True
        try:
            start=self.api(token,"care-start",202,**operation(**plan["spec"],id=plan["id"],confirm=True,impact=True))
            self.panel("decision",id=start["operation_id"],approve=True)
            self.assertTrue(entered.wait(15))
            running=self.panel("care-status")["plan"]
            self.assertEqual(running["state"],"running")
            pause=dict(id=running["id"],cycle=running["cycle"],confirm=True)
            pending=self.api(token,"care-stop",202,**operation(**pause))
            self.assertEqual(pending["summary"]["Действие"],"Приостановить обслуживание")
        finally:
            release.set()
        paused=self.wait_plan("paused")
        self.assertTrue(paused["steps"][1]["applied"])
        self.panel("care-stop",400,**pause)
        self.api(token,"care-stop",400,**operation(**pause))
        self.panel("decision",400,id=pending["operation_id"],approve=True)
        self.assertGreater(paused["cycle"],running["cycle"])
        self.assertEqual(self.panel("care-status")["plan"]["state"],"paused")
        self.engine.online=True
        self.panel("care-resume",id=plan["id"],cycle=paused["cycle"],confirm=True,impact=True)
        self.wait_plan("done")
        self.assertEqual(self.engine.actions,["package-upgrade"])

    def test_first_host_postcheck_pauses_before_second_and_resume_never_reapplies(self):
        import socket
        from agent_scenarios import agent, join
        remote,sock=self.executor("remote.sock")
        with socket.socket() as available:
            available.bind(("127.0.0.1",0))
            address=f"127.0.0.1:{available.getsockname()[1]}"
        invite=self.panel("invite",name="edge",address=address,local=True,control=True,updates=False)
        join(self.home,invite["code"],"--control")
        with agent(self.home,"--broker",sock):
            for _ in range(150):
                peer=next((v for v in self.panel("nodes") if v["id"]!="local" and v["online"] and v["snapshot"]["ts"]),None)
                if peer:
                    break
                time.sleep(.1)
            self.assertTrue(peer)
            server=dict(node="local",services=["docker:fixture"],packages=["tree:amd64"])
            servers=[server,server|dict(node=peer["id"])]
            draft=self.panel("care-plan",servers=servers,min_free_mib=1)
            self.assertFalse(draft["blocked"])
            self.engine.stop_after_upgrade=True
            self.panel("care-start",id=draft["id"],confirm=True,impact=True,**draft["spec"])
            paused=self.wait_plan("paused")
            self.assertIn("docker:fixture",paused["message"])
            self.assertEqual(self.engine.actions,["package-upgrade"])
            self.assertFalse(remote.actions)
            self.assertTrue(paused["steps"][1]["applied"])
            self.assertEqual(paused["steps"][2]["state"],"waiting")
            self.engine.online=True
            self.panel("care-resume",id=draft["id"],cycle=paused["cycle"],confirm=True,impact=True)
            self.wait_plan("done")
            self.assertEqual(remote.actions,["package-upgrade"])
            self.assertEqual(self.engine.actions,["package-upgrade"])

if __name__=="__main__":
    from http_scenarios import run_scenarios
    run_scenarios()
