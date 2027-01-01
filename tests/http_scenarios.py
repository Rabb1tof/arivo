"""Independent request contracts against a real Linux process, no root or Docker."""
from contextlib import contextmanager
import gzip
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from urllib import error, request
import uuid
from http_smoke import Panel, code_for

BINARY = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/arivo').resolve()


def run_scenarios():
    # Only the scenario entry point consumes an executable path. The shared
    # HTTP fixtures are also imported by the installer and upgrade tools.
    unittest.main(argv=[sys.argv[0], *sys.argv[2:]], verbosity=2)


@contextmanager
def serve(*extra):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix="arivo-tests-") as home:
        cmd = [BINARY, "--home", home]
        panel = Panel(f"http://127.0.0.1:{port}")
        code = subprocess.check_output(cmd + ["setup-code"], text=True).strip()
        app = subprocess.Popen(cmd + ["serve", "--listen", f"127.0.0.1:{port}", *extra],
                               stderr=subprocess.DEVNULL)
        try:
            for _ in range(100):
                if app.poll() is not None:
                    raise RuntimeError("The test process stopped unexpectedly")
                try:
                    with request.urlopen(panel.base + "/healthz", timeout=1) as resp:
                        assert resp.read() == b"ok"
                    break
                except error.URLError:
                    time.sleep(.05)
            yield panel, code, cmd
        finally:
            app.terminate()
            app.wait(timeout=10)


def raw(panel, path, body=None, headers=None, session=True):
    headers = {"X-Arivo": "1", "Content-Type": "application/json", **(headers or {})}
    if panel.token and session:
        headers["Authorization"] = "Bearer " + panel.token
    req = request.Request(panel.base + path, data=body, headers=headers)
    try:
        return request.urlopen(req, timeout=10)
    except error.HTTPError as ex:
        return ex


def operation(**data):
    return {"request_id": str(uuid.uuid4()), **data}


class AccessTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.fixture = serve()
        cls.panel, cls.code, cls.cmd = cls.fixture.__enter__()
        cls.addClassCleanup(cls.fixture.__exit__, None, None, None)
        cls.panel.enroll(cls.code)

    def test_cli_language_is_local_and_errors_do_not_echo_inputs(self):
        import os
        def cli(*args, tag=None, expected=0):
            env=dict(os.environ)
            env.pop("ARIVO_LANGUAGE",None)
            if tag:
                env["ARIVO_LANGUAGE"]=tag
            run=subprocess.run([BINARY,*args],env=env,stdin=subprocess.DEVNULL,
                               text=True,capture_output=True,timeout=10)
            self.assertEqual(run.returncode,expected)
            self.assertNotIn("L-",run.stdout+run.stderr)
            return run
        self.assertIn("Usage",cli("--help").stdout)
        self.assertIn("Aufruf",cli("install","--help",tag="de").stdout)
        self.assertIn("Использование",cli("install","--language=ru","--help",tag="de").stdout)
        self.assertIn("Usage",cli("--language=und","--help",tag="ru").stdout)
        self.assertEqual(cli("--version").stdout,cli("--language=de","--version").stdout)
        for tag,hint in [("en","Error"),("ru","Ошибка"),("de","Fehler")]:
            error=cli("serve","--listen","private-argument-marker",tag=tag,expected=2)
            self.assertIn(hint,error.stderr)
            self.assertIn("--listen",error.stderr)
            self.assertNotIn("private-argument-marker",error.stdout+error.stderr)
            self.assertIn("arivo serve --help",error.stderr)
        for tag,hint in [("de","lokale IP-Adresse"),("ru","локальной сети"),("en","local network")]:
            with raw(self.panel,"/lan.txt",headers={"X-Arivo-Language":tag},session=False) as response:
                self.assertEqual(response.status,200)
                self.assertIn(hint,response.read().decode())
        with raw(self.panel,"/lan.txt",headers={"Host":"unauthorized.invalid","X-Arivo-Language":"de"},
                 session=False) as response:
            self.assertIn(response.status,(403,404))

    def test_proxy_background_admission_retry_and_failure_without_executor(self):
        body = operation(engine="traefik", background=True, key="a" * 64, acknowledged=True)
        with raw(self.panel, "/api/v1/nodes/local/proxy-apply", json.dumps(body).encode(),
                 session=False) as r:
            self.assertEqual(r.status, 401)
        for invalid in [dict(engine="bad"), dict(key="bad"), dict(request_id="bad"),
                        dict(acknowledged=False)]:
            self.panel.node("proxy-apply", body | invalid, expected=400)
        self.panel.node("proxy-cancel", operation(background=True, ticket="bad"), expected=400)
        self.assertIsNone(self.panel.node("proxy")["transition"])
        self.panel.node("proxy-apply", operation(engine="traefik", key="a" * 64,
                                                 acknowledged=True), expected=400)
        self.assertIsNone(self.panel.node("proxy")["transition"])
        reply = self.panel.node("proxy-apply", body)
        self.assertEqual(reply, {"accepted": True, "request_id": body["request_id"]})
        for _ in range(100):
            task = self.panel.node("proxy")["transition"]
            if task["state"] != "running":
                break
            time.sleep(.025)
        self.assertEqual(task, {
            "action": "proxy-apply", "state": "failed", "engine": "traefik",
            "request_id": body["request_id"],
            "error": "Install the local Arivo executor for this operation",
            "presentation": {"key": "server.broker.install", "args": {}},
        })
        for language, text in [
            ("ru", "Установите локальный исполнитель Arivo для этой операции"),
            ("de", "Installieren Sie für diesen Vorgang den lokalen Arivo-Ausführungsdienst"),
        ]:
            other = self.panel.node("proxy", **{"X-Arivo-Language": language})["transition"]
            self.assertEqual(other, task | {"error": text})
        self.assertEqual(self.panel.node("proxy-apply", body), reply)
        self.panel.node("proxy-apply", body | {"engine": "none"}, expected=400)
        self.assertEqual(self.panel.node("proxy")["transition"], task)

    def test_asset_negotiation_and_script_policy(self):
        for path in ["/", "/components.js", "/style.css", "/panel.svg"]:
            with self.subTest(path=path):
                with raw(self.panel, path, headers={"Accept-Encoding": "gzip"}) as z:
                    self.assertEqual(z.status, 200)
                    self.assertEqual(z.getheader('Content-Encoding'), 'gzip')
                    self.assertIn("script-src 'self';", z.getheader('Content-Security-Policy'))
                    self.assertIn("frame-ancestors 'none'", z.getheader('Content-Security-Policy'))
                    content = gzip.decompress(z.read())
                with raw(self.panel, path) as plain:
                    self.assertEqual(content, plain.read())
        with raw(self.panel, "/landscapes/1.webp", headers={"Accept-Encoding": "gzip"}) as r:
            self.assertIsNone(r.getheader("Content-Encoding"))
            self.assertEqual(r.read(4), b"RIFF")

    def test_all_ten_landscapes_are_available(self):
        unique = set()
        for i in range(1, 11):
            with raw(self.panel, f"/landscapes/{i}.webp") as r:
                self.assertEqual(r.status, 200)
                self.assertEqual(r.getheader("Content-Type"), "image/webp")
                unique.add(r.read())
        self.assertEqual(len(unique), 10)

    def test_private_paths_never_become_web_assets(self):
        for path in ["/arivo.sqlite", "/.git/config", "/Cargo.toml", "/not-found.js",
                     "/templates/outline/compose.yaml", "/templates/telemt/telemt.toml"]:
            with self.subTest(path=path), raw(self.panel, path) as r:
                self.assertEqual(r.status, 404)

    def test_application_templates_and_ephemeral_telegram_links(self):
        for action in ["templates", "template-telegram", "dns-options"]:
            with raw(self.panel, "/api/v1/nodes/local/" + action, b"{}", session=False) as r:
                self.assertEqual(r.status, 401)
        catalog = self.panel.node("templates")
        self.assertEqual(len(catalog), 24)
        by_id = {row["id"]: row for row in catalog}
        self.assertEqual(len(by_id), 24)
        self.assertTrue(by_id["headscale"]["domain"])
        self.assertEqual(by_id["headscale"]["port"], 8080)
        self.assertEqual(by_id["adguard-home"]["port"], 3000)
        self.assertEqual(by_id["adguard-home"]["secrets"], ["ADMIN_PASSWORD"])
        self.assertFalse(by_id["adguard-home"]["ports"])
        self.assertIn("TG_SECRET", by_id["telemt"]["secrets"])
        self.assertEqual([p["protocol"] for p in by_id["outline"]["ports"]], ["tcp","udp","tcp"])
        self.assertTrue(all(not p["public"] for row in catalog for p in row["ports"]))
        self.assertNotIn("services", by_id["amneziawg"])
        # A second call with new input must not reuse an operation result or store the link.
        data = operation(host="edge.example.org", port=9443, secret="a"*32)
        for c in ["a", "b"]:
            data["secret"] = c*32
            result = self.panel.node("template-telegram", data)
            self.assertTrue(result["link"].endswith("&secret=dd" + c*32))
            self.assertTrue(result["qr"])
        self.panel.node("template-telegram", {"id":"existing:prod"}, expected=400)
        self.panel.node("template-telegram", data | {"host":"edge.org/?token=x"}, expected=400)
        self.assertEqual(self.panel.node("projects"), [])

    def test_session_and_same_origin_required(self):
        for headers in [{"Origin": "https://different.invalid"}, {"Sec-Fetch-Site": "cross-site"},
                        {"X-Arivo": "0"}, {"Host": "other.invalid"}]:
            with self.subTest(headers=headers), raw(self.panel, "/api/v1/nodes/local/overview", b"{}", headers) as r:
                self.assertEqual(r.status, 403)
        with raw(self.panel, "/api/v1/panel/settings", b"{}", session=False) as r:
            self.assertEqual(r.status, 401)

    def test_unauthenticated_observers_do_not_subscribe(self):
        for path in ["/api/v1/nodes/local/stream", "/api/v1/nodes/local/logs/systemd:ssh.service"]:
            with raw(self.panel, path, session=False) as r:
                self.assertEqual(r.status, 401)
        self.assertEqual(self.panel.node("usage")["subscribers"], 0)

    def test_request_size_and_malformed_json(self):
        body = json.dumps(operation(config=dict(project="size", instance="dev", method="compose",
                                                source="compose.yaml", compose_yaml="#"+"x"*262144))).encode()
        with raw(self.panel, "/api/v1/nodes/local/preview", body) as r:
            self.assertEqual(r.status, 400)
            self.assertIn("256", json.load(r)["error"])
        with raw(self.panel, "/api/v1/nodes/local/preview", b"{}"+b" "*1048576) as r:
            self.assertEqual(r.status, 413)
        with raw(self.panel, "/api/v1/panel/settings", b"[]"+b" "*65536) as r:
            self.assertEqual(r.status, 413)
        with raw(self.panel, "/api/v1/panel/settings", b"{") as r:
            self.assertEqual(r.status, 400)

    def test_offline_node_is_not_a_local_alias(self):
        local = self.panel.send("panel/nodes")[0]
        self.assertTrue(local["local"])
        self.assertIs(local["broker"], False)
        self.panel.send("nodes/missing/overview", expected=400)
        self.panel.send("nodes/missing/deploy", operation(), expected=400)
        self.assertEqual(self.panel.node("projects"), [])

    def test_history_etag_only_after_authorization(self):
        path = "/api/v1/nodes/local/history"
        body = b'{"range":86400,"series":"systemd:empty.service"}'
        with raw(self.panel, path, body) as r:
            self.assertEqual(json.load(r), [])
            version = r.getheader("ETag")
            self.assertTrue(version)
        with raw(self.panel, path, body, {"If-None-Match": version}) as r:
            self.assertEqual(r.status, 304)
            self.assertEqual(r.read(), b"")
        with raw(self.panel, path, body, {"If-None-Match": version}, False) as r:
            self.assertEqual(r.status, 401)

    def test_history_window_bounds_and_empty_series(self):
        for seconds in (0, 59, -1, 90*86400+1):
            self.panel.node("history", {"range": seconds}, 400)
        for seconds in (60, 3600, 86400, 7*86400, 90*86400):
            rows = self.panel.node("history", {"range": seconds, "series": "no-such-unit"})
            self.assertEqual(rows, [])
        self.panel.node("history", {"series": ""}, 400)

    def test_five_tabs_close_without_extra_collectors(self):
        sinks = []
        try:
            for _ in range(5):
                s = self.panel.stream()
                sinks.append(s)
                first = next(json.loads(l[5:]) for l in s if l.startswith(b"data:"))
                self.assertTrue(first["host"]["boot_id"])
            self.assertEqual(self.panel.node("usage")["subscribers"], 5)
            samples = [next(json.loads(l[5:]) for l in s if l.startswith(b"data:"))["ts"] for s in sinks]
            self.assertLessEqual(max(samples)-min(samples), 3)
        finally:
            for s in sinks:
                s.close()
        for _ in range(90):
            if self.panel.node("usage")["subscribers"] == 0:
                return
            time.sleep(.1)
        self.fail("A disconnected tab kept a metrics subscription")

    def test_operation_replay_must_preserve_payload(self):
        same = operation(minutes=5)
        self.panel.node("save-storage", same)
        self.panel.node("save-storage", operation(minutes=1))
        self.panel.node("save-storage", same)
        self.assertEqual(self.panel.node("storage")["minutes"], 1)
        self.panel.node("save-storage", same | {"minutes": 1}, 400)
        self.panel.node("save-storage", {"minutes": 5}, 400)
        self.panel.node("save-storage", operation(minutes=0), 400)
        self.panel.node("save-storage", operation(minutes=2), 400)

    def test_project_receipt_never_replays_commands_or_exposes_other_operations(self):
        body = operation(id='missing:prod', action='start')
        ticket = {"id": body['request_id']}
        with raw(self.panel, '/api/v1/nodes/local/project-result', json.dumps(ticket).encode(),
                 session=False) as response:
            self.assertEqual(response.status, 401)
        self.assertEqual(self.panel.node("project-result", ticket), {"state": "missing"})
        self.panel.node("project-result", {"id": "push:not-a-project"}, 400)
        private = operation(minutes=5)
        self.panel.node("save-storage", private)
        self.assertEqual(self.panel.node("project-result", {"id": private["request_id"]}),
                         {"state": "missing"})
        header = {'X-Arivo-Task': '1'}
        ack = self.panel.node("lifecycle", body, **header)
        self.assertEqual(ack, {"accepted": True, "request_id": ticket["id"]})
        for _ in range(100):
            status = self.panel.node("project-result", ticket)
            if status["state"] != "running":
                break
            time.sleep(.025)
        reason = {"key": "server.deploy.missing", "args": {}}
        self.assertEqual(status, {"state": "failed", "error": "Instance not found", "presentation": reason})
        for language, text in [("de", "Instanz nicht gefunden"), ("ru", "Инстанс не найден")]:
            viewed = self.panel.node("project-result", ticket, **{"X-Arivo-Language": language})
            self.assertEqual(viewed, status | {"error": text})
        self.assertEqual(self.panel.node("project-result", ticket), status)
        recent = self.panel.node("deployment-tasks", {"recent":True})
        own = [entry for entry in recent if entry["id"] == ticket["id"]]
        self.assertEqual(len(own), 1)
        self.assertEqual(own[0]["state"],"failed")
        self.assertEqual(own[0]["target"],"missing:prod")
        self.assertNotIn("result",own[0])
        self.assertNotIn(private["request_id"],json.dumps(recent))
        self.panel.node("lifecycle", body | {"action": "stop"}, 400, **header)
        self.assertEqual(self.panel.node("projects"), [])

    def test_traffic_periods_and_unavailable_interface(self):
        for period in ["hour", "day", "week", "month"]:
            out = self.panel.node("traffic", {"period": period, "iface": "missing0"})
            self.assertEqual(out["points"], [])
            self.assertEqual(out["month_tx"], 0)
            self.assertEqual(out["month_rx"], 0)
        self.panel.node("traffic", {"period": "century"}, 400)
        self.panel.node("traffic", {"days": 0}, 400)

    def test_schedule_validation_and_no_deletion_by_default(self):
        old = self.panel.node("cleanup-policy")["policy"]
        self.assertEqual(old["mode"], "off")
        for bad in [{"weekday": 8}, {"days": [0, 1, 1, 1]}, {"hour": 24}, {"minute": 60},
                    {"mode": "auto", "selected": [False]*4}]:
            self.panel.node("save-cleanup", operation(policy=old | bad), 400)
        self.assertEqual(self.panel.node("cleanup-policy")["policy"], old)
        self.panel.node("save-cleanup", operation(policy=old | {"mode": "report", "minute": 4}))
        self.assertEqual(self.panel.node("cleanup-policy")["policy"]["minute"], 4)

    def test_read_only_server_cannot_run_privileged_commands(self):
        self.panel.node("service-restart", operation(id="systemd:absent.service"), 400)
        self.panel.node("deploy", operation(config={"project": "test", "instance": "prod",
                                                     "method": "docker", "source": "image:local"}), 400)
        self.panel.node("cleanup-run", operation(confirmed="anything"), 400)
        self.assertEqual(self.panel.node("projects"), [])

    def test_security_events_without_privileged_journal_and_invalid_domain(self):
        view = self.panel.node("security")
        self.assertFalse(view["sources"])
        self.assertTrue(any(row["kind"] == "security" for row in view["items"]))
        self.panel.node("domain-check", operation(domain="bad domain"), expected=400)

    def test_domain_catalog_is_independent_of_routes_and_import_is_atomic(self):
        names = [f"zone-{i:03}.test" for i in range(100)]
        route = "panel/domain-catalog"
        self.panel.send(route, {"node": "unregistered", "action": "add", "names": names}, 400)
        saved = self.panel.send(route, {"action":"add","names":names,"zones":True})
        self.assertTrue(set(names) <= set(saved["names"]))
        self.assertTrue(set(names) <= set(saved["zones"]))
        self.assertEqual(self.panel.node("domains"), [])
        self.panel.send(route, {"action":"add","names":["good.test", "https://bad.test"]}, 400)
        self.assertEqual(self.panel.send(route), saved)
        self.assertEqual(self.panel.send(route, {"action":"default","names":[names[-1]]})["zones"][0], names[-1])
        self.panel.send(route, {"action":"unzone","names":names})
        remaining = self.panel.send(route, {"action":"forget","names":names})
        self.assertFalse(set(names) & set(remaining["names"]))

    def test_domain_change_requires_real_route_and_verified_address(self):
        self.panel.send("panel/access-stage", {"domain": "bad host"}, 400)
        self.panel.send("panel/access-stage", {"domain": "panel.example.org"}, 400)
        self.panel.send("panel/access-confirm", {}, 400)
        self.panel.send("panel/access-check", {"domain":"not-staged.example.org"}, 400)
        self.panel.send("panel/access-ip", {"enabled":True}, 400)
        self.panel.node("retry-https", operation(domain="example.org"), expected=400)
        self.panel.send("panel/access-mode", {"mode": "private"}, 400)
        self.assertEqual(self.panel.send("panel/access")["mode"], "local")

    def test_channel_routes_and_secret_redaction(self):
        config = {"enabled": True, "secret": "https://example.invalid/fixture-only"}
        self.panel.send("panel/channel-set", {"channel": "webhook", "config": config})
        view = self.panel.send("panel/channels")
        self.assertEqual(view["channels"]["webhook"]["has_secret"], True)
        self.assertNotIn(config["secret"], json.dumps(view))
        rule = {"routes": {"summary": ["webhook"]}, "daily": False}
        self.panel.send("panel/rules-set", {"rules": rule})
        self.assertEqual(self.panel.send("panel/channels")["rules"]["routes"], rule["routes"])
        self.panel.send("panel/channel-set", {"channel": "webhook", "config": {"enabled": False}})
        disabled = self.panel.send("panel/channels")
        self.assertNotIn("webhook", disabled["channels"])
        self.assertEqual(disabled["rules"]["routes"]["summary"], [])
        self.panel.send("panel/test-channel", {"channel": "webhook"}, 400)
        self.assertEqual(self.panel.send("panel/deliveries"), [])

    def test_alert_invalid_settings(self):
        for bad in [{"minutes": 0}, {"thresholds": [0, 0, 101]}, {"routes": {"unknown": []}},
                    {"routes": {"load": ["nonexistent"]}}, {"routes":{"load":["mail","mail"]}}, {"hour": 24}, {"minute": 60}]:
            self.panel.send("panel/rules-set", {"rules": bad}, 400)
        for name, cfg in [("discord", {"secret": "https://wrong.invalid/path"}),
                          ("mail", {"port": 25}), ("telegram", {"address": "-1"}),
                          ("webhook", {"secret": "http://example.invalid"})]:
            self.panel.send("panel/channel-set", {"channel": name, "config": cfg | {"enabled": True}}, 400)

    def test_settings_are_saved_and_shape_checked(self):
        self.panel.send("panel/save-settings", {"zone": "example.org"})
        self.panel.send("panel/save-settings", {"zone": "x"*9000}, 400)
        self.assertEqual(self.panel.send("panel/settings")["zone"], "example.org")

    def test_unsigned_install_does_not_claim_available_release(self):
        status = self.panel.send("panel/release")
        self.assertFalse(status["release"]["configured"])
        self.panel.send("panel/start-release", {"version": "99.1.0", "ids": ["local"]}, 400)
        self.panel.send("panel/retry-release", {}, 400)
        self.panel.send("panel/update-checks", {"enabled": False})
        self.assertFalse(self.panel.send("panel/release")["checks"])

    def test_token_not_bound_to_unrelated_origin(self):
        other = Panel(self.panel.base.replace("127.0.0.1", "localhost"))
        other.token = self.panel.token
        other.node("overview", expected=401)


class LoginMethods(unittest.TestCase):
    def test_owner_first_login_uses_the_account_default_after_localized_setup(self):
        for tag in ("en", "ru", "de"):
            with self.subTest(language=tag), serve() as (owner, code, _):
                display = {"X-Arivo-Language": tag}
                setup = owner.send("auth/begin", {"name": "admin", "code": code}, **display)
                password = uuid.uuid4().hex
                created = owner.send("auth/activate", {
                    "method": "password", "ticket": setup["ticket"], "password": password,
                }, **display)
                self.assertEqual(created["language"], "en")
                owner.token = created["token"]
                owner.send("auth/logout")
                owner.token = None
                login = owner.send("auth/login", {"name": "admin", "password": password}, **display)
                owner.token = login["token"]
                session = owner.send("auth/status")["session"]
                self.assertEqual((session["owner"], session["language"]), ("admin", "en"))
                self.assertTrue(owner.node("overview")["ts"])

    def test_public_sign_in_messages_localize_without_disclosing_account_identity(self):
        with serve() as (owner, code, cli):
            display = {"X-Arivo-Language": "de"}
            failed = owner.send("auth/begin", {"name":"admin","code":"expired-fixture"}, 400,
                                **display)
            self.assertEqual(failed["presentation"]["key"], "server.account.code")
            self.assertIn("sudo arivo setup-code", failed["error"])
            self.assertNotIn("--recover", failed["error"])
            self.assertNotIn("expired-fixture", json.dumps(failed))
            setup = owner.send("auth/begin", {"name":"admin","code":code})
            login = owner.send("auth/activate", {"method":"password", "ticket":setup["ticket"],
                                                 "password":uuid.uuid4().hex})
            self.assertEqual(login["language"], "en")
            for tag, text in [("de", "Prüfen Sie Ihre Anmeldedaten"), ("ru", "Проверьте данные для входа"),
                              ("en", "Check your sign-in details")]:
                for name in ("admin", "unknown-fixture"):
                    reply = owner.send("auth/login", {"name":name, "password":uuid.uuid4().hex},
                                       400, **{"X-Arivo-Language":tag})
                    self.assertEqual(reply, {"error":text, "presentation":{
                        "key":"server.account.invalid","args":{}
                    }})
            subprocess.check_output(cli + ["setup-code", "--recover"])
            reason = owner.send("auth/begin", {"name":"admin","code":"expired-fixture"}, 400,
                                **display)
            self.assertIn("sudo arivo setup-code --recover", reason["error"])
            self.assertEqual(reason["presentation"]["key"], "server.account.recovery_code")

    def test_owner_changes_require_current_proof_and_revoke_other_sessions(self):
        with serve() as (owner, code, _):
            outsider = Panel(owner.base)
            for verb in ("account", "account-verify", "account-challenge", "account-save"):
                outsider.send("auth/" + verb, {}, 401)
            setup = owner.send("auth/begin", {"name": "admin", "code": code})
            old, new = uuid.uuid4().hex, uuid.uuid4().hex
            owner.token = owner.send("auth/activate", {"method": "password",
                                     "ticket": setup["ticket"], "password": old})["token"]
            outsider.token = outsider.send("auth/login", {"name": "admin", "password": old})["token"]
            self.assertTrue(owner.send("auth/account")["password"])
            proof = {"intent": "password", "password": old}
            owner.send("auth/account-verify", {"intent": "password", "handoff": True}, 400)
            owner.send("auth/account-verify", {"intent": "key-add", "password": old}, 400)
            owner.send("auth/account-challenge", {"intent": "password"}, 400)
            draft = owner.send("auth/account-verify", proof)
            payload = {"new_password": new, "repeat": new, "ticket": draft["ticket"]}
            outsider.send("auth/account-save", payload, 400)
            owner.send("auth/account-save", payload | {"repeat": old}, 400)
            owner.send("auth/account-save", payload | {"new_password": "x", "repeat": "x"}, 400)
            self.assertTrue(owner.send("auth/account-save", payload)["ok"])
            owner.send("auth/account-save", payload, 400)
            self.assertTrue(owner.node("overview")["ts"])
            outsider.node("overview", expected=401)
            outsider.token = None
            outsider.send("auth/login", {"name": "admin", "password": old}, 400)
            outsider.token = outsider.send("auth/login", {"name": "admin", "password": new})["token"]
            self.assertTrue(outsider.send("auth/account")["password"])
            audit = json.dumps(owner.node("security"), ensure_ascii=False)
            self.assertIn("Owner password changed", audit)
            ru = owner.node("security", **{"X-Arivo-Language":"ru"})
            self.assertTrue(any(row.get("display", {}).get("message") == "Пароль владельца изменён"
                                for row in ru["items"]))
            for sensitive in (new, old, draft["ticket"]):
                self.assertNotIn(sensitive, audit)

    def test_enable_and_disable_totp_verifies_both_old_and_new_factors(self):
        with serve() as (owner, code, _):
            password = uuid.uuid4().hex
            setup = owner.send("auth/begin", {"name": "admin", "code": code})
            owner.token = owner.send("auth/activate", {"ticket": setup["ticket"],
                                     "method": "password", "password": password})["token"]
            proposal = owner.send("auth/account-verify", {"intent": "totp-on", "password": password})
            self.assertTrue(proposal["qr"])
            self.assertFalse(owner.send("auth/account")["totp"])
            ticket = {"ticket": proposal["ticket"]}
            owner.send("auth/account-save", ticket | {"otp": "bad"}, 400)
            secret = proposal["secret"]
            if time.time() % 30 > 28:
                time.sleep(2)
            used = code_for(secret, -1)
            owner.send("auth/account-save", ticket | {"otp": used})
            self.assertTrue(owner.send("auth/account")["totp"])
            self.assertNotIn(secret, json.dumps(owner.send("auth/account")))
            Panel(owner.base).send("auth/login", {"name": "admin", "password": password}, 400)
            proof = {"intent": "totp-off", "password": password}
            owner.send("auth/account-verify", proof, 400)
            owner.send("auth/account-verify", proof | {"otp": used}, 400)
            current = owner.send("auth/account-verify", proof | {"otp": code_for(secret)})
            ticket = {"ticket": current["ticket"]}
            owner.send("auth/account-save", ticket, 400)
            owner.send("auth/account-save", ticket | {"confirm": True})
            self.assertFalse(owner.send("auth/account")["totp"])
            self.assertIn("token", Panel(owner.base).send("auth/login", {"name": "admin", "password": password}))
            self.assertNotIn(secret, json.dumps(owner.node("security")))

    def test_build_embeds_only_versioned_ready_catalogs_without_network_or_login(self):
        with serve() as (owner, _, _):
            def asset(path):
                with raw(owner, path, headers={"Accept-Encoding": "gzip"}) as packed:
                    self.assertEqual(packed.status, 200)
                    self.assertEqual(packed.getheader("Content-Encoding"), "gzip")
                    self.assertEqual(packed.getheader("Vary"), "Accept-Encoding")
                    self.assertIn("application/json", packed.getheader("Content-Type"))
                    self.assertIn("script-src 'self'", packed.getheader("Content-Security-Policy"))
                    self.assertRegex(packed.getheader("Cache-Control"), "no-(cache|store)")
                    body = gzip.decompress(packed.read())
                with raw(owner, path) as unpacked:
                    self.assertIsNone(unpacked.getheader("Content-Encoding"))
                    self.assertEqual(unpacked.read(), body)
                return json.loads(body)

            with raw(owner,"/i18n/UNICODE-LICENSE.txt") as license_text:
                self.assertIn(b"UNICODE LICENSE V3",license_text.read())
            registry = asset("/i18n/registry.json")
            revision = registry["version"]
            self.assertRegex(revision, r"^[0-9a-f]{24}$")
            self.assertEqual(registry["defaultLocale"], "en")
            prefix = f"/i18n/{revision}/"
            self.assertIn("updates.available.count", asset(prefix + "contracts.json"))
            for entry in registry["locales"]:
                tag = entry["tag"]
                for group in {g for s in entry["surfaces"] for g in registry["surfaces"][s]}:
                    self.assertTrue(asset(prefix + f"locales/{tag}/{group}.json"))
            for path in ("/i18n/stale/locales/en/shared.json", "/i18n/locales/en/shared.json",
                         prefix + "locales/ru/review.json", prefix + "locales/de/source.json",
                         prefix + "policy.json", prefix + "locales/en/locale.json"):
                with raw(owner, path) as response:
                    self.assertEqual(response.status, 404, path)

    def test_upgrade_fingerprint_and_cache_policy_match_the_binary(self):
        with serve() as (owner, _, _):
            with request.urlopen(request.Request(owner.base + "/healthz", method="HEAD")) as probe:
                version = probe.getheader("X-Arivo-Version")
                self.assertIsNone(probe.getheader("X-Arivo-Instance"))
            with request.urlopen(request.Request(owner.base + "/healthz", method="HEAD",
                                 headers={"X-Arivo-Probe":"1"})) as probe:
                self.assertTrue(uuid.UUID(probe.getheader("X-Arivo-Instance")))
                self.assertRegex(version, r"^\d+\.\d+\.\d+(?:-rc\.[1-9]\d*)?$")
            with raw(owner, "/api/v1/auth/status", b"{}", {"Origin": owner.base}) as resp:
                self.assertEqual(resp.getheader("X-Arivo-Version"), version)
            with request.urlopen(owner.base + "/") as page:
                self.assertIn(f'name="arivo-release" content="{version}"', page.read().decode())
                self.assertRegex(page.getheader("Cache-Control"), "no-(cache|store)")

    def test_stale_browser_must_refresh_before_consuming_totp(self):
        with serve() as (panel, code, _):
            password, secret = panel.enroll(code)
            panel.token = None
            previous = {"Sec-Fetch-Site":"same-origin", "Sec-Fetch-Mode":"cors"}
            login = {"name":"owner", "password":password, "otp":code_for(secret)}
            refused = panel.send("auth/login", login, 409, **previous)
            self.assertIn("F5", refused["error"])
            self.assertNotIn("token", refused)
            current = panel.send("auth/login", login, **(previous | {"X-Arivo-Browser":"1"}))
            self.assertEqual(current["owner"], "owner")
            panel.send("auth/login", login, 400, **(previous | {"X-Arivo-Browser":"1"}))

    def test_audit_shows_real_peer_attempted_login_and_reason_without_secrets(self):
        with serve() as (owner,code,cli):
            enrollment=owner.send('auth/begin',{'name':'owner','code':code})
            secret=enrollment['secret']
            password=uuid.uuid4().hex
            owner.token=owner.send('auth/activate',{'ticket':enrollment['ticket'],'password':password,
                                                   'otp':code_for(secret,-1)})['token']
            req={'name':'unknown-login','password':'restricted-fixture-do-not-log','otp':'010101'}
            owner.send('auth/login',req,400,**{'User-Agent':'Firefox/123 custom-data','X-Forwarded-For':'203.0.113.72'})
            events=owner.node('events')
            self.assertEqual(events[0]['login'],'unknown-login')
            self.assertEqual(events[0]['ip'],'127.0.0.1')
            self.assertEqual(events[0]['client'],'Firefox')
            self.assertEqual(events[0]['outcome'],'failed')
            self.assertIn('username',events[0]['reason'])
            self.assertEqual(events[1]['login'],'owner')
            self.assertEqual(events[1]['outcome'],'done')
            self.assertEqual(events[1]['method'],'Password and 2FA')
            self.assertEqual(events[0]["presentation"], {"key":"server.audit.failed","args":{}})
            self.assertEqual(events[1]["presentation"],
                             {"key":"server.audit.owner","args":{"name":"owner"}})
            for tag, term, method in [("de", "Benutzernamen", "Passwort und 2FA"),
                                      ("ru", "логин", "Пароль и 2FA")]:
                viewed = owner.node("events", **{"X-Arivo-Language":tag})
                self.assertEqual([{k:v for k,v in row.items() if k != "display"} for row in viewed],
                                 [{k:v for k,v in row.items() if k != "display"} for row in events])
                self.assertIn(term, viewed[0]["display"]["reason"])
                self.assertEqual(viewed[1]["display"]["method"], method)
                self.assertEqual(viewed[1]["display"]["message"].split(" · ")[-1], "owner")
            owner.send('auth/login',req | {'name':'owner','otp':'invalid-otp-fixture'},400)
            data=owner.node('security')
            self.assertIn('2FA',data['items'][0]['reason'])
            owner.send('auth/login',req | {'name':'owner','otp':code_for(secret)},400)
            login=owner.node('events')[0]
            self.assertIn('Password',login['reason'])
            summary=owner.node('security-summary')
            self.assertEqual(summary['accepted'],1)
            self.assertEqual(summary['denied'],3)
            owner.node('save-storage',operation(minutes=5))
            rules=owner.node('cleanup-policy')['policy']
            owner.node('save-cleanup',operation(policy=rules|{'mode':'report'}))
            events=owner.node('events')
            self.assertEqual(events[0]['login'],'owner')
            self.assertEqual(events[0]['ip'],'127.0.0.1')
            self.assertEqual(events[0]['presentation']['key'], 'server.clean_run.report_set')
            self.assertIn('reports only',events[0]['message'])
            for tag, hint in [('ru','только отчёт'), ('de','nur Bericht'), ('en','reports only')]:
                item=owner.node('events', **{'X-Arivo-Language':tag})[0]
                self.assertEqual(item['id'], events[0]['id'])
                self.assertEqual(item['message'], events[0]['message'])
                self.assertIn(hint, item['display']['message'])
            for value in (req['password'],password,secret,'invalid-otp-fixture',code,'custom-data','203.0.113.72'):
                self.assertNotIn(value,json.dumps(events))

    def test_password_only_requires_explicit_choice_and_keeps_recovery_secure(self):
        with serve() as (owner, code, cli):
            s = owner.send('auth/begin', {'code':code, 'name':'admin'})
            password = uuid.uuid4().hex
            payload = {'ticket':s['ticket'], 'password':password}
            owner.send('auth/activate', payload, 400)
            owner.send('auth/activate', payload | {'method':'unknown'}, 400)
            owner.send('auth/activate', payload | {'method':'password','password':'short'}, 400)
            owner.send('auth/activate', payload | {'method':'password','otp':'000000'}, 400)
            owner.token = owner.send('auth/activate',payload | {'method':'password'})['token']
            self.assertTrue(owner.node('overview')['ts'])
            state=owner.send('auth/status')
            self.assertTrue(state['password'])
            self.assertFalse(state['totp'] or state['has_key'])
            owner.send('auth/logout')
            owner.token=None
            owner.send('auth/login', {'name':'admin','password':'wrong'},400)
            owner.token=owner.send('auth/login', {'name':'admin','password':password})['token']
            self.assertTrue(owner.node('overview')['ts'])
            recovery=subprocess.check_output(cli + ['setup-code','--recover'],text=True).strip()
            other=Panel(owner.base)
            new_password,_=other.enroll(recovery)
            self.assertTrue(other.send("auth/status")["totp"])
            owner.node('overview',expected=401)
            owner.send('auth/login',{'name':'owner','password':new_password,'method':'password'},400)

    def test_tab_header_and_httponly_cookie_are_both_required_independent_of_other_ports(self):
        with serve() as (p,code,_):
            s=p.send('auth/begin',{'name':'owner','code':code})
            body=json.dumps({'ticket':s['ticket'],'method':'password','password':uuid.uuid4().hex}).encode()
            with raw(p,'/api/v1/auth/activate',body,{'X-Arivo-Browser':'1'}) as r:
                self.assertEqual(r.status,200)
                cookie=r.getheader('Set-Cookie')
                self.assertIn("HttpOnly",cookie)
                self.assertIn("SameSite=Strict",cookie)
                self.assertIn("Path=/api/v1/",cookie)
                p.token=json.load(r)['token']
            self.assertNotIn(p.token,cookie)
            headers={'Cookie':cookie.split(';')[0]}
            denied = p.node("overview", expected=401)
            self.assertEqual(denied["error"], "Sign in to continue")
            self.assertEqual(denied["presentation"], {"key": "server.api.unauthorized", "args": {}})
            for tag, text in [("ru", "Требуется вход"), ("de", "Bitte melden Sie sich an")]:
                reply = p.node("overview", expected=401, **{"X-Arivo-Language": tag})
                self.assertEqual(reply["error"], text)
                self.assertEqual(reply["presentation"], denied["presentation"])
            with raw(p,'/api/v1/nodes/local/overview',b'{}',headers,session=False) as r:
                self.assertEqual(r.status,401)
            p.node('overview',expected=401,Cookie=headers['Cookie']+'modified')
            self.assertEqual(p.send('auth/status',**headers)['session']['owner'],'owner')
            other=Panel(p.base.replace('127.0.0.1','localhost'))
            other.token=p.token
            self.assertNotIn('session',other.send('auth/status',**headers))
            self.assertTrue(p.node('overview', **headers)['ts'])
            with raw(p,'/api/v1/auth/logout',b'{}',{'X-Arivo-Browser':'1', **headers}) as r:
                self.assertIn("Max-Age=0",r.getheader('Set-Cookie'))
            p.node('overview',expected=401,**headers)

    def test_scoped_browser_path_is_bound_to_the_tab_and_cleared_on_logout(self):
        with serve() as (p,code,_):
            step=p.send("auth/begin",{"name":"owner","code":code})
            body=json.dumps({"ticket":step["ticket"],"method":"password","password":uuid.uuid4().hex}).encode()
            client={"X-Arivo-Browser":"1","X-Arivo-Scoped":"1"}
            with raw(p,"/api/v1/auth/activate",body,client) as r:
                self.assertEqual(r.status,200)
                cookie=r.getheader("Set-Cookie")
                issued=json.load(r)
                p.token=issued["token"]
                prefix="/api/v1/tab/"+issued["scope"]+"/"
                self.assertNotIn(p.token,prefix)
                self.assertIn("Path="+prefix,cookie)
            client["Cookie"]=cookie.split(";")[0]
            with raw(p,prefix+"nodes/local/overview",b"{}",client) as r:
                self.assertEqual(200,r.status)
            with raw(p,"/api/v1/tab/other/nodes/local/overview",b"{}",client) as r:
                self.assertEqual(401,r.status)
            with raw(p,prefix+"nodes/local/overview",b"{}",client,session=False) as r:
                self.assertEqual(401,r.status)
            with raw(p,prefix+"auth/logout",b"{}",client) as r:
                self.assertEqual(200,r.status)
                self.assertIn("Max-Age=0",r.getheader("Set-Cookie"))
                self.assertIn("Path="+prefix,r.getheader("Set-Cookie"))
            with raw(p,prefix+"nodes/local/overview",b"{}",client) as r:
                self.assertEqual(401,r.status)

    def test_daily_summary_cannot_outlive_the_last_connected_destination(self):
        import sqlite3
        with serve() as (p,code,cli):
            p.enroll(code)
            second = uuid.uuid4().hex
            with sqlite3.connect(Path(cli[2]) / "arivo.sqlite") as db:
                db.execute("INSERT INTO kv(k,v) VALUES(?,?)", ("device:"+second,json.dumps(
                    dict(id=second,name="Second",fingerprint="test",control=False,updates=False,created=int(time.time())))))
            p.send('panel/rules-set',{'rules':{'daily':True}},400)
            p.send('panel/rules-set',{'rules':{'daily':True,'routes':{'summary':['webhook']}}},400)
            p.send('panel/channel-set',{'channel':'webhook','config':{'enabled':True,'secret':'https://example.invalid/test-only'}})
            p.send('panel/rules-set',{'rules':{'daily':True,'routes':{'summary':[]}}},400)
            for node in ['local',second]:
                p.send('panel/rules-set',{'node':node,'rules':{'daily':True,'routes':{'summary':['webhook']},
                    'hour': (time.gmtime().tm_hour+5)%24}})
                self.assertTrue(p.send('panel/channels',{'node':node})['rules']['daily'])
            p.send('panel/rules-set',{'node':uuid.uuid4().hex,'rules':{'daily':True,'routes':{'summary':['webhook']}}},400)
            p.send('panel/channel-set',{'channel':'webhook','config':{'enabled':False}})
            for node in ['local',second]:
                rules=p.send('panel/channels',{'node':node})['rules']
                self.assertFalse(rules['daily'])
                self.assertEqual(rules['routes']['summary'],[])


class OwnerLifecycle(unittest.TestCase):
    def test_recovery_revokes_other_devices_and_expires_old_credentials(self):
        with serve() as (owner, code, cli):
            password, secret = owner.enroll(code)
            second = Panel(owner.base)
            result = second.send("auth/login", {"name": "owner", "password": password, "otp": code_for(secret)})
            second.token = result["token"]
            self.assertEqual(len(second.send("panel/nodes")), 1)
            recovery = subprocess.check_output(cli + ["setup-code", "--recover"], text=True).strip()
            replacement = Panel(owner.base)
            replacement.enroll(recovery)
            owner.node("overview", expected=401)
            second.node("overview", expected=401)
            replacement.send("auth/login", {"name": "owner", "password": password, "otp": code_for(secret)}, 400)
            self.assertTrue(replacement.node("overview")["ts"])


if __name__ == "__main__":
    run_scenarios()
