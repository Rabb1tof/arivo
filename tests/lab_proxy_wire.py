"""Loopback-only HTTP and TLS probes. Never resolve .test or import a CA globally."""

import base64
import hashlib
import json
import os
import socket
import ssl
import subprocess
import tempfile
import time
from contextlib import closing, contextmanager
from http.client import HTTPConnection, HTTPException, HTTPSConnection, IncompleteRead
from urllib.parse import urlsplit

HTTP, HTTPS, PUBLISH = 19080, 19443, 18080
PANEL, PANEL_ALIAS = "panel.proxy.test", "login.proxy.test"
SITE, ALIAS = "app.proxy.test", "www.proxy.test"
STACK, TCP = "stack.proxy.test", "tcp.proxy.test"
LOOPBACK = "127.0.0.1"


def eventually(probe, seconds=25):
    """Only for read-only observations, never retry a mutation."""
    deadline = time.monotonic() + seconds
    while True:
        try:
            return probe()
        except (OSError, HTTPException, AssertionError):
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.25)


def tls_socket(ctx, host, port=HTTPS, source=LOOPBACK):
    with socket.create_connection((LOOPBACK, port), timeout=5, source_address=(source, 0)) as raw:
        raw.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        return ctx.wrap_socket(raw, server_hostname=host)


class LocalHTTPS(HTTPSConnection):
    def connect(self):
        self.sock = tls_socket(self._context, self.host)


def api_path(action, headers):
    if headers and headers.get("X-Arivo-Scoped") == "1" and headers.get("Cookie"):
        scope = headers["Cookie"].split("=", 1)[0]
        return f"/api/v1/tab/{scope}/{action}"
    return "/api/v1/" + action


def wait_stream_end(response):
    """Keep reading the old connection until the server closes it."""
    deadline = time.monotonic() + 30
    try:
        while time.monotonic() < deadline:
            if not response.readline():
                return
    except (IncompleteRead, ConnectionResetError, ssl.SSLEOFError):
        return
    raise AssertionError("Previous panel SSE remained open throughout proxy shutdown")


class Gateway:
    def __init__(self, pem):
        assert "PRIVATE" not in pem and pem.count("BEGIN CERTIFICATE") == 1
        self.ca = ssl.PEM_cert_to_DER_cert(pem)
        self.tls = ssl.create_default_context(cadata=pem)

    def request(self, host, path, status=200, *, method="GET", headers=None, body=None, port=None):
        if port is None:
            conn = LocalHTTPS(host, context=self.tls)
        else:
            conn = HTTPConnection(LOOPBACK, port, timeout=5)
        try:
            conn.request(method, path, body=body, headers={"Host": host, **(headers or {})})
            # Both synchronous panel route writes wait for the proxy to
            # accept the new routes (up to 10 s for Traefik). A 5 s read
            # can expire before that verdict, especially with LLVM enabled.
            # Keep short deadlines for probes and asynchronous receipts.
            if method == "POST" and path.endswith(("/panel/access-confirm", "/panel/access-domain")):
                conn.sock.settimeout(15)
            r = conn.getresponse()
            route = "/api/v1/tab/…" if path.startswith("/api/v1/tab/") else path
            assert r.status == status, (method, host, route, r.status, status)
            return r.headers, r.read()
        finally:
            conn.close()

    def api(self, host, action, data=None, headers=None, status=200):
        resp, body = self.request(host, api_path(action, headers), status, method="POST",
                                  body=json.dumps(data or {}), headers={
                                      "X-Arivo": "1", "Content-Type": "application/json",
                                      "Origin": "https://" + host, **(headers or {}),
                                  })
        return json.loads(body), resp

    def login(self, host, credentials, *, scoped=False):
        browser = {"X-Arivo-Browser": "1"}
        if scoped:
            browser["X-Arivo-Scoped"] = "1"
        result, headers = self.api(host, "auth/login", credentials, browser)
        cookie = headers["Set-Cookie"]
        assert cookie.startswith("arivo_") and "Secure" in cookie and "HttpOnly" in cookie
        assert "SameSite=Strict" in cookie
        bearer = {"Authorization": "Bearer " + result["token"]}
        self.api(host, "nodes/local/overview", headers=bearer, status=401)
        session = bearer | {"Cookie": cookie.split(";", 1)[0]}
        if scoped:
            assert result["scope"] == cookie.split("=", 1)[0]
            assert f'Path=/api/v1/tab/{result["scope"]}/' in cookie
            session.update(browser)
        self.api(host, "nodes/local/overview", headers=session)
        return session

    @contextmanager
    def panel_stream(self, session):
        """A separate authenticated HTTPS connection, just like the live panel."""
        with closing(LocalHTTPS(PANEL, context=self.tls)) as conn:
            conn.request("GET", api_path("nodes/local/stream", session), headers={
                "X-Arivo": "1", "Accept": "text/event-stream", "Origin": "https://" + PANEL, **session,
            })
            conn.sock.settimeout(15)
            with conn.getresponse() as response:
                assert response.status == 200 and response.headers.get_content_type() == "text/event-stream"
                for line in response:
                    if line.startswith(b"data:"):
                        sample = json.loads(line[5:])
                        assert sample["ts"] > 0 and sample["host"]["cores"] > 0
                        yield response
                        return
                raise AssertionError("Panel SSE closed before the first live snapshot")

    def panel(self, host=PANEL):
        assert b"/app.js" in self.request(host, "/")[1]
        assert self.api(host, "auth/status")[0]["registered"]

    def detached(self, host, marker):
        # A certificate can remain cached after removing a route.
        try:
            with closing(LocalHTTPS(host, context=self.tls)) as conn:
                conn.request("GET", "/")
                response = conn.getresponse()
                body = response.read()
                assert marker not in body and b"/app.js" not in body
                assert response.status >= 400 or not body
        except (ssl.SSLError, ConnectionResetError):
            pass
        self.panel()

    def redirects(self):
        uri = "/catalog/new?q=a%2Bb&tab=1"
        for host in (SITE, PANEL):
            conn = HTTPConnection(LOOPBACK, HTTP, timeout=5)
            try:
                conn.request("GET", uri, headers={"Host": host})
                r = conn.getresponse()
                assert r.status in (307, 308), (host, r.status)
                location = urlsplit(r.getheader("Location"))
                assert location.scheme == "https" and location.hostname == host
                assert location.port in (None, 443, HTTPS)
                assert location.path + "?" + location.query == uri
            finally:
                conn.close()
        for host, primary in [(ALIAS, SITE), (PANEL_ALIAS, PANEL)]:
            for method in ("GET", "HEAD"):
                h, _ = self.request(host, uri, 307, method=method)
                assert h["Location"] == "https://" + primary + uri
        h, _ = self.request(ALIAS, uri, 307, method="POST", body="checkout")
        assert h["Location"] == "https://" + SITE + uri
        self.request(PANEL_ALIAS, "/api/v1/auth/status", 405, method="POST", body="{}")

    def site(self, version="v1", cookie=None, port=PUBLISH):
        path = "/api/v1/orders?key=a%2Bb&sort=asc"
        private = cookie or "arivo_" + "a" * 24 + "=test-only"
        sent = "cart=123; " + private + "; theme=dark; arivo_" + "b" * 24 + "=hidden"
        for host, number in [(SITE, None), (f"{LOOPBACK}:{port}", port), (f"{PANEL}:{port}", port)]:
            h, body = self.request(host, path, headers={"Cookie": sent}, port=number)
            assert h["Set-Cookie"] == "theme=dark; Path=/"
            answer = json.loads(body)
            assert answer["uri"] == path and answer["version"] == version
            pairs = {s.strip() for item in answer["cookies"] for s in item.split(";") if s.strip()}
            assert pairs == {"cart=123", "theme=dark"}, "Incorrect cookie filtering"

    def stack(self):
        for path, target in [("/", b"web"), ("/apix", b"web"), ("/api", b"api"),
                             ("/api/v2?sort=new", b"v2"), ("/assets/logo.svg", b"asset")]:
            assert self.request(STACK, path)[1].strip() == target, path

    def protocols(self):
        features = subprocess.check_output(["/usr/bin/curl", "--disable", "--version"], text=True).split()
        assert "HTTP2" in features, "The lab needs curl with HTTP/2 support"
        with tempfile.NamedTemporaryFile() as ca:
            ca.write(ssl.DER_cert_to_PEM_cert(self.ca).encode())
            ca.flush()
            for version, flag in [("2", "--http2"), ("3", "--http3-only")]:
                if version == "3" and "HTTP3" not in features:
                    print("skip  HTTP/3 client unavailable, UDP listener checked separately")
                    continue
                response = subprocess.check_output([
                    "/usr/bin/curl", "--disable", "--noproxy", "*", "--max-time", "8",
                    "--fail", "--silent", "--show-error", flag, "--cacert", ca.name,
                    "--connect-to", f"{SITE}:443:{LOOPBACK}:{HTTPS}", "--write-out", "%{http_version}",
                    f"https://{SITE}/load",
                ])
                assert response == b"x" * 8192 + version.encode()
                print("ok  TLS application payload over HTTP/" + version)
        with closing(LocalHTTPS(SITE, context=self.tls)) as conn:
            conn.request("GET", "/stream")
            r = conn.getresponse()
            assert r.status == 200 and r.readline() == b"data: start\n"
            first = time.monotonic_ns()
            assert r.readline() == b"\n"
            # Both processes share the VM's monotonic clock. A buffered reply fails.
            assert first < int(r.readline().removeprefix(b"data: "))
        with tls_socket(self.tls, SITE) as sock, sock.makefile("rb") as stream:
            key = base64.b64encode(os.urandom(16)).decode()
            sock.sendall((f"GET /ws HTTP/1.1\r\nHost: {SITE}\r\nConnection: Upgrade\r\n"
                          "Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n"
                          f"Sec-WebSocket-Key: {key}\r\n\r\n").encode())
            assert stream.readline().startswith(b"HTTP/1.1 101 ")
            headers = {}
            for line in stream:
                if line == b"\r\n":
                    break
                name, value = line.split(b":", 1)
                headers[name.lower()] = value.strip()
            challenge = key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            assert headers[b"sec-websocket-accept"] == base64.b64encode(hashlib.sha1(challenge.encode()).digest())
            mask = os.urandom(4)
            sock.sendall(b"\x81\x84" + mask + bytes(x ^ y for x, y in zip(mask, b"echo", strict=True)))
            assert stream.read(6) == b"\x81\x04echo"


def read_exact(sock, size):
    data = bytearray()
    while len(data) < size:
        block = sock.recv(size - len(data))
        if not block:
            raise ConnectionError("TLS stream closed")
        data.extend(block)
    return data


class Backend:
    def __init__(self, port, pem):
        assert "PRIVATE" not in pem
        self.port = port
        self.cert = ssl.PEM_cert_to_DER_cert(pem)
        self.tls = ssl.create_default_context(cadata=pem)

    def connect(self, direct=False):
        port = self.port if direct else HTTPS
        sock = tls_socket(self.tls, TCP, port, source="127.0.0.2")
        try:
            assert sock.getpeercert(binary_form=True) == self.cert
            with sock.makefile("rb") as stream:
                sni, peer = stream.readline(256).decode().split()
            assert sni == TCP
            assert peer == ("127.0.0.2" if direct else LOOPBACK), peer
            return sock
        except BaseException:
            sock.close()
            raise

    def probe(self, direct=False):
        with self.connect(direct) as sock:
            data = os.urandom(16384)
            sock.sendall(data)
            assert read_exact(sock, len(data)) == data

    def excluded(self, name=TCP, gateway_ca=None):
        # A hostname mismatch alone would not prove isolation. Trust only the
        # fixture certificate and reject its appearance under any other SNI.
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.load_verify_locations(cadata=self.cert)
        if gateway_ca:
            # A stopped TCP destination must not fall through to a panel/site.
            ctx.load_verify_locations(cadata=gateway_ca)
        ctx.check_hostname = False
        try:
            with tls_socket(ctx, name):
                raise AssertionError(f"Unexpected TLS passthrough for {name}")
        except (ssl.SSLError, ConnectionResetError):
            pass
