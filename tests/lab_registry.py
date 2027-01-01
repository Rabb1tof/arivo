"""A mutable registry tag behind TLS. This fixture never contacts a public hub."""
import base64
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
from lab_services import connect, mutate, require_guest, root, stoppable
from lab_remove_instance import projects, remove
from lab_dependency_update import confirm, registry_update
from lab_git import GitEndpoint, commit, notify, run as git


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
        config["config"] = {"Cmd": ["/bin/sh", "-ec", stoppable("/bin/busybox sleep 1800")],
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
        if self.server.password:
            auth = "Basic " + base64.b64encode(("reader:" + self.server.password).encode()).decode()
            if self.headers.get("Authorization") != auth:
                self.send_response(401)
                self.send_header("WWW-Authenticate", 'Basic realm="Private registry"')
                self.send_header("Docker-Distribution-Api-Version", "registry/2.0")
                self.end_headers()
                return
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


def private_stack(panel, folder, context, registry, tag, access, name, server, versions):
    """Fetch a private Compose recipe and its image with independent grants."""
    project_dir = Path(folder) / "stack.git"
    project_dir.mkdir()
    git(project_dir, "git", "init", "-b", "main")
    git(project_dir, "git", "config", "user.name", "Integration test")
    git(project_dir, "git", "config", "user.email", "test@example.invalid")
    (project_dir / "compose.yaml").write_text(f"services:\n  web:\n    image: {tag}\n    pull_policy: always\n")
    commit(project_dir, "private stack")
    with ThreadingHTTPServer(("127.0.0.1", 0), GitEndpoint) as remote:
        remote.base, remote.access = folder, uuid.uuid4().hex
        remote.repo = f"https://127.0.0.1:{remote.server_port}/stack.git"
        remote.socket = context.wrap_socket(remote.socket, server_side=True)
        worker = threading.Thread(target=remote.serve_forever, daemon=True)
        worker.start()
        try:
            git_id = mutate(panel, "source-access", action="save", scope="once", project=name, kind="git",
                            target=remote.repo, login="reader", secret=remote.access)["id"]
            cfg = dict(project=name, instance="stack", method="compose", repo=remote.repo, branch="main",
                       source="compose.yaml", service="web",
                       connections={"git":git_id,"registries":{registry:access}})
            preview = mutate(panel, "preview", config=cfg)
            assert preview["images"] == {"web":tag}
            live = mutate(panel,"deploy",config=cfg,preview=preview["hash"])
            assert live["runtime"]["running"] and "git" not in live["connections"]
            assert remote.access not in json.dumps([preview, live])
            remove(panel, live, True)
            print("ok  private_git_compose_and_registry_with_distinct_access")
            # Keep the mutable tag on A while applying B by immutable digest.
            # Re-reading the tag for an env-only edit would silently undo B.
            (project_dir / "compose.yaml").write_text(
                f"services:\n  web:\n    image: {tag}\n    pull_policy: missing\n")
            original = commit(project_dir, "use the installed image")
            grant = mutate(panel, "source-access", action="save", scope="project", project=name,
                           kind="git", target=remote.repo, login="reader", secret=remote.access)
            cfg["connections"]["git"] = grant["id"]
            cfg["instance"] = "pin"
            preview = mutate(panel, "preview", config=cfg)
            assert preview["revision"] == original
            live = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
            assert live["runtime"]["revision"]==original
            def running_id(instance):
                primary = instance["runtime"]["primary"]
                assert primary.startswith("docker:")
                return root("docker", "inspect", "-f", "{{.Image}}", primary.removeprefix("docker:"))

            old_tag = root("docker", "image", "inspect", "-f", "{{.Id}}", tag)
            assert running_id(live) == old_tag
            server.version = versions[1]
            plan = panel.node("dependency-plan", dict(id=live["id"], release=live["runtime"]["release"],
                                                     reference="main"))
            assert plan["changed"] and any(row["manifest"] == digest(versions[1]) for row in plan["artifacts"])
            result = mutate(panel, "dependency-apply", **confirm(plan))
            updated = projects(panel)[live["id"]]
            updated_id = running_id(updated)
            assert result["healthy"] and updated_id != old_tag and updated["runtime"]["revision"] == original
            assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == old_tag
            edit = dict(config=cfg | dict(env={"ARIVO_PIN_TEST": "changed"}), edit=True, merge_env=True,
                        expected_config=updated["config_version"])
            preview = mutate(panel, "preview", **edit)
            assert preview["revision"] == original and "Образы Compose" not in preview["deployment_review"]
            edited = mutate(panel, "deploy", **edit, preview=preview["hash"], reviewed_revision=original)
            assert edited["runtime"]["revision"] == original and "ARIVO_PIN_TEST" in edited["variables"]
            assert edited["runtime"]["registry_manifests"] == updated["runtime"]["registry_manifests"]
            assert running_id(edited) == updated_id
            assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == old_tag
            hook = mutate(panel, "save-rule", project=name, rule=dict(mode="existing", watch=["pin"]))
            (project_dir / "README.md").write_text("Documentation change\n")
            git(project_dir, "git", "add", "README.md")
            git(project_dir, "git", "commit", "-m", "docs only")
            changed = git(project_dir, "git", "rev-parse", "HEAD")
            preview = mutate(panel, "preview", **(edit | dict(expected_config=edited["config_version"])))
            assert preview["revision"] == changed and "Образы Compose" not in preview["deployment_review"]
            assert notify(panel, hook, remote.repo, "main", changed)["updated"] == 1
            pushed = projects(panel)[live["id"]]
            assert pushed["runtime"]["revision"] == changed and running_id(pushed) == updated_id
            assert pushed["runtime"]["registry_manifests"] == edited["runtime"]["registry_manifests"]
            assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == old_tag

            # A new selector must wait for a fresh manual deployment review.
            selected = registry + "/check@" + digest(versions[2])
            (project_dir / "compose.yaml").write_text(
                f"services:\n  web:\n    image: {selected}\n    pull_policy: missing\n")
            proposed = commit(project_dir, "review an explicit image change")
            notify(panel, hook, remote.repo, "main", proposed, expected=409, blocked_id=live["id"])
            assert running_id(pushed) == updated_id
            manual = edit | dict(expected_config=pushed["config_version"])
            preview = mutate(panel, "preview", **manual)
            assert preview["revision"] == proposed and "web" in preview["deployment_review"]["Образы Compose"]
            accepted = mutate(panel, "deploy", **manual, preview=preview["hash"], reviewed_revision=proposed)
            # The daemon may report the manifest id rather than the config
            # digest. Match the exact reviewed reference in the same store.
            actual = running_id(accepted)
            selected_id = root("docker", "image", "inspect", "-f", "{{.Id}}", selected)
            label = root("docker", "inspect", "-f", '{{index .Config.Labels "test.release"}}',
                         accepted["runtime"]["primary"].removeprefix("docker:"))
            assert actual == selected_id and actual not in (old_tag, updated_id) and label == "2", dict(
                selected=actual == selected_id, original=actual == old_tag, prior=actual == updated_id,
                manifest=actual == digest(versions[2]), config=actual == json.loads(versions[2])["config"]["digest"],
                correct_label=label == "2")
            assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == old_tag
            assert live["runtime"]["release"] != accepted["runtime"]["release"]
            assert all(row["runtime"]["lineage"] == live["runtime"]["release"]
                       for row in (live, updated, edited, pushed, accepted))
            remove(panel, accepted, True)
            print("ok  private_git_compose_keeps_digest_on_push_and_requires_review_for_changed_image")
        finally:
            server.version = versions[0]
            remote.shutdown()
            worker.join()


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
        server.password = uuid.uuid4().hex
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
            grant = mutate(panel, "source-access", action="save", kind="registry", scope="project",
                           project=name, target=registry, login="reader", secret=server.password)
            assert server.password not in json.dumps(grant)
            mutate(panel, "source-access", action="image", image=tag, project=name, expected=400)
            checked = mutate(panel, "source-access", action="image", image=tag, project=name, id=grant["id"])
            assert checked["digest"] == digest(versions[0]) and server.layer_reads == 0
            app = mutate(panel, "deploy", config=dict(project=name, instance="prod", method="docker", source=tag,
                         connections={"registries": {registry: grant["id"]}}))
            assert app["runtime"]["running"] and server.password not in json.dumps(app)
            from lab_git import exercise_replacement
            exercise_replacement(panel,grant,app["id"],"reader",server,tag)
            private_stack(panel, loc, ctx, registry, tag, grant["id"], name, server, versions)
            server.version = versions[1]
            updates = mutate(panel,"project-version",id=app["id"])
            assert updates["available"]
            updated = mutate(panel, "deploy", update_id=app["id"], check=updates["check"])
            updated = registry_update(panel, updated, server, versions, tag, digest)
            remove(panel, updated, True)
            assert grant["id"] not in json.dumps(mutate(panel,"source-access",action="list"))
            print("ok  private_registry_no_anonymous_access_checked_download_update_and_revoke")
            server.password = None
            server.version = versions[0]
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
