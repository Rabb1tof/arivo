"""Install the exact generated curl command from a private loopback HTTPS mirror."""
import functools
import json
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import uuid

from lab_services import BASIC, require_guest, root


class Handler(SimpleHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass


def check_command(www, temp, channel):
    command = (www / "install-panel.txt").read_text()
    assert len(command.splitlines()) == 1
    assert command.startswith("(f=$(mktemp)") and "https://127.0.0.1:" in command
    assert "sha256sum -c" in command
    assert 'sh "$f" panel' in command
    subprocess.run(["sh", "-n", str(www / "install-agent.txt")], check=True)

    def invoke(should_succeed, stage="original", *, short=False):
        profiles = os.environ.get("ARIVO_CLI_PROFILE")
        run = f"curl -fsSL {channel}/install.sh | sh" if short else command
        result = subprocess.run(["bash", "-o", "pipefail", "-c", run], input=b"", timeout=100,
                                cwd=Path(profiles).parent if profiles else None,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                env=os.environ | {"TMPDIR": str(temp)})
        assert (result.returncode == 0) == should_succeed, ("installer exit", stage, result.returncode)
        assert not list(temp.iterdir()), "bootstrap did not clean its temporary file"
        if should_succeed:
            assert b"http://localhost:8731" in result.stdout
            assert b"https://" in result.stdout and b"SHA-256" in result.stdout
        else:
            assert not Path("/usr/local/bin/arivo").exists()

    for name in ("install.sh", "arivo-linux-x86_64.json", "arivo-linux-x86_64.sig", "arivo-linux-x86_64.gz"):
        target = www / name
        original = target.read_bytes()
        try:
            target.write_bytes(original[:4] + bytes([original[4] ^ 1]) + original[5:])
            invoke(False, name)
            if name != "install.sh":
                invoke(False, name, short=True)
        finally:
            target.write_bytes(original)
    print("ok  one_liner_refuses_changed_loader_manifest_signature_or_binary")
    invoke(True, short=True)
    policy="/etc/arivo/permissions.json"
    assert root("stat","-c","%u:%a",policy)=="0:600"
    assert set(json.loads(root("cat",policy))["enabled"]) == BASIC
    assert b"basic" in subprocess.check_output(["sh", str(www / "install.sh"), "--help"])
    root("arivo","settings","--profile","observe")
    assert json.loads(root("cat",policy))["enabled"] == []
    root("arivo","settings","--enable","app-logs")
    before = root("sha256sum", policy)
    invoke(True, short=True)
    assert root("sha256sum", policy) == before
    assert json.loads(root("cat",policy))["enabled"] == ["app-logs"]
    print("ok  fresh_panel_basic_and_narrow_profile_survive_verified_reinstall")
    assert "sudo arivo" not in root("arivo","settings","--show")
    root("arivo","settings","--profile","manual")
    assert "unlimited-writes" not in json.loads(root("cat",policy))["enabled"]
    root("arivo","settings","--profile","all")
    current=json.loads(root("cat",policy))
    assert {"updates","network","apps","clients","auto-deploy"}.issubset(current["enabled"])
    assert "unlimited-writes" in current["enabled"]
    assert current["schema"] == 4
    assert {"host-cleanup", "dpkg-recovery"}.issubset(current["enabled"])
    assert {"ssh", "ssh-admin", "ssh-password", "ssh-mfa", "ssh-protection", "ssh-terminal"}.issubset(current["enabled"])
    print("ok  readme_curl_pipe_installs_without_root_shell_or_interactive_stdin")
    pid = root("systemctl", "show", "arivo", "-p", "MainPID", "--value")
    invoke(True)
    assert json.loads(root("cat",policy))==current
    print("ok  local_permissions_require_opt_in_and_survive_reinstall")
    assert int(pid) > 0 and pid == root("systemctl", "show", "arivo", "-p", "MainPID", "--value")
    print("ok  one_liner_downloads_and_installs_over_verified_https")
    print("ok  same_binary_reinstall_does_not_restart_the_panel")
    for mode in ["--dry-run","--keep-apps --dry-run"]:
        subprocess.run(["bash","-o","pipefail","-c",f"curl -fsSL {channel}/uninstall.sh | sh -s -- {mode}"],
                       input=b"", check=True, timeout=100, stdout=subprocess.PIPE)
        assert Path("/usr/local/bin/arivo").is_file()
    print("ok  signed_uninstaller_preview_preserves_the_installation")


def main():
    require_guest()
    binary, key = sys.argv[1:3]
    assert not Path("/usr/local/bin/arivo").exists()
    with tempfile.TemporaryDirectory() as loc:
        base = Path(loc)
        www, tmp = base / "downloads", base / "client"
        tmp.mkdir()
        handler = functools.partial(Handler, directory=www)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            channel = f"https://127.0.0.1:{server.server_port}"
            subprocess.run(["sh", "packaging/package.sh", binary, key, www, channel], check=True)
            cert, private = base / "cert.pem", base / "key.pem"
            subprocess.run(["openssl", "req", "-x509", "-nodes", "-days", "1",
                            "-newkey", "rsa:2048", "-subj", "/CN=localhost",
                            "-addext", "subjectAltName=IP:127.0.0.1",
                            "-keyout", private, "-out", cert], check=True, stderr=subprocess.DEVNULL)
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(cert, private)
            server.socket = context.wrap_socket(server.socket, server_side=True)
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            ca = "/usr/local/share/ca-certificates/arivo-bootstrap-" + uuid.uuid4().hex + ".crt"
            root("install", "-m", "0644", str(cert), ca)
            try:
                root("update-ca-certificates")
                check_command(www, tmp, channel)
                root("arivo", "update", "check")
            finally:
                server.shutdown()
                worker.join()
                root("unlink", ca)
                root("update-ca-certificates")


if __name__ == "__main__":
    main()
