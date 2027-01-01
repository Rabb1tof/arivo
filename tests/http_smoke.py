"""Black-box checks with a throwaway owner. Never contacts a VPS."""
import base64
import hashlib
import hmac
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import sys
import tempfile
import time
from urllib import error, request
from ci_timing import measure


def code_for(secret, offset=0):
    step = int(time.time()) // 30 + offset
    message = struct.pack(">Q", step)
    mac = hmac.new(base64.b32decode(secret), message, hashlib.sha1).digest()
    start = mac[-1] & 15
    bits = struct.unpack(">I", mac[start:start + 4])[0] & 0x7FFFFFFF
    return f"{bits % 1_000_000:06d}"


class Panel:
    def __init__(self, base):
        self.base = base
        self.token = None

    @measure("http")
    def send(self, path, body=None, expected=200, **extra):
        headers = {"Content-Type": "application/json", "X-Arivo": "1", "Origin": self.base}
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        req = request.Request(self.base + "/api/v1/" + path,
                              data=json.dumps(body or {}).encode(), headers=headers | extra)
        try:
            resp = request.urlopen(req, timeout=150)
        except error.HTTPError as ex:
            resp = ex
        with resp:
            if resp.status != expected:
                details = json.load(resp).get("error") if resp.status >= 400 else "unexpected success"
                raise AssertionError((path, resp.status, expected, details))
            return json.load(resp) if resp.status != 304 else None

    def node(self, op, body=None, expected=200, **kw):
        action = body.get("action") if op == "lifecycle" and isinstance(body, dict) else op
        kind = {"deploy": "launch", "start": "launch", "restart": "launch",
                "stop": "stop", "remove-instance": "stop"}.get(action) if isinstance(action, str) else None
        if isinstance(op, str) and op.startswith("backup-"):
            kind = "backup"
        with measure(kind):
            return self.send("nodes/local/" + op, body, expected, **kw)

    def enroll(self, code):
        data = {"name": "owner", "code": code}
        s = self.send("auth/begin", data)
        self.send("auth/begin", data, 400)
        password = secrets.token_urlsafe(24)
        # Reserve the current step for the immediate sign-in check. Avoid
        # crossing a step while submitting the previous valid code.
        remaining = 30 - time.time() % 30
        if remaining < 1:
            time.sleep(remaining + .05)
        otp = code_for(s["secret"], -1)
        payload = {"password": password, "ticket": s["ticket"], "otp": otp}
        r = self.send("auth/activate", payload)
        self.token = r["token"]
        self.send("auth/activate", payload, 400)
        return password, s["secret"]

    def stream(self, path="stream"):
        req = request.Request(self.base + "/api/v1/nodes/local/" + path,
                              headers={"X-Arivo": "1", "Authorization": "Bearer " + self.token})
        return request.urlopen(req, timeout=10)


def run(binary):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix="arivo-test-") as home:
        panel = Panel("http://127.0.0.1:" + str(port))
        command = [str(binary), "--home", home]
        code = subprocess.check_output(command + ["setup-code"], text=True).strip()
        app = subprocess.Popen(command + ["serve", "--listen", "127.0.0.1:" + str(port)])
        try:
            for _ in range(100):
                try:
                    with request.urlopen(panel.base + "/healthz", timeout=1) as resp:
                        assert resp.read() == b"ok"
                    break
                except error.URLError:
                    if app.poll() is not None:
                        raise AssertionError("Server startup failed")
                    time.sleep(0.05)
            with request.urlopen(panel.base + "/") as resp:
                assert b"/app.js" in resp.read()
                assert "frame-ancestors 'none'" in resp.headers["content-security-policy"]
            panel.node("overview", expected=401)
            panel.send("auth/status", expected=403, Origin="https://unrelated.invalid")
            assert not panel.send("auth/status")["registered"]
            password, secret = panel.enroll(code)
            registered = panel.send("auth/status")
            assert registered["registered"] and not registered["activation"]
            assert "secret" not in registered
            assert not registered["passkey"]
            print("ok  http_owner_activation_and_origin")
            time.sleep(1.2)
            result = panel.node("overview")
            assert result["host"]["total"] > 0 and result["uptime"] > 0
            assert result["cpu"] is not None and 0 <= result["cpu"] <= 100
            assert panel.node("history", {"range": 3600})[-1]["ts"] >= result["ts"]
            panel.node("history", {"range": -60}, expected=400)
            assert panel.node("usage")["subscribers"] == 0
            with panel.stream() as stream:
                assert stream.headers.get_content_type() == "text/event-stream"
                first = next(json.loads(line[5:]) for line in stream if line.startswith(b"data:"))
                assert first["host"]["name"] == result["host"]["name"]
                assert panel.node("usage")["subscribers"] == 1
            print("ok  http_real_linux_history_and_stream")
            panel.send("auth/logout")
            panel.node("overview", expected=401)
            login = {"name": "owner", "password": password, "otp": code_for(secret)}
            panel.token = panel.send("auth/login", login)["token"]
            panel.send("auth/login", login, 400)
            assert panel.node("events")[0]["kind"] == "security"
            panel.send("auth/logout", {"all": True})
            panel.node("overview", expected=401)
            print("ok  http_totp_replay_and_logout")
        finally:
            app.terminate()
            app.wait(timeout=10)
        assert app.returncode == 0
        assert subprocess.run(command + ["setup-code"], stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL).returncode != 0


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve())
