"""Local GitHub-compatible push using a temporary HTTPS origin in a lab VM."""
import hashlib
import hmac
import json
import os
import shutil
import ssl
import subprocess
import tempfile
import threading
import uuid
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler
from pathlib import Path
from urllib import request, parse
from lab_services import connect, root, mutate


class GitEndpoint(BaseHTTPRequestHandler):
    def exchange(self):
        path = parse.urlsplit(self.path)
        n = int(self.headers.get("Content-Length", 0))
        opts = dict(GIT_PROJECT_ROOT=self.server.base, GIT_HTTP_EXPORT_ALL="1",
                    PATH_INFO=path.path, QUERY_STRING=path.query, REQUEST_METHOD=self.command,
                    CONTENT_TYPE=self.headers.get("Content-Type", ""), CONTENT_LENGTH=str(n))
        response = subprocess.run(["git", "http-backend"], input=self.rfile.read(n),
                                  capture_output=True, env=os.environ | opts, check=True).stdout
        hdr, body = response.split(b"\r\n\r\n", 1)
        self.send_response(200)
        for header in hdr.decode().splitlines():
            k, val = header.split(":", 1)
            self.send_header(k, val.strip())
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = exchange

    def log_message(self, fmt, *args):
        pass


def run(path, *args):
    return subprocess.check_output(args, cwd=path, stderr=subprocess.DEVNULL).decode().strip()


def check_actions(p, url, path):
    project = "git" + uuid.uuid4().hex[:6]
    common = dict(repo=url, branch="main")
    hints = mutate(p, "detect", **common)
    assert set(hints["files"]) == {"Dockerfile", "compose.yaml", "Makefile"}
    print("ok  git_detect_without_build")
    base = dict(project=project, **common, instance="prod", method="systemd",
                source="app.sh", build="chmod +x app.sh")
    first = mutate(p, "deploy", config=base)
    extra = mutate(p, "deploy", config=base | dict(instance="dev", method="compose",
                                                   service="api", source="compose.yaml", build=""))
    assert first["runtime"]["revision"] == extra["runtime"]["revision"]
    rule = dict(mode="selected", branches=["main"], max=0, watch=["prod"], pattern="")
    hook = mutate(p, "save-rule", project=project, rule=rule)
    (path / "change").write_text("next")
    run(path, "git", "add", "change")
    run(path, "git", "commit", "-m", "update")
    oid = run(path, "git", "rev-parse", "HEAD")
    msg = json.dumps({"ref": "refs/heads/main", "repository": {"clone_url": url},
                      "after": oid}).encode()
    mac = hmac.new(hook["secret"].encode(), msg, hashlib.sha256).hexdigest()
    push = request.Request(p.base + "/hooks/local/" + hook["id"], data=msg, headers={
        "Content-Type": "application/json", "X-GitHub-Event": "push", "X-Hub-Signature-256": "sha256="+mac})
    with request.urlopen(push, timeout=100) as response:
        assert json.load(response)["updated"] == 1
    with request.urlopen(push, timeout=30) as response:
        assert json.load(response)["duplicate"] is True
    items = {d["id"]: d for d in p.node("projects")}
    assert items[first["id"]]["runtime"]["revision"] == oid
    assert items[first["id"]]["method"] == "systemd"
    assert items[extra["id"]]["runtime"] == extra["runtime"]
    print("ok  signed_git_event_updates_only_selected_instance_once")
    for item in [first, extra]:
        mutate(p, "lifecycle", id=item["id"], action="stop")


def main():
    panel = connect()
    with tempfile.TemporaryDirectory() as folder:
        repo = Path(folder) / "sample.git"
        repo.mkdir()
        run(repo, "git", "init", "-b", "main")
        run(repo, "git", "config", "user.name", "Integration test")
        run(repo, "git", "config", "user.email", "test@example.invalid")
        (repo / "app.sh").write_text("#!/bin/sh\nexec /bin/sleep 1200\n")
        (repo / "Makefile").write_text("all:\n\tfalse\n")
        (repo / "Dockerfile").write_text("FROM arivo-test:local\nCMD [\"/bin/busybox\",\"sleep\",\"1111\"]\n")
        (repo / "compose.yaml").write_text("services:\n  api:\n    image: arivo-test:local\n    command: ['/bin/busybox','sleep','1111']\n")
        run(repo, "git", "add", ".")
        run(repo, "git", "commit", "-m", "start")
        run(folder, "openssl", "req", "-x509", "-nodes", "-days", "1", "-newkey", "rsa:2048",
            "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
            "-keyout", "key.pem", "-out", "cert.pem")
        ca = "/usr/local/share/ca-certificates/arivo-git-" + uuid.uuid4().hex + ".crt"
        root("install", "-m", "0644", str(Path(folder) / "cert.pem"), ca)
        try:
            root("update-ca-certificates")
            with ThreadingHTTPServer(("127.0.0.1", 0), GitEndpoint) as server:
                server.base = folder
                context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                context.load_cert_chain(Path(folder) / "cert.pem", Path(folder) / "key.pem")
                server.socket = context.wrap_socket(server.socket, server_side=True)
                worker = threading.Thread(target=server.serve_forever, daemon=True)
                worker.start()
                try:
                    check_actions(panel, f"https://localhost:{server.server_port}/sample.git", repo)
                finally:
                    server.shutdown()
                    worker.join()
        finally:
            root("unlink", ca)
            root("update-ca-certificates")


if __name__ == "__main__":
    main()
