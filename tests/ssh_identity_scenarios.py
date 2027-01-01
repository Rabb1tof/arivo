"""HTTPS loopback and an optional synthetic broker. No host configuration or remote targets."""
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import hashlib
import json
from pathlib import Path
import secrets
import socket
import sqlite3
import ssl
import subprocess
import tempfile
import time
import unittest
import uuid
from urllib import request

from control_scenarios import machine, policy
from http_scenarios import BINARY, raw, run_scenarios, serve
from http_smoke import Panel
from lab_ssh_https import signed_in, trusted_loopback


def public_key():
    # Keep the client files separate from the server's private home.
    with tempfile.TemporaryDirectory(prefix="arivo-public-client-") as directory:
        keyfile = Path(directory) / "client"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-f", str(keyfile),
                        "-C", "removed-comment", "-N", ""], check=True, timeout=15)
        key = keyfile.with_suffix(".pub").read_text().strip()
    fingerprint = "SHA256:" + base64.b64encode(
        hashlib.sha256(base64.b64decode(key.split()[1])).digest()).decode().rstrip("=")
    return dict(key=key, fingerprint=fingerprint)


@contextmanager
def local_https(*extra):
    with tempfile.TemporaryDirectory(prefix="arivo-identity-") as home, \
            trusted_loopback(Path(home)) as (cert, key):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            listen = "127.0.0.1:" + str(sock.getsockname()[1])
        cmd = [BINARY, "--home", home]
        base = "https://" + listen
        code = subprocess.check_output(cmd + ["setup-code"], text=True).strip()
        app = subprocess.Popen(cmd + ["serve", "--listen", listen, "--origin", base,
                                      "--cert", cert, "--key", key, *extra], stdin=subprocess.DEVNULL,
                               stdout=subprocess.DEVNULL)
        try:
            yield signed_in(base, code), Path(home)
        finally:
            app.terminate()
            app.wait(timeout=10)


class SshIdentity(unittest.TestCase):
    def test_guest_may_only_submit_one_public_key_for_review(self):
        # Reproduce running after other HTTP tests even in isolation. A cached
        # context from before the certificate was issued cannot validate it.
        cached = request.build_opener(request.ProxyHandler({}),
                                      request.HTTPSHandler(context=ssl.create_default_context()))
        self.addCleanup(request.install_opener, request._opener)
        request.install_opener(cached)
        path = "panel/ssh-identities"
        with local_https() as (owner, home):
            limited = owner.send("panel/api-keys", dict(action="create", name="profile-reader",
                                                        policy=policy()))
            machine(owner, limited["token"], "control/nodes/local/ssh-key-plan", {}, 403)
            invited = owner.send("panel/team", dict(action="invite", name="reader",
                                 role="viewer", policy=policy()))
            reader = Panel(owner.base)
            reader.token = reader.send("auth/join", dict(name="reader", code=invited["code"],
                                       password=secrets.token_urlsafe(24)))["token"]
            # Login settings must remain personal owner operations even for
            # an authenticated member or a key with access to this server.
            for op in ("ssh-config", "ssh-config-plan", "ssh-config-apply",
                       "ssh-config-confirm", "ssh-config-revert"):
                request_data = dict(verify_user="operator", changes=dict(publickey=False))
                reader.send("nodes/local/"+op, request_data, 403)
                machine(owner, limited["token"], "control/nodes/local/"+op, request_data, 403)

            body = public_key()
            key, fingerprint = body["key"], body["fingerprint"]
            own = reader.send(path, dict(action="save", name="client", **body))
            self.assertEqual(own["login"], "reader")
            self.assertEqual(own["member"], invited["member"]["id"])
            self.assertEqual(owner.send(path, dict(action="list"))["keys"], [])
            expected = dict(node="local", user="reviewer")
            options = dict(action="options", **expected)
            self.assertEqual(owner.send(path, options)["keys"], [own])
            reader.send(path, options, 400)
            reader.send(path, dict(action="invite", name="denied", **expected), 400)
            reader.send(path, dict(action="remove", id=own["id"], fingerprint=fingerprint))
            proposal = owner.send(path, dict(action="invite", name="review", **expected))
            recipient = Panel(owner.base)
            token = proposal["token"]
            lookup = dict(action="inspect", token=token)
            recipient.send(path, options, 401)
            recipient.send("auth/ssh-offer", lookup, 403, Origin="https://unrelated.invalid")
            self.assertEqual(recipient.send("auth/ssh-offer", lookup)["user"], "reviewer")
            send = dict(action="submit", token=token, **body)
            recipient.send("auth/ssh-offer", send | {"privateKey": "not-acceptable"}, 400)
            recipient.send("auth/ssh-offer", send | {"key": "-----BEGIN PRIVATE KEY-----"}, 400)

            def submit(_):
                with raw(recipient, "/api/v1/auth/ssh-offer", json.dumps(send).encode(),
                         headers={"Origin": owner.base}, session=False) as response:
                    return response.status

            with ThreadPoolExecutor(max_workers=2) as pool:
                self.assertEqual(sorted(pool.map(submit, [0, 1])), [200, 400])
            recipient.send("auth/ssh-offer", lookup, 400)
            offered = owner.send(path, options)["keys"]
            self.assertEqual(len(offered), 1)
            self.assertEqual(offered[0]["fingerprint"], fingerprint)
            self.assertTrue(offered[0]["submitted"])
            self.assertEqual(owner.send(path, options | {"user": "other"})["keys"], [])
            self.assertEqual(owner.send(path, dict(action="assignments"))["assignments"], [])
            with sqlite3.connect(home / "arivo.sqlite") as db:
                self.assertFalse(db.execute("SELECT 1 FROM kv WHERE instr(v,?)>0 OR instr(v,?)>0",
                                            (token, "removed-comment")).fetchone())
                self.assertFalse(db.execute("SELECT 1 FROM events WHERE instr(message,?)>0 OR instr(message,?)>0",
                                            (token, key.split()[1])).fetchone())
            owner.send(path, dict(action="cancel", id=proposal["id"]))
            self.assertEqual(owner.send(path, options)["keys"], [])
        self.assertIs(request._opener, cached)

    def test_lost_assignment_and_revoke_replies_use_only_exact_live_key_reads(self):
        # The broker fixture records the effect then drops the affirmative
        # reply. All later requests must be reads, never a repeated grant.
        from automation_scenarios import FakeExecutor

        directory = "panel/ssh-identities"
        endpoint = "panel/ssh-identity-review"
        with tempfile.TemporaryDirectory(prefix="arivo-ssh-review-") as folder:
            engine = FakeExecutor()
            ordinary = engine.response
            calls = []
            key_id = str(uuid.uuid4())
            state = {"user": "reviewer", "uid": 1550, "key_management": True, "keys": []}
            public = public_key()
            replacement = public_key()
            rotated_id = str(uuid.uuid4())

            def response(msg):
                if msg["op"] == "network" and msg.get("action") == "network-rollback-log":
                    return []
                if msg["op"] != "ssh_access":
                    return ordinary(msg)
                action, data = msg["action"], msg["data"]
                calls.append(action)
                if data["user"] != "reviewer":
                    raise ValueError("unexpected account")
                if action == "ssh-admin-access":
                    return state
                if action == "ssh-key-plan":
                    return dict(user="reviewer", uid=1550, assignment=data["assignment"],
                                fingerprint=public["fingerprint"], action=data["action"],
                                prepared=int(time.time()), plan="read-only-check")
                if action != "ssh-key-apply":
                    raise ValueError("unexpected SSH operation")
                if data["action"] == "grant":
                    if not data["key"].startswith("ssh-ed25519 "):
                        raise ValueError("missing public key")
                    state["keys"] = [dict(id=key_id, name=data["name"], expires=data["expires"],
                                          assignment=data["assignment"], replaces=None,
                                          fingerprint=public["fingerprint"])]
                elif data["action"] == "rotate":
                    state["keys"].append(dict(id=rotated_id, name=data["name"], expires=data["expires"],
                                              assignment=data["assignment"], replaces=data["id"],
                                              fingerprint=replacement["fingerprint"]))
                elif data["action"] == "revoke":
                    state["keys"] = [row for row in state["keys"] if row["id"] != data["id"]]
                raise ValueError("controlled missing receipt")

            engine.response = response
            socket_path = str(Path(folder) / "broker.socket")
            server = engine.start(socket_path)
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
            with local_https("--broker", socket_path) as (owner, home):
                offer = owner.send(directory, dict(action="invite", name="Notebook",
                                                  node="local", user="reviewer"))
                Panel(owner.base).send("auth/ssh-offer", dict(action="submit", token=offer["token"], **public))
                grant = dict(action="grant", user="reviewer", recovery="backup",
                             name=offer["name"], expires=int(time.time())+3600, sources=[],
                             identity_id=offer["id"], identity_fingerprint=public["fingerprint"])

                def lose(payload):
                    plan = owner.node("ssh-key-plan", payload)
                    operation_id = str(uuid.uuid4())
                    approved = dict(**payload, request_id=operation_id, confirm=True,
                                    verified_access=True, prepared=plan["prepared"], plan=plan["plan"])
                    owner.node("ssh-key-apply", approved, 400)
                    # Retry with a fresh UUID as well as a duplicate request.
                    owner.node("ssh-key-apply", approved, 400)
                    owner.node("ssh-key-apply", approved | {"request_id": str(uuid.uuid4())}, 400)
                    return dict(action="check", request_id=operation_id)

                def assignments():
                    return owner.send(directory, {"action": "assignments"})

                read = lose(grant)
                self.assertEqual(calls, ["ssh-key-plan", "ssh-key-apply"])
                stored = assignments()
                self.assertEqual(stored["assignments"], [])
                self.assertEqual(stored["pending"][0]["assignment"], offer["id"])
                self.assertEqual(stored["pending"][0]["request_id"], read["request_id"])
                links = owner.send(directory, {"action": "invitations"})
                self.assertEqual(links["invitations"], [])
                self.assertEqual(links["pending_invites"], stored["pending"])
                self.assertEqual(owner.send(directory, {"action": "list"})["pending"], [])
                limited = owner.send("panel/api-keys", dict(action="create", name="ssh-guest", policy=policy()))
                machine(owner, limited["token"], "control/panel/ssh-identity-review", read, 403)
                offered = owner.send("panel/team", dict(action="invite", name="reader",
                                                        role="viewer", policy=policy()))
                reader = Panel(owner.base)
                reader.token = reader.send("auth/join", dict(name="reader", code=offered["code"],
                                           password=secrets.token_urlsafe(24)))["token"]
                reader.send(endpoint, read, 403)
                reader.send(endpoint, read | dict(action="dismiss", fingerprint=public["fingerprint"], confirm=True), 403)
                self.assertEqual(reader.send(directory, {"action": "list"})["pending"], [])
                self.assertEqual(calls, ["ssh-key-plan", "ssh-key-apply"])
                with sqlite3.connect(home / "arivo.sqlite") as db:
                    receipt, = db.execute("SELECT v FROM kv WHERE k=?", ("ssh-pending:"+read["request_id"],)).fetchone()
                    for value in (public["key"].split()[1], offer["token"], "read-only-check",
                                  "verified_access", "sources"):
                        self.assertNotIn(value, receipt)
                owner.send(endpoint, read | {"node": "another"}, 400)
                item, = state["keys"]
                state["keys"] = None
                self.assertEqual(owner.send(endpoint, read)["state"], "unconfirmed")
                for invalid in ([], [item, item], [item | {"id": "invalid"}],
                                [item | {"assignment": str(uuid.uuid4())}],
                                [item | {"expires": 0}], [item | {"name": "other"}],
                                [item | {"fingerprint": "another"}]):
                    state["keys"] = invalid
                    self.assertEqual(owner.send(endpoint, read)["state"], "unconfirmed")
                state["keys"] = [item]
                state["user"] = "other"
                self.assertEqual(owner.send(endpoint, read)["state"], "unconfirmed")
                state["user"] = "reviewer"
                self.assertEqual(owner.send(endpoint, read)["state"], "confirmed")
                owner.send(endpoint, read, 400)
                active = assignments()
                self.assertEqual(active["pending"], [])
                self.assertEqual(active["assignments"][0]["id"], key_id)
                self.assertTrue(active["assignments"][0]["invited"])
                self.assertEqual(calls.count("ssh-key-apply"), 1)

                rotate = lose(dict(action="rotate", user="reviewer", recovery="backup", id=key_id,
                                   name="Exchange", expires=grant["expires"], sources=[], key=replacement["key"]))
                other = state["keys"][1]
                state["keys"] = [item, other | {"replaces": str(uuid.uuid4())}]
                self.assertEqual(owner.send(endpoint, rotate)["state"], "unconfirmed")
                state["keys"] = [item, other]
                self.assertEqual(owner.send(endpoint, rotate)["state"], "confirmed")
                self.assertEqual({row["id"] for row in assignments()["assignments"]}, {key_id, rotated_id})

                revoke = lose(dict(action="revoke", user="reviewer", recovery="backup", id=key_id))
                state["keys"] = [item]
                self.assertEqual(owner.send(endpoint, revoke)["state"], "unconfirmed")
                state["keys"] = None
                self.assertEqual(owner.send(endpoint, revoke)["state"], "unconfirmed")
                state["keys"] = [other]
                state["partial"] = True
                self.assertEqual(owner.send(endpoint, revoke)["state"], "unconfirmed")
                state["partial"] = False
                state["uid"] = 1551
                self.assertEqual(owner.send(endpoint, revoke)["state"], "unconfirmed")
                self.assertEqual(len(assignments()["assignments"]), 2)
                state["uid"] = 1550
                self.assertEqual(owner.send(endpoint, revoke)["state"], "confirmed")
                final = assignments()
                self.assertEqual([row["id"] for row in final["assignments"]], [rotated_id])
                self.assertEqual(final["pending"], [])
                self.assertEqual(calls.count("ssh-key-apply"), 3)
                self.assertEqual(calls.count("ssh-key-plan"), 3)
                self.assertTrue(set(calls) <= {"ssh-key-plan", "ssh-key-apply", "ssh-admin-access"})

    def test_policy_apply_lost_on_the_agent_returns_unknown_and_preserves_a_readable_trial(self):
        from agent_scenarios import agent, join
        from automation_scenarios import FakeExecutor, DROP_REPLY

        calls = []
        port_requests = []
        change = {
            "port": 2267,
            "socket": False,
            "manual_firewall": True,
            "source": "/etc/ssh/sshd_config.d/site.conf",
        }

        class Auth(FakeExecutor):
            def response(self, msg):
                if msg["op"] != "ssh_access":
                    return super().response(msg)
                action = msg["action"]
                calls.append(action)
                if "port" in msg["data"].get("changes", {}):
                    port_requests.append(msg["data"])
                    if action == "ssh-config-plan":
                        return {"port_change": change, "plan": "2" * 64, "changes": ["port"]}
                    if action == "ssh-config-apply":
                        return {"pending": {"verified": False}, "settings": {"port": 2267}}
                    raise ValueError("unexpected port operation")
                if action == "ssh-config-plan":
                    return dict(verify_password=True, plan="1"*64, changes=["fixture"])
                if action == "ssh-config-apply":
                    return DROP_REPLY
                if action == "ssh-config":
                    return dict(pending=dict(verify_user="operator", verify_password=True))
                raise ValueError("unexpected SSH operation")

        with ExitStack() as stack:
            home = Path(stack.enter_context(tempfile.TemporaryDirectory()))
            sock = str(home / "test.sock")
            server = Auth().start(sock)
            stack.callback(server.server_close)
            stack.callback(server.shutdown)
            panel, _ = stack.enter_context(local_https())
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                address = "127.0.0.1:"+str(s.getsockname()[1])
            invite = panel.send("panel/invite", dict(name="auth-test", address=address,
                                local=True, control=True, updates=False))
            join(home, invite["code"], "--control")
            stack.enter_context(agent(home, "--broker", sock))
            for _ in range(160):
                node = next((v for v in panel.send("panel/nodes")
                             if not v["local"] and v.get("online")), None)
                if node:
                    break
                time.sleep(.1)
            self.assertIsNotNone(node)
            base = "nodes/"+node["id"]+"/"
            # Acknowledging a network check must reach this specific agent.
            # No browser-only settings, shell command or source path are sent back.
            proposed = {"verify_user": "root", "changes": {"port": 2267}}
            preview = panel.send(base + "ssh-config-plan", proposed)
            self.assertEqual(preview["port_change"], change)
            command = {
                **proposed,
                "request_id": str(uuid.uuid4()),
                "plan": preview["plan"],
                "confirm": True,
                "verified_network": True,
            }
            applied = panel.send(base + "ssh-config-apply", command)
            self.assertEqual(applied["settings"]["port"], 2267)
            self.assertFalse(applied["pending"]["verified"])
            self.assertEqual(calls, ["ssh-config-plan", "ssh-config-apply"])
            self.assertEqual(port_requests[0], proposed)
            self.assertEqual(
                {k: v for k, v in port_requests[1].items() if k != "request_id"},
                {k: v for k, v in command.items() if k != "request_id"},
            )
            calls.clear()
            args = dict(verify_user="operator", changes=dict(publickey=False))
            plan = panel.send(base+"ssh-config-plan", args)
            self.assertTrue(plan["verify_password"])
            body = dict(**args, request_id=str(uuid.uuid4()), plan=plan["plan"], confirm=True)
            result = panel.send(base+"ssh-config-apply", body, 400)
            self.assertEqual(result["state"], "unknown")
            current = panel.send(base+"ssh-config")
            self.assertTrue(current["pending"]["verify_password"])
            self.assertEqual(calls, ["ssh-config-plan", "ssh-config-apply", "ssh-config"])

    def test_http_does_not_accept_profile_keys_or_offers(self):
        with serve() as (owner, code, _):
            owner.enroll(code)
            owner.send("panel/ssh-identities", {"action": "list"}, 403)
            owner.send("panel/ssh-identity-review", {"action": "check"}, 403)
            owner.send("auth/ssh-offer", {"action": "inspect"}, 403)
            for op in ("ssh-password-plan", "ssh-password-apply", "ssh-key-plan", "ssh-key-apply",
                       "ssh-config-plan", "ssh-config-apply", "ssh-config-confirm", "ssh-mfa-apply", "ssh-terminal-open", "ssh-terminal-io",
                       "ssh-protection-apply", "ssh-session-apply"):
                denied = owner.node(op, {}, 403)
                self.assertIn("HTTPS", denied["error"])
            self.assertTrue(owner.node("overview").get("host"))


if __name__ == "__main__":
    run_scenarios()
