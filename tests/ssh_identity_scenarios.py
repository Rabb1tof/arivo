"""HTTPS on loopback only. No broker, system changes or remote destinations."""
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import secrets
import socket
import sqlite3
import ssl
import subprocess
import tempfile
import unittest
from urllib import request

from control_scenarios import machine, policy
from http_scenarios import BINARY, raw, run_scenarios, serve
from http_smoke import Panel
from lab_ssh_https import signed_in, trusted_loopback


@contextmanager
def local_https():
    with tempfile.TemporaryDirectory(prefix="arivo-identity-") as home, \
            trusted_loopback(Path(home)) as (cert, key):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            listen = "127.0.0.1:" + str(sock.getsockname()[1])
        cmd = [BINARY, "--home", home]
        base = "https://" + listen
        code = subprocess.check_output(cmd + ["setup-code"], text=True).strip()
        app = subprocess.Popen(cmd + ["serve", "--listen", listen, "--origin", base,
                                      "--cert", cert, "--key", key], stdin=subprocess.DEVNULL,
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
            # Keep the client files separate from the server's private home.
            with tempfile.TemporaryDirectory(prefix="arivo-public-client-") as directory:
                keyfile = Path(directory) / "client"
                subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-f", str(keyfile),
                                "-C", "removed-comment", "-N", ""], check=True, timeout=15)
                key = keyfile.with_suffix(".pub").read_text().strip()
            fingerprint = "SHA256:" + base64.b64encode(
                hashlib.sha256(base64.b64decode(key.split()[1])).digest()).decode().rstrip("=")
            body = dict(key=key, fingerprint=fingerprint)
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

    def test_http_does_not_accept_profile_keys_or_offers(self):
        with serve() as (owner, code, _):
            owner.enroll(code)
            owner.send("panel/ssh-identities", {"action": "list"}, 403)
            owner.send("auth/ssh-offer", {"action": "inspect"}, 403)


if __name__ == "__main__":
    run_scenarios()
