"""Verify the extra HTTPS origin while localhost stays available. Disposable Linux only."""

import hashlib
import http.client
import json
import os
import re
import secrets
import socket
import ssl
import subprocess
import time
from urllib import request

from http_smoke import Panel
from lab_services import require_guest, root

LOCAL = "http://127.0.0.1:8731"


def endpoint():
    links = root("arivo", "lan", "--status")
    ip, port = re.search(r"https://([0-9.]+):(\d+)", links).groups()
    with request.urlopen(LOCAL + "/lan.crt", timeout=8) as r:
        pem = r.read().decode()
    assert "PRIVATE" not in pem
    der = ssl.PEM_cert_to_DER_cert(pem)
    fingerprint = hashlib.sha256(der).hexdigest().upper()
    assert fingerprint in links
    with request.urlopen(LOCAL + "/lan-ca.crt", timeout=8) as r:
        authority = r.read().decode()
        assert r.headers.get("Cache-Control") == "no-store"
    assert "PRIVATE" not in authority and authority != pem
    ca_hash = hashlib.sha256(ssl.PEM_cert_to_DER_cert(authority)).hexdigest().upper()
    assert ca_hash in links
    return ip, int(port), ssl.create_default_context(cadata=authority), fingerprint


class Client:
    def __init__(self, address, alias=None):
        self.ip, self.port, self.context, self.fingerprint = address
        self.host = alias or self.ip
        self.authority = f"{self.host}:{self.port}"
        self.origin = "https://" + self.authority
        self.headers = {
            "X-Arivo": "1",
            "X-Arivo-Browser": "1",
            "Content-Type": "application/json",
            "Origin": self.origin,
        }

    def send(self, path, body=None, expected=200, **other):
        conn = http.client.HTTPSConnection(self.host, self.port, timeout=12, context=self.context)
        try:
            # Simulate the Windows TCP mapping without modifying the host network.
            sock = socket.create_connection((self.ip, self.port), timeout=10)
            conn.sock = self.context.wrap_socket(sock, server_hostname=self.host)
            assert (
                hashlib.sha256(conn.sock.getpeercert(binary_form=True)).hexdigest().upper()
                == self.fingerprint
            )
            conn.request("POST", "/api/v1/" + path, json.dumps(body or {}), self.headers | other)
            response = conn.getresponse()
            assert response.status == expected, (path, response.status, expected)
            cookie = response.getheader("Set-Cookie")
            if cookie and "Max-Age=0" not in cookie:
                assert "Secure" in cookie and "HttpOnly" in cookie and "SameSite=Strict" in cookie
                self.headers["Cookie"] = cookie.split(";", 1)[0]
            return json.load(response)
        finally:
            conn.close()


def main():
    require_guest()
    first = endpoint()
    remote = Client(first)
    assert remote.port == 8731
    for tag, label in (("en", "Panel on the local network"), ("ru", "Панель в локальной сети"),
                       ("de", "Oberfläche im lokalen Netzwerk")):
        links = root("arivo", "lan", "--status", "--language", tag)
        assert label in links and f"https://{remote.authority}" in links
        assert remote.fingerprint in links
    print("ok  LAN language changes preserve the verified address and certificate")
    assert remote.send("auth/status")["activation"]
    assert not remote.send("auth/status")["passkey"]
    remote.send("auth/status", expected=403, Host="other.local:8731")
    remote.send("auth/status", expected=403, Origin="https://example.test")
    local = Panel(LOCAL)
    local.send("auth/status", expected=403, Host=remote.authority, Origin=remote.origin)
    setup = remote.send("auth/begin", {"code": root("arivo", "setup-code"), "name": "test-owner"})
    password = secrets.token_urlsafe(24)
    start = remote.send(
        "auth/activate", {"ticket": setup["ticket"], "password": password, "method": "password"}
    )
    remote.headers["Authorization"] = "Bearer " + start["token"]
    assert remote.send("auth/status")["session"]["owner"] == "test-owner"
    assert remote.send("nodes/local/overview")["host"]["cores"] > 0
    assert remote.send("nodes/local/events")[0]["ip"] == remote.ip
    remote.send("nodes/local/overview", expected=401, Cookie="")
    remote.send("auth/logout")
    remote.send("nodes/local/overview", expected=401)
    print("ok  default_install_private_https_activation_password_login_cookie_and_ip")
    if (
        os.environ.get("ARIVO_INSTALLED_UI") == "yes"
        and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    ):
        with request.urlopen(LOCAL + "/lan.crt", timeout=10) as r:
            public = r.read().decode()
        subprocess.run(
            ["node", "tests/lan_browser.cjs"],
            input=json.dumps(
                {"certificate": public, "origin": remote.origin, "password": password}
            ),
            text=True,
            timeout=100,
            check=True,
        )
    root("systemctl", "restart", "arivo")
    for _ in range(60):
        try:
            with request.urlopen(LOCAL + "/healthz", timeout=2) as r:
                if r.read() == b"ok":
                    break
        except OSError:
            time.sleep(0.2)
    assert endpoint()[3] == first[3]
    assert (
        subprocess.run(
            ["sudo", "-n", "arivo", "lan", "--host", "203.0.113.1"],
            capture_output=True,
            timeout=10,
            check=False,
        ).returncode
        != 0
    )
    assert endpoint()[3] == first[3]
    alias = "192.168.201.23" if remote.ip != "192.168.201.23" else "10.5.0.99"
    links = root("arivo", "lan", "--host", alias)
    assert f"https://{alias}:8731" in links
    changed = endpoint()
    assert first[3] != changed[3]
    other = Client(changed, alias)
    credentials = {"name": "test-owner", "password": password}
    other.headers["Authorization"] = "Bearer " + other.send("auth/login", credentials)["token"]
    assert other.send("auth/status")["session"]["owner"] == "test-owner"
    native = Client(changed)
    native.headers = other.headers | {"Origin": native.origin}
    native.send("nodes/local/overview", expected=401)
    other.send("panel/access-mode", {"mode": "local"}, 400)
    other.send("panel/access-lan", {"enabled": False}, 400)
    local.token = local.send("auth/login", credentials)["token"]
    info = local.send("panel/access")
    assert info["mode"] == "private" and info["lan"]["address"] == native.authority
    assert info["lan"]["alias"] == other.authority
    assert "BEGIN" not in json.dumps(info)
    local.send("panel/access-mode", {"mode": "local"})
    other.send("auth/status", expected=403)
    local.send("panel/access-mode", {"mode": "private"})
    other.send("nodes/local/overview", expected=401)
    print("ok  windows_alias_verified_by_tls_origin_binding_and_local_revocation")
    root("arivo", "lan", "--off")
    assert "https://" not in root("arivo", "lan", "--status")
    with socket.socket() as test:
        test.settimeout(3)
        assert test.connect_ex((remote.ip, remote.port)) != 0
    assert local.send("auth/status")["registered"]
    print("ok  lan_off_closes_private_socket_and_keeps_localhost")
    local.token = local.send("auth/login", credentials)["token"]
    pid = root("systemctl", "show", "arivo", "-p", "MainPID", "--value")
    with socket.socket() as busy:
        busy.bind((remote.ip, remote.port))
        busy.listen()
        local.send("panel/access-lan", {"enabled": True}, 400)
        assert local.send("panel/access")["lan"] is None
        assert "ARIVO_LAN" not in root("cat", "/etc/arivo/panel.env")
    local.send("panel/access-lan", {"enabled": True, "host": "203.0.113.8"}, 400)
    local.send("panel/access-lan", {"enabled": True})
    enabled = endpoint()
    assert Client(enabled).send("auth/status")["password"]
    assert "ARIVO_LAN=auto" in root("cat", "/etc/arivo/panel.env")
    local.send("panel/access-lan", {"enabled": True, "host": alias})
    replaced = endpoint()
    assert enabled[3] != replaced[3]
    assert Client(replaced, alias).send("auth/status")["password"]
    assert local.send("auth/status")["session"]["owner"] == "test-owner"
    local.send("panel/access-lan", {"enabled": False})
    assert "ARIVO_LAN" not in root("cat", "/etc/arivo/panel.env")
    assert local.send("panel/access")["mode"] == "local"
    assert pid == root("systemctl", "show", "arivo", "-p", "MainPID", "--value")
    print("ok  lan_hot_switch_keeps_pid_session_and_trusted_certificate_chain")


if __name__ == "__main__":
    main()
