"""Short-lived owner of a TLS-only loopback panel on a disposable CI VM.

It uses the installed executable and the standard broker, but a separate
private home. No SSH, panel, trust-store or listener configuration is edited.
"""
from contextlib import contextmanager
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import tempfile
import time
from urllib import error, request
import uuid

from http_smoke import Panel, code_for
from lab_domains import free_port
from lab_services import require_guest, root


@contextmanager
def trusted_loopback(work):
    cert, key = work / "cert.pem", work / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                    "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
                    "-keyout", key, "-out", cert], capture_output=True, check=True, timeout=30)
    key.chmod(0o600)
    # urlopen caches the HTTPS handler, including its SSLContext. Earlier HTTP
    # tests may have already created it. Use this test's exact trust anchor for
    # Panel.send, raw and machine, then restore the caller's opener verbatim.
    previous = request._opener
    context = ssl.create_default_context(cafile=str(cert))
    opener = request.build_opener(request.ProxyHandler({}), request.HTTPSHandler(context=context))
    try:
        request.install_opener(opener)
        yield cert, key
    finally:
        request.install_opener(previous)


def signed_in(base, code, with_peer=False):
    cause = "unexpected health response"
    for _ in range(80):
        try:
            with request.urlopen(base + "/healthz", timeout=1) as response:
                if response.read() == b"ok":
                    break
        except error.HTTPError as exc:
            cause = f"HTTP status {exc.code}"
            exc.close()
        except (error.URLError, OSError) as exc:
            reason = getattr(exc, "reason", exc)
            if isinstance(reason, ssl.SSLCertVerificationError):
                cause = f"certificate verification failed, code {reason.verify_code}"
            else:
                number = getattr(reason, "errno", None)
                cause = type(reason).__name__ + (f" (errno {number})" if isinstance(number, int) else "")
        time.sleep(.15)
    else:
        raise RuntimeError(f"The temporary HTTPS loopback panel did not start ({cause})")
    panel = Panel(base)
    password, secret = panel.enroll(code)
    if with_peer:
        panel.peer = Panel(base)
        login = {"name": "owner", "password": password, "otp": code_for(secret)}
        panel.peer.token = panel.peer.send("auth/login", login)["token"]
    assert panel.send("auth/status")["session"]["owner"] == "owner"
    return panel


@contextmanager
def https_panel(*, with_peer=False):
    require_guest()
    hosted = os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    guest = os.environ.get("ARIVO_LAB_VM") == "yes" and socket.gethostname().startswith("arivo-lab-")
    if not (__debug__ and (hosted or guest)):
        raise SystemExit("Use a fresh GitHub-hosted CI runner or an isolated arivo-lab VM")
    binary = "/usr/local/bin/arivo"
    assert Path(binary).is_file() and Path("/run/arivo-executor.sock").is_socket()
    addr = f"127.0.0.1:{free_port()}"
    base = "https://" + addr
    unit = "arivo-test-https-" + uuid.uuid4().hex + ".service"
    with tempfile.TemporaryDirectory(prefix="arivo-https-client-") as directory, \
            trusted_loopback(Path(directory)) as (cert, key):
        home = Path(root("mktemp", "-d", "/run/arivo-https.XXXXXXXXXX"))
        assert re.fullmatch(r"/run/arivo-https\.[A-Za-z0-9]{10}", str(home))
        started = False
        try:
            root("chown", "arivo:arivo", str(home))
            for file in [cert, key]:
                root("install", "-m", "0600", "-o", "arivo", "-g", "arivo", str(file), str(home / file.name))
            app = [binary, "--home", str(home)]
            setup = ["runuser", "-u", "arivo", "--"]
            properties = ["--uid=arivo", "--property=RuntimeMaxSec=1200s",
                          "--property=ProtectSystem=strict", "--property=PrivateTmp=true",
                          "--property=NoNewPrivileges=true", "--property=ReadWritePaths=" + str(home)]
            if profile := os.environ.get("ARIVO_CLI_PROFILE"):
                setup += ["env", "LLVM_PROFILE_FILE=" + profile]
                properties += ["--setenv=LLVM_PROFILE_FILE=" + profile,
                               "--property=ReadWritePaths=" + str(Path(profile).parent)]
            code = root(*setup, *app, "setup-code")
            root("systemd-run", "--quiet", "--collect", "--unit=" + unit, *properties, "--", *app,
                 "serve", "--listen", addr, "--origin", base, "--cert", str(home/cert.name),
                 "--key", str(home/key.name), "--broker", "/run/arivo-executor.sock")
            started = True
            panel = signed_in(base, code, with_peer)
            panel.test_unit = unit
            panel.test_home = home
            yield panel
        finally:
            if started:
                subprocess.run(["sudo", "-n", "systemctl", "stop", unit], capture_output=True, timeout=35)
                assert subprocess.run(["systemctl", "is-active", "--quiet", unit]).returncode != 0
            root("rm", "-rf", "--one-file-system", "--", str(home))
