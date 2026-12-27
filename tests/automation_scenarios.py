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
        self.owner.enroll(code)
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
        self.panel("decision",id=pending["operation_id"],approve=True)
        row=self.api(token,"trigger-list",node="local")["items"][0]
        self.panel("api-keys",action="revoke",id=key)
        restored=execute("check",row)
        self.assertEqual(restored["last"]["status"],"revoked")
        self.assertTrue(restored["paused"])
        self.assertTrue(any("приостановлено" in e["message"] for e in self.owner.node("events",dict(kind="alert"))))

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

class FakeExecutor:
    """Only deterministic inventory and receipts. No Docker or system calls."""

    def __init__(self):
        self.restored = False
        self.online = True
        self.restarts = 0
        self.failing = False
        self.actions = []
        self.updated = False
        self.stop_after_upgrade = False
        self.installed = False
        self.backup = ""
        self.release = "a"*32
        self.verified = False
        self.version = "1"

    def response(self, msg):
        op = msg["op"]
        if op == "inventory":
            return [dict(name=name,container="a"*64,image="example:local",manage=False,
                         state="running" if up else "exited")
                    for name,up in [("fixture",self.online),("shop",True)]]
        if op == "deployment_index":
            return {}
        if op == "allow_restart":
            return True
        if op == "restart":
            self.restarts += 1
            if self.failing:
                raise ValueError("fixture refused restart")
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
                return dict(installed=True,settings=dict(kind="local",namespace="private-value"))
            self.actions.append(action)
            if action=="backup-create":
                self.backup = "b"*64
                return dict(id=msg["data"]["id"],release=self.release,snapshot=self.backup)
            self.verified = (msg["data"]["snapshot"]==self.backup)
            return dict(item=dict(id=msg["data"]["id"],snapshot=self.backup))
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
                    value=dict(data=target.response(msg))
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
        self.owner.node("service-config",operation(id="docker:fixture",restart=True,monitor=True))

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
        proposal=self.api(token,"profile-apply",202,**operation(**args))
        self.assertIn("tree",proposal["summary"]["Изменения"])
        self.assertFalse(self.engine.actions)
        self.panel("decision",id=proposal["operation_id"],approve=True)
        self.assertEqual(self.engine.actions,["package-install"])
        unchanged=self.panel("profile-review",**spec)
        self.assertEqual([r["state"] for r in unchanged["rows"]],["matched","matched"])
        self.assertEqual(len([j for j in self.panel("jobs")["jobs"] if j["instance"]=="shop:prod"]),1)

    def restart(self, ask=False):
        self.engine.online=False
        rule=dict(name="Worker",signal="service",service="docker:fixture",action="restart",
                  delay=0,cooldown=1,dry_run=False,ask=ask)
        return self.panel("trigger-save",rule=rule,node="local",confirm=True)

    def check_rule(self,r):
        return self.panel("trigger-check",node="local",id=r["id"],generation=r["generation"])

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
        self.owner.node("service-config",operation(id="docker:fixture",restart=False))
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
    unittest.main(verbosity=2)
