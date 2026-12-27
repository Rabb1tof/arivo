"""Gateway round trip or transferred-domain renewal. Offline lab VM 7 only."""
import base64
import errno
import hashlib
import json
import os
import platform
import re
import secrets
import select
import shlex
import shutil
import socket
import socketserver
import ssl
import struct
import subprocess
import tarfile
import tempfile
import threading
import time
from contextlib import ExitStack, contextmanager
from http.client import HTTPResponse, HTTPSConnection
from pathlib import Path
from urllib.parse import urlsplit

from lab_deploy import place
from lab_proxy_wire import LOOPBACK, eventually, tls_socket
from lab_services import connect, mutate, require_guest, root

HOST = "site-" + secrets.token_hex(5) + ".acme.example"
WINDOW = 30 * 86400
VALIDITY = WINDOW + 120
TRANSFER_RENEW = os.environ.get("ARIVO_LAB_TRANSFER_RENEW") == "yes"
TRANSFER_VALIDITY = 130
EXECUTOR = "/var/lib/arivo-executor"
DROPIN = "/run/systemd/system/arivo-broker@.service.d/zz-arivo-acme.conf"
RENEW_DROPIN = "/run/systemd/system/arivo-gateway-renew.service.d/zz-arivo-acme.conf"
PEBBLE_SHA = "7e33cf3e426b67e9e647c44e8cc91683caa8ab331f7a99e5e27fcee291c4c7e2"
ARCHIVES = {
    "traefik": "363fd1d499dd6a17b9acab8650a254f9d3581f115c0d46c8f6ad21fc98743cd1",
    "caddy": "5b8cb7faf8726a2028ad96a66e54e6e81e8f361bc6175e5d22bbd997cc5177fb",
}


def preflight():
    if not __debug__ or os.environ.get("ARIVO_LAB_VM") != "yes":
        raise SystemExit("Use assertions and ARIVO_LAB_VM=yes inside disposable VM 7")
    require_guest()
    assert socket.gethostname().startswith("arivo-lab-") and platform.machine() == "x86_64"
    for family in ("-4", "-6"):
        assert not root("ip", family, "route", "show", "default"), "External route present"
    with socket.socket() as guest:
        guest.bind(("192.0.2.7", 0))
    assert root("arivo", "--version") == "arivo 0.14.0-rc.1"
    assert root("cat", "/etc/arivo/panel-mode") == "native"
    assert root("cat", EXECUTOR + "/gateway") == "traefik"
    if TRANSFER_RENEW:
        # A previous ACME account could point at a different directory.
        for path in (EXECUTOR + "/gateway-public", "/run/arivo-domain-challenges",
                     "/etc/systemd/system/arivo-gateway-renew.service",
                     "/etc/systemd/system/arivo-gateway-renew.timer", str(Path(RENEW_DROPIN).parent)):
            root("test", "!", "-e", path)
            root("test", "!", "-L", path)
    for path in [DROPIN, EXECUTOR + "/pending-network", "/var/lib/private/arivo-traefik",
                 "/run/arivo-challenges", "/etc/systemd/system/arivo-cert.service",
                 "/var/lib/private/arivo-caddy", "/etc/arivo-traefik", "/etc/arivo-caddy",
                 "/usr/local/lib/arivo/traefik", "/usr/local/lib/arivo/caddy"]:
        root("test", "!", "-e", path)
        root("test", "!", "-L", path)
    for line in root("ss", "-H", "-lnut").splitlines():
        assert int(line.split()[4].rsplit(":", 1)[1]) not in (80, 443, 28731, 28732)
    archive = Path(os.environ["PEBBLE_ARCHIVE"]).resolve(strict=True)
    assert hashlib.sha256(archive.read_bytes()).hexdigest() == PEBBLE_SHA
    return archive


class Zone(socketserver.BaseRequestHandler):
    """Authoritative TCP/UDP name server for Pebble only. No upstream DNS."""

    def handle(self):
        tcp = isinstance(self.request,socket.socket)
        if tcp:
            sock=self.request
            sock.settimeout(4)
            raw=sock.recv(2,socket.MSG_WAITALL)
            if len(raw)!=2:return
            packet=sock.recv(struct.unpack('!H',raw)[0],socket.MSG_WAITALL)
        else:
            packet, sock = self.request
        if len(packet) < 17 or packet[4:6] != b"\x00\x01":
            return
        pos, labels = 12, []
        while pos < len(packet) and packet[pos]:
            length = packet[pos]
            if length > 63:
                return
            labels.append(packet[pos + 1:pos + 1 + length])
            pos += 1 + length
        if len(packet) < pos + 5:
            return
        name = b".".join(labels).lower()
        kind, cls = struct.unpack_from("!HH", packet, pos + 1)
        known = name == HOST.encode()
        address = known and (kind, cls) == (1, 1)
        flags = 0x8400 | (packet[2] & 1) << 8 | (0 if known else 3)
        response = packet[:2] + struct.pack("!5H", flags, 1, int(address), 0, 0)
        response += packet[12:pos + 5]
        if address:
            response += b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 0, 4) + socket.inet_aton(LOOPBACK)
            self.server.stats.lookups += 1
        if tcp:
            sock.sendall(struct.pack("!H",len(response))+response)
        else:
            sock.sendto(response, self.client_address)


def fetch(port, path, trusted):
    conn = HTTPSConnection(LOOPBACK, port=port, context=trusted, timeout=3)
    try:
        conn.request("GET", path,headers={"User-Agent":"Arivo-lab/0.14.0-rc.1","Accept":"*/*"})
        response = conn.getresponse()
        if response.status != 200:
            raise AssertionError((path, response.status,response.read(200).decode(errors="replace")))
        return response.read()
    finally:
        conn.close()


def issued(log):
    return re.findall(rb"Issued certificate serial (\S+) for order (\S+)", log.read_bytes())


@contextmanager
def authority(work, archive):
    binary = work / "pebble"
    with tarfile.open(archive, "r:gz") as tgz, binary.open("wb") as target:
        shutil.copyfileobj(tgz.extractfile("pebble-linux-amd64/linux/amd64/pebble"), target)
    binary.chmod(0o700)
    api, key = work / "api.pem", work / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                    "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
                    "-addext", "basicConstraints=critical,CA:FALSE", "-out", api, "-keyout", key],
                   check=True, stderr=subprocess.DEVNULL)
    trusted = ssl.create_default_context(cafile=str(api))
    trusted.set_alpn_protocols(["http/1.1"])
    with socket.socket() as a, socket.socket() as b:
        a.bind((LOOPBACK, 0))
        b.bind((LOOPBACK, 0))
        port, management = a.getsockname()[1], b.getsockname()[1]
    config, log = work / "pebble.json", work / "pebble.log"
    config.write_text(json.dumps({"pebble": {
        "listenAddress": f"{LOOPBACK}:{port}", "managementListenAddress": f"{LOOPBACK}:{management}",
        "certificate": str(api), "privateKey": str(key), "httpPort": 80, "tlsPort": 443,
        # A client may omit its profile. Pebble can pick either configured
        # profile in that case, so both clocks must exercise the same window.
        "profiles": {kind: {"description": "offline gateway",
                             "validityPeriod": TRANSFER_VALIDITY if TRANSFER_RENEW else VALIDITY}
                     for kind in ("default", "shortlived")},
    }}))
    env = {"PEBBLE_VA_NOSLEEP": "1", "PEBBLE_WFE_NONCEREJECT": "0", "PEBBLE_AUTHZREUSE": "0"}
    with socketserver.TCPServer((LOOPBACK, 0),Zone) as dns, socketserver.UDPServer(dns.server_address, Zone) as datagrams, log.open("wb") as output:
        dns.lookups = 0
        datagrams.stats=dns.stats=dns
        threading.Thread(target=datagrams.serve_forever, daemon=True).start()
        threading.Thread(target=dns.serve_forever, daemon=True).start()
        resolver = f"{LOOPBACK}:{dns.server_address[1]}"
        process = subprocess.Popen([binary, "-config", config, "-dnsserver", resolver], env=env,
                                   stdout=output, stderr=subprocess.STDOUT)
        try:
            directory = f"https://{LOOPBACK}:{port}/dir"
            metadata = json.loads(eventually(lambda: fetch(port, "/dir", trusted), 10))
            assert metadata["newOrder"].startswith(f"https://{LOOPBACK}:{port}/")
            ca = eventually(lambda: fetch(management, "/roots/0", trusted), 10)
            assert ca.count(b"BEGIN CERTIFICATE") == 1 and b"PRIVATE" not in ca
            (work / "issued.pem").write_bytes(ca)
            assert process.poll() is None and not issued(log)
            yield directory, ssl.create_default_context(cadata=ca.decode()), dns, log
        finally:
            process.terminate()
            process.wait(timeout=10)
            dns.shutdown()
            datagrams.shutdown()


@contextmanager
def broker(work, directory):
    # The broker has PrivateTmp=yes. Copy only the two public certificates to /run.
    trust = root("mktemp", "-d", "/run/arivo-acme.XXXXXXXXXX")
    assert re.fullmatch(r"/run/arivo-acme\.[A-Za-z0-9]{10}", trust)
    values = {"ARIVO_PROXY_HTTP_PORT": "80", "ARIVO_PROXY_HTTPS_PORT": "443",
              "ARIVO_TRAEFIK_CA_SERVER": directory, "ARIVO_TRAEFIK_CA_CERT": trust + "/api.pem",
              "ARIVO_PROXY_CA_CERT": trust + "/issued.pem"}
    with ExitStack() as cleanup:
        cleanup.callback(root, "rmdir", trust)
        for name in ("api.pem", "issued.pem"):
            dest = trust + "/" + name
            root("install", "-m", "0600", str(work / name), dest)
            cleanup.callback(root, "unlink", dest)
        # Only the broker needs a panel IP to generate the HTTP-01 router. The
        # running panel, its own environment and its local login stay untouched.
        origin = trust + "/panel.env"
        fixture = work / "panel.env"
        fixture.write_text(f"ARIVO_LISTEN={LOOPBACK}:8731\nARIVO_ORIGIN=https://{LOOPBACK}:8731\n")
        root("install", "-m", "0600", str(fixture), origin)
        cleanup.callback(root, "unlink", origin)
        override = work / "broker.conf"
        override.write_text("[Service]\n" + f"BindReadOnlyPaths={origin}:/etc/arivo/panel.env\n"
                            + "".join(f"Environment={k}={v}\n" for k, v in values.items()))
        root("mkdir", "-p", str(Path(DROPIN).parent))
        root("install", "-m", "0644", str(override), DROPIN)
        cleanup.callback(root, "systemctl", "daemon-reload")
        cleanup.callback(root, "unlink", DROPIN)
        if TRANSFER_RENEW:
            # Keep the hourly timer from racing the deliberate outage test or
            # invoking the production CA. Only the explicit CLI calls renew.
            guard = work / "manual-only.conf"
            guard.write_text(f"[Unit]\nConditionPathExists=!{trust}/api.pem\n")
            directory_path = str(Path(RENEW_DROPIN).parent)
            root("mkdir", directory_path)
            cleanup.callback(root, "rmdir", directory_path)
            root("install", "-m", "0644", str(guard), RENEW_DROPIN)
            cleanup.callback(root, "unlink", RENEW_DROPIN)
        root("systemctl", "daemon-reload")
        environment = root("systemctl", "show", "arivo-broker@acme-check.service",
                           "-p", "Environment", "--value")
        active = dict(entry.split("=", 1) for entry in shlex.split(environment))
        assert all(active.get(k) == v for k, v in values.items()), "Broker ACME override not active"
        yield


def probe(tls):
    with tls_socket(tls, HOST, port=443) as connection:
        leaf = connection.getpeercert()
        digest = hashlib.sha256(connection.getpeercert(binary_form=True)).hexdigest()
        connection.sendall(f"GET /ready HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n".encode())
        response = HTTPResponse(connection)
        response.begin()
        assert response.status == 200 and json.loads(response.read())["version"] == "acme"
        return digest, leaf["serialNumber"], ssl.cert_time_to_seconds(leaf["notAfter"])


# A short-lived replica of the file publisher in arivo-cert.service. It never
# receives the account or certificate keys. Both values on stdin are public
# challenge material, and systemd removes the directory when the service exits.
IP_WEBROOT = r"""
import os, pwd, re, secrets, sys
from http.client import HTTPConnection
from pathlib import Path

assert os.geteuid() == pwd.getpwnam("arivo").pw_uid != 0
directory = Path(os.environ["RUNTIME_DIRECTORY"])
assert directory == Path("/run/arivo-challenges")
assert directory.stat().st_uid == os.geteuid() and directory.stat().st_mode & 0o777 == 0o755
for protected in sys.argv[1:]:
    try:
        os.stat(protected)
    except PermissionError:
        continue
    raise AssertionError(f"arivo can reach private file {protected}")

def request(name, status, expected=None):
    conn = HTTPConnection("127.0.0.1", 80, timeout=4)
    try:
        conn.request("GET", "/.well-known/acme-challenge/" + name, headers={"Host": "127.0.0.1"})
        response = conn.getresponse()
        assert response.status == status, (status, response.status)
        if expected is not None:
            assert response.read(1025) == expected
    finally:
        conn.close()

answer = sys.stdin.readline().strip()
assert re.fullmatch(r"[a-zA-Z0-9_-]{1,255}\.[a-zA-Z0-9_-]{43}", answer)
token = answer.split(".", 1)[0]
file = directory / token
with file.open("xb") as out:
    out.write(answer.encode())
try:
    file.chmod(0o644)
    request(token, 200, answer.encode())
    request(secrets.token_urlsafe(32), 404)
    print("ready", flush=True)
    assert sys.stdin.readline() == "done\n"
finally:
    file.unlink()
request(token, 404)
"""


@contextmanager
def publish_ip(engine, answer):
    if engine == "traefik":
        protected = ["/etc/arivo-traefik/active/rules/routes.yml", "/etc/arivo-traefik/bridge.token",
                     "/etc/arivo-traefik/probe.token", "/var/lib/arivo-traefik/acme.json"]
    else:
        protected = ["/run/arivo-caddy/admin.sock", EXECUTOR + "/served"]
    for path in protected:
        root("test", "-e", path)
    root("test", "!", "-e", "/run/arivo-challenges")
    command = [
        "sudo", "-n", "systemd-run", "--quiet", "--collect", "--wait", "--pipe",
        "-p", "User=arivo", "-p", "Group=arivo", "-p", "UMask=0077",
        "-p", "RuntimeDirectory=arivo-challenges", "-p", "RuntimeDirectoryMode=0755",
        "-p", "ProtectSystem=strict", "-p", "ProtectHome=true", "-p", "PrivateTmp=true",
        "-p", "NoNewPrivileges=true", "-p", "CapabilityBoundingSet=", "-p", "RuntimeMaxSec=60",
        "/usr/bin/python3", "-I", "-B", "-c", IP_WEBROOT, *protected,
    ]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
        proc.stdin.write(answer + "\n")
        proc.stdin.flush()
        assert select.select([proc.stdout], [], [], 12)[0], "HTTP-01 service startup timed out"
        assert proc.stdout.readline() == "ready\n", f"HTTP-01 failed through {engine}"
        try:
            yield
        finally:
            proc.communicate("done\n", timeout=10)
            assert proc.returncode == 0, "HTTP-01 cleanup failed"
    root("test", "!", "-e", "/run/arivo-challenges")


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=")


def openssl(*args, data=None):
    return subprocess.run(["openssl", *args], input=data, capture_output=True,
                          check=True, timeout=12).stdout


class IpClient:
    """Local ACME v2 client. Production arivo certificate uses a public CA."""

    def __init__(self, work, directory):
        self.work = work
        self.port = urlsplit(directory).port
        assert directory == f"https://{LOOPBACK}:{self.port}/dir"
        self.tls = ssl.create_default_context(cafile=str(work / "api.pem"))
        self.tls.set_alpn_protocols(["http/1.1"])
        self.api = json.loads(fetch(self.port, "/dir", self.tls))
        self.key = work / "ip-account.pem"
        openssl("genrsa", "-out", self.key, "2048")
        modulus = openssl("rsa", "-in", self.key, "-noout", "-modulus").decode().split("=")[1]
        self.jwk = {"e": "AQAB", "kty": "RSA", "n": b64(bytes.fromhex(modulus)).decode()}
        encoded = json.dumps(self.jwk, separators=(",", ":"), sort_keys=True).encode()
        self.thumbprint = b64(hashlib.sha256(encoded).digest()).decode()
        self.kid = None
        self.kid, _ = self.post(self.api["newAccount"], {"termsOfServiceAgreed": True})
        assert self.kid

    def request(self, url, method, data=None):
        assert url.startswith(f"https://{LOOPBACK}:{self.port}/")
        conn = HTTPSConnection(LOOPBACK, self.port, context=self.tls, timeout=5)
        headers = {"User-Agent": "Arivo-lab/0.14.0-rc.1", "Accept": "*/*"}
        if data is not None:
            headers["Content-Type"] = "application/jose+json"
        try:
            conn.request(method, urlsplit(url).path, body=data, headers=headers)
            response = conn.getresponse()
            body = response.read()
            assert response.status in (200, 201, 204), (method, urlsplit(url).path, response.status)
            return response.headers, body
        finally:
            conn.close()

    def post(self, url, payload=None):
        headers, _ = self.request(self.api["newNonce"], "HEAD")
        protected = {"alg": "RS256", "nonce": headers["Replay-Nonce"], "url": url}
        protected.update({"kid": self.kid} if self.kid else {"jwk": self.jwk})
        head = b64(json.dumps(protected).encode())
        content = b"" if payload is None else b64(json.dumps(payload).encode())
        signature = openssl("dgst", "-sha256", "-sign", self.key, data=head + b"." + content)
        signed = {"protected": head.decode(), "payload": content.decode(), "signature": b64(signature).decode()}
        headers, body = self.request(url, "POST", json.dumps(signed).encode())
        return headers.get("Location"), body

    def wait(self, url, status):
        for _ in range(60):
            current = json.loads(self.post(url)[1])
            if current["status"] == status:
                return current
            assert current["status"] in ("pending", "processing", "ready"), current["status"]
            time.sleep(.25)
        raise AssertionError(f"Timed out waiting for ACME status {status}")

    def issue(self, engine, log):
        unit = "arivo-" + engine + ".service"
        pid = root("systemctl", "show", unit, "-p", "MainPID", "--value")
        assert int(pid) > 0
        previous = len(issued(log))
        identifier = {"type": "ip", "value": LOOPBACK}
        url, body = self.post(self.api["newOrder"], {"identifiers": [identifier], "profile": "shortlived"})
        order = json.loads(body)
        auth = json.loads(self.post(order["authorizations"][0])[1])
        assert auth["identifier"] == identifier and auth["status"] == "pending"
        challenge = next(ch for ch in auth["challenges"] if ch["type"] == "http-01")
        with publish_ip(engine, challenge["token"] + "." + self.thumbprint):
            self.post(challenge["url"], {})
            self.wait(url, "ready")
        key = self.work / f"{engine}-ip.key"
        csr = openssl("req", "-new", "-nodes", "-newkey", "rsa:2048", "-keyout", key,
                      "-subj", "/", "-addext", f"subjectAltName=IP:{LOOPBACK}", "-outform", "DER")
        self.post(order["finalize"], {"csr": b64(csr).decode()})
        certificate = self.wait(url, "valid")["certificate"]
        chain = self.post(certificate)[1]
        leaf, end, extra = chain.partition(b"-----END CERTIFICATE-----")
        assert end and b"BEGIN CERTIFICATE" in extra
        pem = self.work / f"{engine}-ip.crt"
        intermediates = self.work / f"{engine}-chain.crt"
        pem.write_bytes(leaf + end + b"\n")
        intermediates.write_bytes(extra)
        openssl("verify", "-verify_ip", LOOPBACK, "-CAfile", self.work / "issued.pem",
                "-untrusted", intermediates, pem)
        assert openssl("x509", "-in", pem, "-pubkey", "-noout") == openssl("pkey", "-in", key, "-pubout")
        assert len(issued(log)) == previous + 1
        assert root("systemctl", "show", unit, "-p", "MainPID", "--value") == pid
        print(f"ok  {engine} IP HTTP-01 as arivo, 200/404/404, private paths denied, verified IP chain, PID {pid}")
        return ssl.PEM_cert_to_DER_cert(pem.read_text())


def switch(panel, engine, tls, original, log, count):
    plan = mutate(panel, "proxy-preview", engine=engine)
    assert not plan["blockers"] and plan["routes"] == [HOST]
    assert len(plan["certificates"]) == 1
    proof = plan["certificates"][0]
    assert set(proof) == {"host", "expires", "renewal_due", "transfer"}
    assert proof["host"] == HOST and proof["expires"] == int(original[2])
    if engine == "caddy":
        assert proof["transfer"]
    pending = mutate(panel, "proxy-apply", engine=engine, key=plan["key"], acknowledged=True)["pending"]
    state = panel.node("proxy")
    assert state["trial"] == engine and state["pending"]["ticket"] == pending["ticket"]
    assert eventually(lambda: probe(tls)) == original
    assert len(issued(log)) == count, f"Unexpected issuance while switching to {engine}"
    if engine == "caddy":
        assert "tls /run/arivo-shared-tls/" in root("cat", "/etc/arivo-caddy/Caddyfile")
    mutate(panel, "proxy-confirm", ticket=pending["ticket"])
    state = panel.node("proxy")
    assert state["engine"] == engine and state["running"] and not state["pending"]
    assert probe(tls) == original and len(issued(log)) == count
    print(f"ok  switched to {engine}, same verified leaf {original[0]}, no additional Pebble order")


def domain_orders(log, count):
    """Include unfinished orders too. This mode never requests IP certificates."""
    created = re.findall(rb'Added order "([^"]+)" to the db', log.read_bytes())
    completed = [order for _, order in issued(log)]
    assert len(set(created)) == len(created) == count, ("Pebble orders", len(created), count)
    assert completed == created, ("Pebble issued", len(completed), count)
    return created


def gateway_renew(directory, work, *, unavailable=False):
    port = urlsplit(directory).port
    assert port and directory == f"https://{LOOPBACK}:{port}/dir"
    command = [
        "sudo", "-n", "env", "ARIVO_PROXY_HTTP_PORT=80", "ARIVO_PROXY_HTTPS_PORT=443",
        "ARIVO_TRAEFIK_CA_SERVER=" + directory, "ARIVO_TRAEFIK_CA_CERT=" + str(work / "api.pem"),
        "arivo", "gateway-renew",
    ]
    result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, timeout=145)
    # Never include raw ACME messages, account credentials or keys in a failure.
    if unavailable:
        assert result.returncode > 0, "renewal unexpectedly succeeded with an unreachable ACME directory"
        assert HOST.encode() in result.stderr, "failure did not identify the transferred domain"
    else:
        markers = ("HTTP 301", "HTTP 308", "HTTP 403", "HTTP 404", "HTTP 500", "CAUsedAsEndEntity",
                   "InvalidCertificate", "not valid for name", "Access denied", "Permission denied",
                   "не ответил", "Проверка адреса", "Проверьте сертификат", "не продлевает",
                   "не удалось прочитать", "InvalidContentType", "connection refused", "DNS")
        known = [label for label in markers if label.encode() in result.stderr]
        assert result.returncode == 0, ("gateway-renew failed", result.returncode, known)


def transfer_renewal(panel, directory, tls, dns, log, work, first):
    orders = domain_orders(log, 1)
    challenge = f"Attempting to validate w/ HTTP: http://{HOST}:80/.well-known/acme-challenge/".encode()
    assert challenge not in log.read_bytes()
    with tls_socket(tls, HOST, port=443) as connection:
        assert hashlib.sha256(connection.getpeercert(binary_form=True)).hexdigest() == first[0]
        start = ssl.cert_time_to_seconds(connection.getpeercert()["notBefore"])
    lifetime = int(first[2] - start)
    # Pebble's validityPeriod counts both endpoints. Arivo rounds the last
    # quarter down to a whole second. Use the actual signed leaf's timestamps.
    assert lifetime in (TRANSFER_VALIDITY - 1, TRANSFER_VALIDITY), lifetime
    switch(panel, "caddy", tls, first, log, 1)
    overrides = root("systemctl", "show", "arivo-gateway-renew.service", "-p", "DropInPaths", "--value")
    assert RENEW_DROPIN in overrides.split()
    delay = first[2] - lifetime // 4 + 1 - time.time()
    assert 0 < delay < TRANSFER_VALIDITY, ("unexpected transfer renewal delay", delay)
    print(f"wait  {delay:.1f}s until the last quarter of the transferred leaf's lifetime")
    time.sleep(delay)
    assert probe(tls) == first and domain_orders(log, 1) == orders

    def caddy_leaf():
        state = panel.node("proxy")
        assert state["engine"] == "caddy" and state["running"] and not state["pending"]
        assert root("systemctl", "is-active", "arivo-caddy.service") == "active"
        return probe(tls)

    # Reserve the unused address until the CLI exits. bind() without listen()
    # guarantees a refused connection even if another guest process needs a port.
    with socket.socket() as unavailable, socket.socket() as check:
        unavailable.bind((LOOPBACK, 0))
        check.settimeout(2)
        assert check.connect_ex(unavailable.getsockname()) == errno.ECONNREFUSED
        offline = f"https://{LOOPBACK}:{unavailable.getsockname()[1]}/dir"
        gateway_renew(offline, work, unavailable=True)
    assert caddy_leaf() == first and first[2] > time.time()
    assert domain_orders(log, 1) == orders
    assert challenge not in log.read_bytes()
    print("ok  unavailable CA reported a renewal failure, Caddy retained the trusted leaf and HTTPS")

    previous_lookups = dns.lookups
    gateway_renew(directory, work)

    def replaced():
        leaf = probe(tls)
        assert leaf[0] != first[0] and leaf[1] != first[1] and leaf[2] > first[2]
        return leaf

    second = eventually(replaced, 20)
    renewed = domain_orders(log, 2)
    assert renewed[:1] == orders and dns.lookups > previous_lookups and challenge in log.read_bytes()
    assert caddy_leaf() == second
    print(f"ok  HTTP-01 through Caddy renewed leaf {second[0]}, expiry advanced {second[2] - first[2]:.0f}s")
    gateway_renew(directory, work)
    assert caddy_leaf() == second and domain_orders(log, 2) == renewed
    print("ok  repeated gateway-renew retained the new certificate, exactly two domain orders")
    # Returning to the original issuer must not rehydrate or renew an
    # obsolete native certificate while the transferred one is still fresh.
    switch(panel, "traefik", tls, second, log, 2)
    assert domain_orders(log, 2) == renewed and probe(tls) == second
    switch(panel, "caddy", tls, second, log, 2)
    assert domain_orders(log, 2) == renewed and probe(tls) == second
    print("ok  returning to original engine after renewal retained the newest leaf without a third order")


def exercise(panel, directory, tls, dns, log, work):
    config = json.loads(root("cat", "/etc/arivo-traefik/active/traefik.yml"))
    resolver = config["certificatesResolvers"]["arivo"]["acme"]
    assert resolver["caServer"] == directory and resolver["caCertificates"]
    assert resolver["tlsChallenge"] == {} and "httpChallenge" not in resolver
    first = eventually(lambda: probe(tls), 60)
    assert root("stat", "-c", "%a", resolver["storage"]) == "600"
    assert dns.lookups > 0 and len(issued(log)) == 1
    print(f"ok  Traefik TLS-ALPN-01, trusted certificate {first[0]}, DNS lookups {dns.lookups}")
    if TRANSFER_RENEW:
        return transfer_renewal(panel, directory, tls, dns, log, work, first)
    ip = IpClient(work, directory)
    one = ip.issue("traefik", log)
    assert probe(tls) == first
    switch(panel, "caddy", tls, first, log, 2)
    two = ip.issue("caddy", log)
    assert one != two and probe(tls) == first
    switch(panel, "traefik", tls, first, log, 3)

    # Trigger Traefik's native startup check after entering its default 30-day
    # renewal window. Never edit acme.json, change system time or force a new account.
    delay = first[2] - WINDOW - time.time() + 3
    assert 4 < delay < 150, f"Unexpected time before renewal: {delay:.1f}s"
    print(f"wait  {delay:.1f}s until native renewal check")
    time.sleep(delay)
    assert probe(tls) == first and len(issued(log)) == 3
    previous_lookups = dns.lookups
    root("systemctl", "restart", "arivo-traefik.service")

    def renewed():
        latest = probe(tls)
        assert latest[0] != first[0] and latest[1] != first[1] and latest[2] > first[2]
        return latest

    second = eventually(renewed, 60)
    orders = issued(log)
    assert len(orders) == len(set(order for _, order in orders)) == 4 and dns.lookups > previous_lookups
    assert panel.node("proxy")["running"] and probe(tls) == second
    print(f"ok  renewed {second[0]}, expiry advanced {second[2] - first[2]:.0f}s, two domain and two IP orders")


def main():
    os.umask(0o077)
    os.environ.update(NO_PROXY="*", no_proxy="*")
    archive = preflight()
    with tempfile.TemporaryDirectory(prefix="arivo-acme-") as tmp:
        work = Path(tmp)
        os.environ.setdefault("RUNNER_TEMP", tmp)
        panel = connect()
        state = panel.node("proxy")
        assert state["engine"] == "traefik" and not state["running"] and not state["pending"]
        assert not panel.node("projects") and not panel.node("domains")
        cache = Path(os.environ.get("ARIVO_PROXY_CACHE", str(Path.home())))
        for engine, digest in ARCHIVES.items():
            source = cache / f"{engine}.tar.gz"
            assert hashlib.sha256(source.read_bytes()).hexdigest() == digest
            dest = EXECUTOR + "/" + source.name
            root("test", "!", "-L", dest)
            root("install", "-m", "0600", str(source), dest)

        name = "acme" + secrets.token_hex(5)
        source = name + ".py"
        with authority(work, archive) as (directory, tls, dns, log), broker(work, directory):
            with socket.socket() as local:
                local.bind((LOOPBACK, 0))
                port = local.getsockname()[1]
            place(source, Path(__file__).with_name("lab_proxy_service.py").read_text())
            try:
                config = dict(project=name, instance="web", method="systemd", port=port, source=source,
                              env={"LABEL": "acme"}, health="/ready")
                app = mutate(panel, "deploy", config=config)
                mutate(panel, "bind-domains", id=app["id"], domains=[HOST])
                exercise(panel, directory, tls, dns, log, work)
            finally:
                pending = panel.node("proxy").get("pending")
                if pending and pending["kind"] == "proxy":
                    mutate(panel, "proxy-cancel", ticket=pending["ticket"])
                for item in panel.node("projects"):
                    if item["project"] == name:
                        if item["runtime"]["running"]:
                            mutate(panel, "lifecycle", id=item["id"], action="stop")
                        mutate(panel, "bind-domains", id=item["id"], domains=[])
                root("unlink", "/srv/arivo/sources/" + source)
        assert not panel.node("domains") and not panel.node("proxy")["running"]
        print("ok  temporary override and routes removed, Pebble and application stopped")


if __name__ == "__main__":
    main()
