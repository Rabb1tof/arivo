"""Temporary SQLite installation with actual invited users and machine clients."""
import json
from pathlib import Path
import secrets
import sqlite3
import unittest
import uuid

from control_scenarios import machine, policy
from http_scenarios import serve
from http_smoke import Panel


class Identities(unittest.TestCase):
    def setUp(self):
        fixture = serve()
        self.owner, code, args = fixture.__enter__()
        self.addCleanup(fixture.__exit__, None, None, None)
        self.owner.enroll(code)
        self.db = Path(args[-1]) / "arivo.sqlite"
        self.password = secrets.token_urlsafe(24)

    def team(self, action, status=200, **args):
        return self.owner.send("panel/team", args | {"action": action}, status)

    def reviewed(self, action, **args):
        result = self.team(action, preview=True, **args)
        return self.team(action, confirm=True, plan=result["plan"], **args)

    def sign_in(self, name, code=None, password=None):
        visitor = Panel(self.owner.base)
        fields = dict(name=name, password=password or self.password)
        if code:
            fields["code"] = code
        visitor.token = visitor.send("auth/join" if code else "auth/member-login", fields)["token"]
        return visitor

    def test_only_an_existing_integration_writer_can_request_a_language_change(self):
        self.owner.send("panel/channel-set", {"channel": "webhook", "config": {
            "enabled": True, "secret": "https://target.invalid/fixture"
        }})
        def channel():
            return self.owner.send("panel/channels")["channels"]["webhook"]

        initial = channel()
        self.assertEqual(initial["language"],"en")
        self.assertEqual(initial["timezone"], "")
        payload = {"channel":"webhook","config":{
            "language":"de", "timezone":"Europe/Berlin", "language_revision":initial["language_revision"]}}
        viewer = self.team("invite", name="readonly", role="viewer",
                           policy=policy(zones=["integrations"]))
        reader = self.sign_in("readonly", viewer["code"])
        reader.send("panel/channel-set",payload | {"request_id":str(uuid.uuid4())},403)
        self.assertEqual(channel(),initial)
        writer = self.team("invite", name="writer", role="operator",
                           policy=policy(zones=["integrations"], rights=["read","change"], mode="ask"))
        editor = self.sign_in("writer",writer["code"])
        approval = editor.send("panel/channel-set",payload | {"request_id":str(uuid.uuid4())},202)
        self.assertEqual(approval["state"],"pending")
        self.assertEqual(approval["summary"]["message_language"],"de")
        self.assertEqual(approval["summary"]["message_timezone"], "Europe/Berlin")
        self.assertNotIn("target.invalid",json.dumps(approval))
        self.assertEqual(channel(),initial)
        result = self.owner.send("panel/decision",{"id":approval["operation_id"],"approve":True})
        self.assertEqual(result["state"],"done")
        updated = channel()
        self.assertEqual(updated["language"],"de")
        self.assertEqual(updated["timezone"], "Europe/Berlin")
        self.assertTrue(updated["has_secret"])
        self.assertNotIn("target.invalid",json.dumps(updated))
        self.owner.send("panel/channel-set",payload,400)
        self.assertEqual(channel(),updated)
        self.assertEqual(self.owner.send("panel/deliveries"),[])

    def test_catalog_presentation_stays_with_each_reader_and_outside_deployment(self):
        def gitea(panel):
            return next(row for row in panel.node("templates") if row["id"] == "gitea")

        initial = gitea(self.owner)
        self.assertEqual(initial["category"], "Development")
        self.assertEqual(initial["metadata_keys"]["category"], "recipe.group_development")
        allowed = policy(zones=["applications"], templates=["gitea"])
        invite = self.team("invite", name="reader", role="viewer", policy=allowed)
        viewer = self.sign_in("reader", invite["code"])
        self.owner.send("auth/language", {"language": "ru"})
        viewer.send("auth/language", {"language": "de"})
        owner = gitea(self.owner)
        visible = viewer.node("templates")
        self.assertEqual([row["id"] for row in visible], ["gitea"])
        local = visible[0]
        self.assertEqual(owner["category"], "Разработка")
        self.assertEqual(local["category"], "Entwicklung")
        self.assertEqual(local["metadata_keys"], owner["metadata_keys"])
        self.assertEqual(initial["hash"], local["hash"])
        self.assertNotIn("metadata_keys", local["config"])

        token = self.owner.send("panel/api-keys", dict(
            action="create", name="catalog", policy=allowed
        ))["token"]
        [client] = machine(self.owner, token, "control/nodes/local/templates", {})
        self.assertEqual(client["category"], initial["category"])
        self.assertEqual(client["config"], local["config"])
        self.assertEqual(client["hash"], owner["hash"])
        for name in ("about", "notice"):
            self.assertEqual(client[name], initial[name])
            self.assertEqual(len({initial[name], owner[name], local[name]}), 3)
        # A request language is presentation metadata. It must not enter the
        # operation arguments, change the panel profile or widen the key.
        from concurrent.futures import ThreadPoolExecutor

        def translated_templates(tag):
            options = {"Accept-Language": "ru", "X-Arivo-Language": tag}
            [row] = machine(self.owner, token, "control/nodes/local/templates", {}, **options)
            rpc = dict(jsonrpc="2.0", id=78, method="tools/call",
                       params=dict(name="node_templates", arguments=dict(node="local")))
            result = machine(self.owner, token, "mcp", rpc, **options)
            self.assertEqual(result["id"], 78)
            self.assertIs(result["result"]["isError"], False)
            self.assertEqual(json.loads(result["result"]["content"][0]["text"]), [row])
            return row

        cases = [("DE_at", local), ("ru-RU", owner), ("en", initial),
                 ("unsupported", initial), ("ru,de", initial), ("", initial)]
        with ThreadPoolExecutor(max_workers=3) as pool:
            responses = list(pool.map(translated_templates, [tag for tag, _ in cases]))

        def as_allowed(row):
            return client | {name: row[name] for name in ("about", "notice", "category")}

        self.assertEqual(responses, [as_allowed(expected) for _, expected in cases])
        self.assertEqual(
            machine(self.owner, token, "control/nodes/local/templates", {},
                    **{"Accept-Language": "ru"}), [client]
        )
        self.assertEqual(viewer.node("templates", **{"X-Arivo-Language": "ru"}), [as_allowed(owner)])
        self.assertEqual(viewer.send("auth/status")["session"]["language"], "de")
        self.assertEqual(self.owner.send(
            "auth/language", {"language": "bad"}, 400
        )["error"], "Выберите доступный язык.")
        self.assertEqual(viewer.send(
            "auth/language", {"language": "bad"}, 400
        )["error"], "Wählen Sie eine verfügbare Sprache.")
        malformed = viewer.send("auth/language", {"language": "en", "owner": True}, 400)
        self.assertEqual(malformed["presentation"], {"key": "server.api.language_only", "args": {}})
        self.assertEqual(malformed["error"], "Geben Sie nur die Sprache für Ihr eigenes Konto an")
        self.assertEqual(gitea(self.owner), owner)
        self.assertEqual(viewer.node("templates"), [local])
        self.assertEqual(self.owner.node("projects"), [])

    def test_account_language_isolation_and_permission_neutral_saves(self):
        from concurrent.futures import ThreadPoolExecutor

        def language(panel):
            return panel.send("auth/status")["session"]["language"]

        def assert_other_settings_unchanged():
            self.assertEqual(self.team("list"), initial_members)
            with sqlite3.connect(self.db) as db:
                self.assertEqual(read_other_settings(db), initial_settings)

        def read_other_settings(db):
            return dict(db.execute(
                "SELECT k,v FROM kv WHERE k='owner' OR k='channels' OR k GLOB 'member:*' OR "
                "k GLOB 'receipt:*' OR k GLOB 'job:*' OR k GLOB 'api-key:*'"
            ))

        anon = Panel(self.owner.base)
        self.assertNotIn("session", anon.send("auth/status"))
        anon.send("auth/language", {"language": "de"}, 401)
        grants = policy(zones=["automation"], rights=["read", "change"], mode="ask")
        invitation = self.team("invite", name="editor", role="operator", policy=grants)
        viewer = self.team("invite", name="viewer", role="viewer", policy=policy(zones=["servers"]))
        editor = self.sign_in("editor", invitation["code"])
        visitor = self.sign_in("viewer", viewer["code"])
        users = [self.owner, editor, visitor]
        self.assertEqual([language(p) for p in users], ["en"] * 3)
        request_id = str(uuid.uuid4())
        proposal = {"request_id": request_id, "job": {
            "title": "Weekly job", "action": "inventory", "cron": "47 17 * * 2",
            "zone": "Europe/Moscow", "targets": ["local"],
        }}
        pending = editor.send("panel/job-save", proposal, 202)
        self.assertEqual(pending["state"], "pending")
        key = self.owner.send("panel/api-keys", dict(action="create", name="observer",
              policy=policy(zones=["servers"])))["token"]
        client = Panel(self.owner.base)
        client.token = key
        client.send("auth/language", {"language": "de"}, 401)
        initial_members = self.team("list")
        with sqlite3.connect(self.db) as db:
            initial_settings = read_other_settings(db)
        editor.node("overview", expected=403)
        with ThreadPoolExecutor(max_workers=3) as executor:
            saved = list(executor.map(
                lambda pair: pair[0].send("auth/language", {"language": pair[1]})["language"],
                zip(users, ["ru_RU", "de-AT", "en"]),
            ))
        self.assertEqual(saved, ["ru", "de", "en"])
        self.assertEqual([language(p) for p in users], saved)
        self.assertNotIn("language", anon.send("auth/status"))
        assert_other_settings_unchanged()
        self.assertEqual(language(self.sign_in("editor")), "de")
        self.assertEqual(editor.send("panel/job-save", proposal, 202)["operation_id"], request_id)
        for data in [
            {"language": "unknown"}, {"language": ""}, {"language": ["ru"]}, {},
            {"language": "de", "member": invitation["member"]["id"]},
            {"language": "ru", "owner": True}, {"language": "en", "action": "delete"},
        ]:
            visitor.send("auth/language", data, 400)
        self.assertEqual([language(p) for p in users], saved)
        assert_other_settings_unchanged()
        editor.node("overview", expected=403)
        for tag, message in [
            ("en", "You do not have access to this operation or target"),
            ("de", "Sie haben keinen Zugriff auf diesen Vorgang oder dieses Ziel"),
            ("ru", "Нет доступа к этой операции или цели"),
        ]:
            denied = editor.node("overview", expected=403, **{"X-Arivo-Language": tag})
            self.assertEqual(denied["presentation"], {"key": "server.api.denied", "args": {}})
            self.assertEqual(denied["error"], message)
        self.assertEqual(language(editor), "de")
        self.assertEqual(self.owner.send("panel/inbox", {"summary": True})["decisions"], 1)
        with sqlite3.connect(self.db) as db:
            db.execute("""CREATE TRIGGER reject_language BEFORE UPDATE ON kv
                WHEN NEW.k GLOB 'display-language:*' BEGIN SELECT RAISE(FAIL,'fixture'); END""")
        failed = visitor.send("auth/language", {"language": "de"}, 400)
        self.assertNotIn("fixture",json.dumps(failed))
        self.assertEqual(language(visitor), "en")
        with sqlite3.connect(self.db) as db:
            db.execute("DROP TRIGGER reject_language")
        visitor.send("auth/language", {"language": "de"})
        self.assertEqual(language(visitor), "de")
        assert_other_settings_unchanged()
        self.owner.send("panel/decision", {"id": request_id, "approve": False})
        self.reviewed("edit", name="renamed", id=invitation["member"]["id"])
        editor.send("auth/language", {"language": "en"}, 401)
        self.assertEqual(language(self.sign_in("renamed")), "de")
        self.reviewed("revoke", id=invitation["member"]["id"])
        replacement = self.team("invite", name="renamed", role="viewer", policy=policy())
        self.assertEqual(language(self.sign_in("renamed", replacement["code"])), "en")
        with sqlite3.connect(self.db) as db:
            self.assertIsNone(db.execute("SELECT v FROM kv WHERE k=?", [
                "display-language:member:"+invitation["member"]["id"]
            ]).fetchone())

    def test_language_survives_no_assignments_and_unavailable_stored_values(self):
        group = self.team("group-create", name="Limited", role="viewer", policy=policy(zones=["servers"]))["group"]
        invite = self.team("invite", name="limited", role="groups", groups=[group["id"]])
        guest = self.sign_in("limited", invite["code"])
        guest.send("auth/language", {"language": "de"})
        self.reviewed("group-delete", id=group["id"])
        guest = self.sign_in("limited")
        self.assertEqual(guest.send("panel/my-access")["nodes"], [])
        self.assertEqual(guest.send("auth/status")["session"]["language"], "de")
        guest.send("auth/language", {"language": "ru"})
        guest.node("overview", expected=403)
        self.assertEqual(self.sign_in("limited").send("auth/status")["session"]["language"], "ru")
        key = "display-language:member:"+invite["member"]["id"]
        for stored in ('"future"', '{"bad":1}', 'not-json'):
            with sqlite3.connect(self.db) as db:
                db.execute("UPDATE kv SET v=? WHERE k=?", [stored, key])
            revived = self.sign_in("limited")
            self.assertEqual(revived.send("auth/status")["session"]["language"], "en")
            with sqlite3.connect(self.db) as db:
                self.assertEqual(db.execute("SELECT v FROM kv WHERE k=?", [key]).fetchone()[0], stored)
        revived.send("auth/language", {"language": "de"})
        self.assertEqual(guest.send("auth/status")["session"]["language"], "de")

    def test_job_notifications_follow_current_member_grants_before_counting_and_reading(self):
        grants = policy(zones=["automation"], rights=["read", "change"], mode="ask")
        for source in ("personal", "group"):
            with self.subTest(source=source):
                group = self.team("group-create", name="Jobs", role="operator", policy=grants)["group"] if source == "group" else None
                limited = policy(zones=["servers"])
                invitation = self.team("invite", name=source, role="viewer" if group else "operator",
                                       groups=[group["id"]] if group else [], policy=limited if group else grants)
                guest = self.sign_in(source, invitation["code"])
                request = dict(request_id=str(uuid.uuid4()), job=dict(
                    title="Review", action="inventory" if group else "updates",
                    cron="11 4 * * 2", zone="UTC", targets=["local"]))
                pending = guest.send("panel/job-save", request, 202)
                identifier = pending["operation_id"]
                def visible(panel):
                    return [row for row in panel.send("panel/inbox")["items"] if row.get("operation_id") == identifier]

                self.assertEqual(visible(guest)[0]["state"], "pending")
                self.assertEqual(guest.send("panel/inbox", dict(action="read", id=identifier + "-pending"))["unread"], 0)
                decision = self.owner.send("panel/decision", dict(id=identifier, approve=True))
                self.assertEqual(guest.send("panel/job-save", request), decision)
                self.assertEqual(visible(guest)[0]["state"], "done")
                self.assertEqual(guest.send("panel/inbox", {"summary": True})["unread"], 1)

                if group:
                    self.reviewed("group-delete", id=group["id"])
                else:
                    self.reviewed("edit", id=invitation["member"]["id"], role="viewer", policy=limited)
                guest.send("panel/inbox", {}, 401)
                guest = self.sign_in(source)
                guest.send("panel/job-save", request, 403)
                for body in ({}, {"summary": True}, {"action": "read-all"}):
                    reply = guest.send("panel/inbox", body)
                    self.assertNotIn(identifier, json.dumps(reply))
                    self.assertEqual(reply["unread"], 0)
                guest.send("panel/inbox", dict(action="read", id=identifier + "-done"), 400)
                self.assertEqual(visible(self.owner)[0]["state"], "done")

    def test_viewer_keeps_read_exclusions_on_group_downgrade_and_personal_invite(self):
        deny=dict(node="local",operation="node.overview",resource="",mode="deny")
        original=policy(zones=["servers"],rights=["read","change"],mode="allow",
            rules=[deny,dict(node="local",operation="node.save-storage",mode="allow")])
        group=self.team("group-create",name="Limited",role="operator",policy=original)["group"]
        self.reviewed("group-edit",id=group["id"],name=group["name"],role="viewer",policy=original)
        saved=self.team("list")["groups"][0]["policy"]
        self.assertEqual(saved["rules"],[deny])
        self.assertEqual(saved["rights"],["read"])
        invite=self.team("invite",name="limited",role="viewer",policy=original,groups=[group["id"]])
        self.assertEqual(invite["member"]["policy"]["rules"],[deny])
        guest=self.sign_in("limited",invite["code"])
        guest.node("overview",expected=403)
        guest.node("save-storage",dict(minutes=1,request_id=str(uuid.uuid4())),403)
        self.assertNotIn("snapshot",guest.send("panel/my-access")["nodes"][0])

    def test_ssh_review_and_change_cannot_be_assembled_from_two_assignments(self):
        group=self.team("group-create",name="SSH writers",role="operator",
                        policy=policy(zones=["ssh"],rights=["change"],mode="allow"))["group"]
        member=self.team("invite",name="support",role="viewer",groups=[group["id"]],
                         policy=policy(zones=["ssh"]))["member"]
        query=dict(id=member["id"],node="local",operation="ssh-apply")
        self.assertEqual(self.team("check",**query)["mode"],"deny")
        self.reviewed("group-edit",id=group["id"],name=group["name"],role="operator",
                      policy=policy(zones=["ssh"],rights=["read","change"],mode="allow"))
        result=self.team("check",**query)
        self.assertEqual(result["mode"],"ask")
        self.assertEqual(result["sources"],[dict(group=group["name"],mode="ask")])

    def test_group_scope_never_combines_applications_and_permissions(self):
        with sqlite3.connect(self.db) as c:
            for project in ("store", "forum", "private"):
                for instance in ("dev", "prod"):
                    config = dict(project=project, instance=instance, method="docker", source="nginx:alpine",
                                  env={"PRIVATE": "test-only"}, connections={"git": "hidden"})
                    runtime = dict(release="a"*32, targets=["docker:"+project+"-"+instance],
                                   running=False, changed=1, revision="")
                    c.execute("INSERT INTO kv(k,v) VALUES(?,?)",
                              (f"instance:{project}:{instance}", json.dumps(dict(config=config, runtime=runtime))))
        grant = policy(targets=[dict(node="local", project="forum", instance="dev")],
                       zones=["applications", "logs", "servers"], rights=["read", "change"], mode="ask")
        group = self.team("group-create", name="Разработка", role="operator", policy=grant)["group"]
        self.team("group-create", 400, name="разработка", role="viewer", policy=policy())
        self.team("group-create", 400, name="Owners", role="owner", policy=policy())
        initial = policy(targets=[dict(node="local", project="store")], zones=["applications"])
        invite = self.team("invite", name="editor", role="viewer", policy=initial, groups=[group["id"]])
        selection = dict(id=invite["member"]["id"], node="local", project="forum", instance="dev")
        approved = self.team("check", operation="lifecycle", **selection)
        self.assertEqual(approved["mode"], "ask")
        self.assertEqual(approved["sources"], [dict(group="Разработка", mode="ask")])
        denied = self.team("check", operation="lifecycle", **(selection | {"instance": "prod"}))
        self.assertEqual(denied["mode"], "deny")
        personal = self.team("check", operation="projects", **(selection | {"project": "store"}))
        self.assertEqual(personal["sources"], [dict(group=None, mode="allow")])
        self.assertEqual(self.team("check", operation="overview", **selection)["mode"], "deny")
        self.assertEqual(self.owner.send("panel/inbox")["decisions"], 0)
        guest = self.sign_in("editor", invite["code"])
        guest.send("panel/team", selection | dict(action="check", operation="overview"), 403)
        self.assertEqual(guest.send("panel/my-access")["groups"], [group])
        projects = guest.node("projects")
        self.assertEqual({p["id"] for p in projects}, {"store:dev", "store:prod", "forum:dev"})
        self.assertNotIn("PRIVATE", json.dumps(projects))
        guest.node("overview", expected=403)
        guest.node("history", {"series": "docker:store-dev"}, 403)
        guest.node("history", {"series": "docker:forum-dev"})
        guest.node("history", {"series": "docker:forum-prod"}, 403)
        for instance in ("forum:prod", "private:dev", "store:dev"):
            guest.node("lifecycle", dict(id=instance, action="restart", request_id=str(uuid.uuid4())), 403)
        pending = guest.node("lifecycle", dict(id="forum:dev", action="restart", request_id=str(uuid.uuid4())), 202)
        self.assertEqual(pending["state"], "pending")
        guest.send("panel/team", dict(action="edit", id=invite["member"]["id"], role="owner"), 403)
        guest.send("panel/team", dict(action="group-delete", id=group["id"]), 403)
        old = self.team("group-delete", id=group["id"], preview=True)
        self.assertEqual(old["requests"], 1)
        self.assertEqual(old["sessions"], 1)
        self.assertNotIn(guest.token, json.dumps(old))
        second = self.sign_in("editor")
        self.team("group-delete", 400, id=group["id"], confirm=True, plan=old["plan"])
        fresh = self.team("group-delete", id=group["id"], preview=True)
        self.assertEqual(fresh["sessions"], 2)
        self.assertEqual(fresh["impact"][0]["groups"], [])
        # A failed history write must not revoke sessions, remove the group
        # or withdraw a pending decision. Language is outside the plan digest.
        with sqlite3.connect(self.db) as c:
            c.execute("""CREATE TRIGGER reject_group_label BEFORE INSERT ON event_text
                      WHEN instr(NEW.meta, 'server.audit.group_remove') > 0
                      BEGIN SELECT RAISE(FAIL,'private-history-fixture'); END""")
        try:
            self.owner.send("auth/language", {"language": "de"})
            denied = self.team("group-delete", 400, id=group["id"], confirm=True, plan=fresh["plan"])
            self.assertNotIn("private-history-fixture", json.dumps(denied))
            self.assertIn("bestätigt", denied["error"])
            self.assertEqual(self.owner.send("panel/inbox")["decisions"], 1)
            for session in (guest, second):
                self.assertEqual(session.send("panel/my-access")["groups"], [group])
            self.assertEqual(self.team("group-delete", id=group["id"], preview=True)["plan"],
                             fresh["plan"])
        finally:
            with sqlite3.connect(self.db) as c:
                c.execute("DROP TRIGGER reject_group_label")
        self.owner.send("auth/language", {"language": "ru"})
        self.team("group-delete", id=group["id"], confirm=True, plan=fresh["plan"])
        visible = self.owner.node("security")["items"]
        event = next(v for v in visible if (v.get("presentation") or {}).get("key")
                     == "server.audit.group_remove")
        self.assertEqual(event["display"]["message"], "Удаление группы · Разработка · участников 1")
        self.assertEqual(event["presentation"]["args"], {"name": "Разработка", "count": 1})
        self.assertNotIn(guest.token, json.dumps(visible))
        self.assertNotIn(second.token, json.dumps(visible))
        for session in (guest, second):
            session.node("projects", expected=401)
        inbox = self.owner.send("panel/inbox")
        self.assertEqual(inbox["decisions"], 0)
        self.assertIn("cancelled", json.dumps(inbox))
        self.owner.send("panel/decision", dict(id=pending["operation_id"], approve=True), 400)
        guest = self.sign_in("editor")
        self.assertEqual({p["id"] for p in guest.node("projects")}, {"store:dev", "store:prod"})
        self.assertEqual(self.team("list")["members"][0]["policy"], invite["member"]["policy"])

    def test_legacy_record_add_remove_membership_and_suspend_invitation(self):
        person = self.team("create", name="newuser", role="viewer", policy=policy(zones=["applications"]))
        self.assertFalse(person["code"])
        mid = person["member"]["id"]
        self.team("create", 400, name="owner", role="viewer", policy=policy())
        self.team("create", 400, name="other", password=self.password, role="viewer", policy=policy())
        self.team("create", 400, name="bad", role="groups", groups=[str(uuid.uuid4())])
        with sqlite3.connect(self.db) as c:
            key = "member:" + mid
            legacy = json.loads(c.execute("SELECT v FROM kv WHERE k=?", (key,)).fetchone()[0])
            del legacy["groups"], legacy["version"]
            legacy["policy"]["operations"] = ["node.projects"]
            c.execute("UPDATE kv SET v=? WHERE k=?", (json.dumps(legacy), key))
        row = self.team("list")["members"][0]
        self.assertEqual(row["groups"], [])
        self.assertEqual(row["policy"]["operations"], ["node.projects"])
        self.team("reinvite", 400, id=mid, version=999)
        old = self.team("reinvite", id=mid)
        server = policy(zones=["servers"], rights=["read", "change"], mode="ask")
        group = self.team("group-create", name="Servers", role="operator", policy=server)["group"]
        self.team("edit", 400, name="newname", id=mid, groups=[group["id"]], group_versions={group["id"]: 0}, preview=True)
        self.reviewed("edit", name="newname", id=mid, groups=[group["id"]])
        self.owner.send("auth/join", dict(name="newname", code=old["code"], password=self.password), 400)
        code = self.team("reinvite", id=mid)["code"]
        guest = self.sign_in("newname", code)
        self.team("reinvite", 400, id=mid)
        self.assertIn("snapshot", guest.send("panel/my-access")["nodes"][0])
        guest.node("overview")
        pending = guest.node("save-storage", dict(minutes=5, request_id=str(uuid.uuid4())), 202)
        self.owner.send("panel/decision", dict(id=pending["operation_id"], approve=True))
        self.assertEqual(guest.node("storage")["minutes"], 5)
        self.reviewed("group-edit", id=group["id"], name="Servers", role="viewer", policy=server)
        guest.node("overview", expected=401)
        guest = self.sign_in("newname")
        guest.node("save-storage", dict(minutes=1, request_id=str(uuid.uuid4())), 403)
        self.assertEqual(guest.send("panel/my-access")["policy"]["operations"], ["node.projects"])
        self.reviewed("edit", id=mid, groups=[])
        guest.node("overview", expected=401)
        guest = self.sign_in("newname")
        guest.node("overview", expected=403)
        guest.node("projects")
        replacement = secrets.token_urlsafe(18)
        guest.send("panel/team", dict(action="password", password=self.password, new_password=replacement))
        guest.node("projects", expected=401)
        self.sign_in("newname", password=replacement)
        self.reviewed("revoke", id=mid)
        self.assertEqual(self.team("list")["members"], [])
        with sqlite3.connect(self.db) as c:
            events = str(c.execute(
                "SELECT message,meta FROM events LEFT JOIN event_text ON event_id=id "
                "WHERE kind='security'"
            ).fetchall())
        self.assertIn("Group changed", events)
        self.assertIn("Access revoked", events)
        self.assertIn("server.audit.member_password", events)
        pages = []
        for tag, group_title, revoked in [
            ("en", "Group changed", "Access revoked"),
            ("ru", "Изменение группы", "Отзыв доступа"),
            ("de", "Gruppe geändert", "Zugriff entzogen"),
        ]:
            rows = self.owner.node("events", {"kind": "security"}, **{"X-Arivo-Language": tag})
            titles = [row.get("display", {}).get("message", "") for row in rows]
            self.assertTrue(any(group_title in s and "Servers" in s for s in titles))
            self.assertTrue(any(revoked in s and "newname" in s for s in titles))
            pages.append([{k:v for k,v in row.items() if k != "display"} for row in rows])
            for secret in (self.password, replacement, code):
                self.assertNotIn(secret, json.dumps(rows))
                self.assertNotIn(secret, events)
        self.assertEqual(pages[0],pages[1])
        self.assertEqual(pages[0],pages[2])

    def test_owner_protection_and_no_machine_credential_handoff(self):
        with sqlite3.connect(self.db) as c:
            primary = json.loads(c.execute("SELECT v FROM kv WHERE k='owner'").fetchone()[0])["id"]
        self.team("revoke", 400, id=primary, preview=True)
        self.team("invite", 400, role="owner", name="another")
        invited = self.team("invite", name="second", role="owner", confirm_owner=True)
        second = self.sign_in("second", invited["code"])
        another = self.team("invite", name="third", role="owner", confirm_owner=True)
        for identifier in (primary, invited["member"]["id"], another["member"]["id"]):
            second.send("panel/team", dict(action="revoke", id=identifier, preview=True), 400)
        second.send("panel/team", dict(action="reinvite", id=another["member"]["id"]), 400)
        second.send("panel/api-keys", dict(action="list"), 403)
        key = self.owner.send("panel/api-keys", dict(action="create", name="api",
              policy=policy(zones=["access", "panel"], rights=["read", "change", "delete"],
                            mode="allow", full_spec=True)))["token"]
        spec = machine(self.owner, key, "openapi.json")
        self.assertNotIn("/panel/team", spec["paths"])
        machine(self.owner, key, "control/panel/team", dict(action="list"), 403)
        rpc = dict(jsonrpc="2.0", id=1, method="tools/call",
                   params=dict(name="panel_team", arguments=dict(action="list")))
        self.assertTrue(machine(self.owner, key, "mcp", rpc)["result"]["isError"])
        self.reviewed("revoke", id=invited["member"]["id"])
        second.node("overview", expected=401)
        self.owner.node("overview")
