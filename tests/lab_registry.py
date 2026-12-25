"""A mutable registry tag behind TLS. This fixture never contacts a public hub."""
import gzip
import hashlib
import io
import json
import re
import ssl
import subprocess
import tarfile
import tempfile
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from lab_domains import free_port
from lab_services import connect, mutate, require_guest, root


def digest(blob):
    return "sha256:" + hashlib.sha256(blob).hexdigest()


def snapshots():
    data = subprocess.check_output(["sudo", "-n", "docker", "save", "arivo-test:local"])
    blobs = {}
    versions = []
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        manifest = json.load(archive.extractfile("manifest.json"))[0]
        config = json.load(archive.extractfile(manifest["Config"]))
        layers = []
        for name in manifest["Layers"]:
            layer = archive.extractfile(name).read()
            if layer[:2] != b"\x1f\x8b":
                layer = gzip.compress(layer)
            blobs[digest(layer)] = layer
            layers.append(dict(mediaType="application/vnd.docker.image.rootfs.diff.tar.gzip",
                               digest=digest(layer), size=len(layer)))
    for n in range(3):
        config["config"] = {"Cmd": ["/bin/busybox", "sleep", "1800"],
                            "Labels": {"test.release": str(n)}}
        source = json.dumps(config).encode()
        blobs[digest(source)] = source
        body = json.dumps(dict(
            schemaVersion=2, mediaType="application/vnd.docker.distribution.manifest.v2+json",
            config=dict(mediaType="application/vnd.docker.container.image.v1+json",
                        digest=digest(source), size=len(source)), layers=layers,
        )).encode()
        blobs[digest(body)] = body
        versions.append(body)
    return blobs, versions


class Registry(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self):
        if self.path.rstrip("/") == "/v2":
            self.send_response(200)
            self.send_header("Docker-Distribution-Api-Version", "registry/2.0")
            self.end_headers()
            return
        path = re.fullmatch(r"/v2/check/(manifests|blobs)/(latest|sha256:[a-f0-9]{64})", self.path)
        if not path or self.server.unavailable:
            self.send_error(404)
            return
        kind, tag = path.groups()
        data = self.server.version if tag == "latest" else self.server.blobs.get(tag)
        if not data:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Docker-Content-Digest", digest(data))
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Type", "application/vnd.docker.distribution.manifest.v2+json"
                         if kind == "manifests" else "application/octet-stream")
        self.end_headers()
        if self.command == "GET":
            # Some clients fetch the small config to determine the platform.
            if kind == "blobs" and tag in self.server.layers:
                self.server.layer_reads += 1
            self.wfile.write(data)

    do_GET = do_HEAD = send


def run():
    require_guest()
    panel = connect()
    name = "reg" + uuid.uuid4().hex[:8]
    target = "docker:" + name
    port = free_port()
    registry = f"127.0.0.1:{port}"
    tag = registry + "/check:latest"
    ca = "/usr/local/share/ca-certificates/arivo-" + name + ".crt"
    directory = "/etc/docker/certs.d/" + registry
    with tempfile.TemporaryDirectory() as loc, ThreadingHTTPServer(("127.0.0.1", port), Registry) as server:
        server.blobs, versions = snapshots()
        server.version, server.unavailable, server.layer_reads = versions[0], False, 0
        server.layers = {layer["digest"] for v in versions for layer in json.loads(v)["layers"]}
        key, crt = Path(loc, "key"), Path(loc, "crt")
        subprocess.run(["openssl", "req", "-new", "-x509", "-nodes", "-days", "1",
                        "-newkey", "rsa:2048", "-keyout", key, "-out", crt, "-subj", "/CN=localhost",
                        "-addext", "subjectAltName=IP:127.0.0.1"], check=True, stderr=subprocess.DEVNULL)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(crt, key)
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        root("install", "-m", "644", str(crt), ca)
        root("install", "-d", "/etc/docker/certs.d")
        root("mkdir", directory)
        root("install", "-m", "644", str(crt), directory + "/ca.crt")
        root("update-ca-certificates")
        try:
            root("docker", "pull", tag)
            container = root("docker", "run", "--name", name, "-d", tag)
            try:
                panel.node("services", {"refresh": True})
                mutate(panel, "service-config", id=target, manage=True)
                def check():
                    return mutate(panel, "service-control", id=target, action="check")
                assert not check()["available"] and check()["items"][0]["source"] == "registry"
                server.unavailable = True
                assert check()["items"][0]["source"] == "unknown"
                server.unavailable = False
                server.version = versions[1]
                before = server.layer_reads
                original_tag = root("docker", "image", "inspect", "-f", "{{.Id}}", tag)
                pending = check()
                assert pending["available"] and pending["items"][0]["latest"] == digest(versions[1])
                assert server.layer_reads == before
                assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == original_tag
                assert root("docker", "inspect", "-f", "{{.Id}}", name) == container
                server.version = versions[2]
                mutate(panel, "service-control", expected=400, id=target, action="update", check=pending["check"])
                assert root("docker", "inspect", "-f", "{{.Id}}", name) == container
                print("ok  registry_lookup_skips_layers_and_rejects_moved_tag")
                pending = check()
                result = mutate(panel, "service-control", id=target, action="update", check=pending["check"])
                assert result["updated"] == 1
                assert root("docker", "inspect", "-f", "{{.Id}}", name) != container
                assert not check()["available"]
                print("ok  registry_update_pulls_reviewed_digest_and_confirms_current_version")
            finally:
                root("docker", "rm", "-f", name)
        finally:
            server.shutdown()
            worker.join()
            root("unlink", directory + "/ca.crt")
            root("rmdir", directory)
            root("unlink", ca)
            root("update-ca-certificates")


if __name__ == "__main__":
    run()
