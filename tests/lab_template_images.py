"""Real upgrade and image selection in an offline disposable Docker VM.

Both binaries embed tests/fixtures/template-images.yaml for IT-Tools.
The candidate also embeds the linked-images.yaml fixture for n8n.
Build with tests/build_template_image_lab.sh. Never edit a live receipt.
"""
import contextlib
import hashlib
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.request import urlopen
import uuid

from http_smoke import Panel
from lab_registry import Registry, digest, snapshots
from lab_linked_images import run as linked_images
from lab_remove_instance import projects
from lab_services import mutate, owner_code, require_guest, root, stoppable
from lab_upgrade import INSTALLED, login_owner, publish_fixture, publish_preview, version, wait_until

PORT = 54991
HOST = f"127.0.0.1:{PORT}"
IMAGE = HOST + "/check:"
FIRST, SECOND = "1.2.3", "1.2.4"
SOURCE = hashlib.sha256(Path("tests/fixtures/template-images.yaml").read_bytes()).hexdigest()


class Tags(Registry):
    def send(self):
        # The fixture images share one blob store. Each repository has its
        # own mutable tag mapping and publishes versions independently.
        parts = self.path.split("/", 3)
        if len(parts) != 4 or parts[1] != "v2" or parts[2] not in self.server.groups:
            return super().send()
        tags = self.server.groups[parts[2]]
        self.path = "/v2/check/" + parts[3]
        if self.path.startswith("/v2/check/tags/list?") and not self.server.unavailable:
            self.server.lookups += 1
            reply = json.dumps(dict(name=parts[2], tags=sorted(tags))).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(reply)))
            self.end_headers()
            if self.command == "GET":
                self.wfile.write(reply)
            return
        prefix = "/v2/check/manifests/"
        if self.path.startswith(prefix):
            tag = self.path[len(prefix):]
            if tag in tags:
                self.path = prefix + digest(tags[tag])
            elif tag == "latest":
                self.send_error(404)
                return
        super().send()

    do_GET = do_HEAD = send


def fixture_images(server):
    server.blobs, base = snapshots()
    server.password, server.layer_reads, server.lookups, server.unavailable = None, 0, 0, False
    manifest = json.loads(base[0])
    server.layers = {s["digest"] for s in manifest["layers"]}
    config = json.loads(server.blobs[manifest["config"]["digest"]])
    images = {}
    for marker in ("A", "B", "FAIL", "ARM"):
        config["config"] = {
            "Cmd": ["/bin/sh", "-ec",
                    f"/bin/busybox mkdir -p /tmp/site; echo {marker} >/tmp/site/index.html; "
                    + ("" if marker == "FAIL" else "echo ok >/tmp/site/health; ")
                    + stoppable("/bin/busybox httpd -f -p 80 -h /tmp/site")],
            "Labels": {"test.release": marker},
        }
        config["architecture"] = "arm64" if marker == "ARM" else "amd64"
        raw = json.dumps(config).encode()
        server.blobs[digest(raw)] = raw
        manifest["config"].update(digest=digest(raw), size=len(raw))
        body = json.dumps(manifest).encode()
        server.blobs[digest(body)] = body
        images[marker] = body
    server.tags = {FIRST: images["A"], "latest": images["A"]}
    server.groups = {"check": server.tags}
    return images


def tls(folder, server):
    ca = folder / "ca.crt"
    leaf = folder / "server.crt"
    key = folder / "server.key"
    flags = folder / "server.ext"
    flags.write_text("subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n")
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=folder, check=True, stderr=subprocess.DEVNULL)
    openssl("req", "-new", "-nodes", "-x509", "-newkey", "rsa:2048", "-keyout", "ca.key",
            "-days", "1", "-out", ca, "-subj", "/CN=Arivo lab registry CA",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("req", "-new", "-nodes", "-newkey", "rsa:2048", "-keyout", key, "-out", "server.csr",
            "-subj", "/CN=localhost")
    openssl("x509", "-req", "-in", "server.csr", "-CA", ca, "-CAkey", "ca.key", "-CAcreateserial",
            "-days", "1", "-extfile", flags, "-out", leaf)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(leaf, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    return ca


@contextlib.contextmanager
def registry(folder):
    with ThreadingHTTPServer(("127.0.0.1", PORT), Tags) as server:
        images = fixture_images(server)
        ca = tls(folder, server)
        authority = f"/etc/docker/certs.d/{HOST}"
        system = "/usr/local/share/ca-certificates/arivo-test-" + uuid.uuid4().hex + ".crt"
        root("install", "-d", "/etc/docker/certs.d")
        root("mkdir", authority)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            root("install", "-m", "644", str(ca), authority + "/ca.crt")
            root("install", "-m", "644", str(ca), system)
            root("update-ca-certificates")
            yield server, images
        finally:
            server.shutdown()
            worker.join(timeout=10)
            root("rm", "-f", system, authority + "/ca.crt")
            root("rmdir", authority)
            root("update-ca-certificates")


def config(project, tag=None):
    value = dict(project=project, instance="prod", method="compose", service="app",
                 source="templates/it-tools/compose.yaml", template="it-tools", port=80,
                 bind={"legacy": 18801, "second": 18802, "unmoved": 18803, "check": 18804,
                       "custom": 18805, "chosen": 18806}.get(project, 18807),
                 health="/health", env={"APP_SECRET": secrets.token_hex(16), "LABEL": "original"})
    if tag is not None:
        value["image_tag"] = tag
    return value


def install(panel, cfg):
    preview = mutate(panel, "preview", config=cfg)
    if "image_tag" in cfg:
        assert preview["template_hash"] == SOURCE and preview["hash"] != SOURCE
        assert preview["template_pins"][0]["reference"] == IMAGE + cfg["image_tag"]
    else:
        assert preview["hash"] == SOURCE
    app = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
    assert app["template_hash"] == SOURCE and app["runtime"]["running"]
    assert app.get("image_tag") == cfg.get("image_tag")
    return app["id"]


def target(app):
    return app["runtime"]["primary"].removeprefix("docker:")


def state(panel, key):
    app = projects(panel)[key]
    assert app["template_hash"] == SOURCE and app["runtime"]["running"]
    container = target(app)
    status = root("docker", "inspect", "-f", "{{.Id}}|{{.Image}}|{{.State.StartedAt}}|{{.State.Health.Status}}",
                  container).split("|")
    assert status[3] == "healthy"
    with urlopen(f"http://127.0.0.1:{app['bind']}/", timeout=5) as response:
        marker = response.read(64).decode().strip()
    return dict(key=app["id"], release=app["runtime"]["release"], tag=app.get("image_tag"),
                container=status[0], image=status[1], start=status[2], marker=marker,
                domains=app["domains"], ports=app.get("ports", []), bind=app["bind"])


def verify_image(record, body, marker):
    assert record["image"] in {digest(body), json.loads(body)["config"]["digest"]}
    assert record["marker"] == marker


def backup(panel, key):
    app = projects(panel)[key]
    destination = panel.node("backup-status", {"id": key})["destination"]
    proof = dict(id=key, running=True, release=app["runtime"]["release"],
                 destination=destination, confirm=True)
    saved = mutate(panel, "backup-create", **proof)
    assert saved["created"] and not saved["checked"]
    verified = mutate(panel, "backup-verify", id=key, snapshot=saved["snapshot"],
                      destination=destination, confirm=True, keep=False)
    assert verified["item"]["checked"] >= saved["created"]


def review(panel, key, tag):
    plan = panel.node("template-plan", dict(id=key, image_tag=tag))
    assert plan["installed"] == plan["revision"] == SOURCE and plan["proposed_tag"] == tag
    assert plan["services"][0]["to"] == IMAGE + tag
    return plan


def approval(plan):
    return dict(id=plan["id"], image_tag=plan["proposed_tag"],
                approval=dict(plan=plan["plan"], expires=plan["expires"], confirm=True,
                              major=plan.get("major", False), unknown_version=plan.get("unknown_version", False)))


def apply(panel, key, tag):
    plan = review(panel, key, tag)
    assert plan["changed"] and not plan["blocked"], plan["blocked"]
    result = mutate(panel, "template-apply", **approval(plan))
    assert result["healthy"] and result["image_tag"] == tag
    assert result["selection_only"] == plan["selection_only"]
    assert state(panel, key)["tag"] == tag
    return result


def update_arivo(panel, work, binary, key, channel, password, secret):
    publish_fixture(str(binary), key, work / "package", channel)
    target_version = version(str(binary))
    publish_preview(work, work / "package", channel, target_version)
    panel.send("panel/release-track", {"track": "prerelease"})
    check = panel.send("panel/check-release")
    assert check["release"]["available"] == target_version
    panel.send("panel/start-release", dict(ids=["local"], version=target_version,
                                          accept_prerelease=True, track="prerelease"))
    def done():
        status = json.loads(root("arivo", "update", "status"))
        return status["current"] == target_version and status["last"].get("state") == "done"
    wait_until(done, timeout=100)
    with binary.open("rb") as installed:
        assert root("sha256sum", INSTALLED).split()[0] == hashlib.file_digest(installed, "sha256").hexdigest()
    panel.token = None
    return login_owner(panel, password, secret)[1]


def check_offers(panel, keys):
    rows = panel.send("panel/update-center", {"node": "local"})["servers"][0]["rows"]
    for key in keys:
        check_versions(rows, key)
        match = [r for r in rows if r.get("project") == key and r.get("template_image_tags")]
        assert len(match) == 1, (key, [(r["kind"], r["status"]) for r in rows if r.get("project") == key])
        assert match[0]["source"] == IMAGE + FIRST
        assert any(o["kind"] == "tag" and o["version"] == SECOND for o in match[0]["offers"])


def check_versions(rows, key):
    versions = {r["kind"]: r["version"] for r in rows if r.get("project") == key}
    assert versions["app"] == "" and versions["template"] == FIRST


def scans(panel, server, keys):
    seen = server.lookups
    job = panel.send("panel/job-save", {"job": dict(action="updates", targets=["local"], source="apps",
        paused=False, notify=False, title="Image offers", zone="UTC", cron="* * * * *")})
    try:
        def finished():
            item = next(j for j in panel.send("panel/jobs")["jobs"] if j["id"] == job["id"])
            if item.get("last") and not item["running"]:
                assert item["last"]["state"] == "done"
                return True
            return False
        wait_until(finished, timeout=145)
        assert server.lookups == seen + 1
        check_offers(panel, keys)
    finally:
        panel.send("panel/job-delete", {"id": job["id"]})
    seen = server.lookups
    panel.send("panel/scan-updates", {"node": "local", "source": "apps"})
    assert server.lookups == seen + 1
    check_offers(panel, keys)
    for key in keys:
        check = panel.node("template-plan", {"id": key})
        assert check["tag_offers"]["tag"] == SECOND
    print("ok  scheduled and manual scans offer a new version while the old tag and recipe stay unchanged")


def browse(action, owner):
    subprocess.run(["node", "tests/lab_template_images.cjs", action], input=json.dumps(owner), text=True,
                   check=True, timeout=240)
    owner["otp_step"] = int(time.time()) // 30


def check_settings(panel, key, cfg, label):
    checksum = root("docker", "exec", target(projects(panel)[key]), "/bin/sh", "-ec",
                    'test "$LABEL" = "$1" && printf %s "$APP_SECRET" | /bin/busybox sha256sum',
                    "check", label)
    assert checksum.split()[0] == hashlib.sha256(cfg["env"]["APP_SECRET"].encode()).hexdigest()


def exercise_changes(panel, server, images):
    a, b = images["A"], images["B"]
    key = "defaulttag:prod"
    server.tags["latest"] = a
    before = state(panel, key)
    assert not review(panel, key, "latest")["changed"]
    assert apply(panel, key, FIRST)["selection_only"]
    assert state(panel, key) == before | {"tag": FIRST}
    server.tags["latest"] = b
    assert not review(panel, key, FIRST)["changed"]
    assert review(panel, key, "latest")["changed"]
    print("ok  AC3 alias change saves without restart, unrelated tag movement has no effect")

    for name, tag in (("chosen", "latest"), ("custom", "local")):
        server.tags[tag] = a
        cfg = config(name, tag)
        key = install(panel, cfg)
        original = state(panel, key)
        server.tags[tag] = b
        plan = review(panel, key, tag)
        assert plan["changed"] and plan["needs_backup"]
        scan = mutate(panel, "project-version", id=key)
        assert scan["available"] and scan["items"][0]["source"] == "registry"
        assert scan["template_images"]["app_digest"] == original["image"]
        assert state(panel, key) == original
        server.unavailable = True
        try:
            mutate(panel, "lifecycle", id=key, action="restart")
            verify_image(state(panel, key), a, "A")
            edit = dict(edit=True, expected_config=projects(panel)[key]["config_version"],
                        merge_env=True, config=cfg | {"env": {"LABEL": "edited"}})
            del edit["config"]["image_tag"]
            preview = mutate(panel, "preview", **edit)
            mutate(panel, "deploy", preview=preview["hash"], **edit)
        finally:
            server.unavailable = False
        edited = state(panel, key)
        assert edited["tag"] == tag
        verify_image(edited, a, "A")
        backup(panel, key)
        reviewed = review(panel, key, tag)
        assert reviewed["unknown_version"] and not reviewed["blocked"], reviewed["blocked"]
        stale = approval(reviewed)
        stale["approval"]["unknown_version"] = False
        mutate(panel, "template-apply", **stale, expected=400)
        server.tags[tag] = a
        mutate(panel, "template-apply", **approval(reviewed), expected=400)
        verify_image(state(panel, key), a, "A")
        server.tags[tag] = b
        assert apply(panel, key, tag)["http"]
        verify_image(state(panel, key), b, "B")
        check_settings(panel,key,cfg,"edited")
        assert not mutate(panel, "project-version", id=key)["available"]
        # A local administrator may have moved the active or previous alias.
        # Discovery reads the verified release images and the running container.
        active = state(panel, key)
        name = "arivo-" + hashlib.sha256(key.encode()).hexdigest()[:16]
        running_alias = f"{name}-app:{active['release'][:12]}"
        root("docker", "tag", edited["image"], running_alias)
        try:
            scan = mutate(panel, "project-version", id=key)
            plan = review(panel, key, tag)
            assert not scan["available"] and not plan["changed"]
            assert scan["template_images"]["app_digest"] == active["image"]
            assert plan["services"][0]["current_digest"] == active["image"]
            assert state(panel, key) == active
        finally:
            root("docker", "tag", active["image"], running_alias)
        # Reject a changed rollback alias before stopping the healthy release.
        alias = f"{name}-app:{edited['release'][:12]}"
        assert root("docker", "image", "inspect", "-f", "{{.Id}}", alias) == edited["image"]
        root("docker", "tag", active["image"], alias)
        try:
            mutate(panel, "lifecycle", id=key, action="rollback", expected=400)
            assert state(panel, key) == active
        finally:
            root("docker", "tag", edited["image"], alias)
        mutate(panel, "lifecycle", id=key, action="rollback")
        restored = state(panel, key)
        assert restored["tag"] == tag and restored["release"] == edited["release"]
        verify_image(restored, a, "A")
        check_settings(panel,key,cfg,"edited")
    print("ok  AC2 moved latest and opaque tags, restart, edits, new review and exact rollback")

    server.tags["latest"] = a
    cfg = config("check", "latest")
    preview = mutate(panel, "preview", config=cfg)
    server.tags["latest"] = b
    mutate(panel, "deploy", config=cfg, preview=preview["hash"], expected=400)
    assert "check:prod" not in projects(panel)
    prior = state(panel, key)
    for invalid in ("", "other/repo:latest", "tag@sha256:wrong", ".bad", None):
        mutate(panel, "preview", config=cfg | {"image_tag": invalid}, expected=400)
        panel.node("template-plan", {"id": key, "image_tag": invalid}, expected=400)
    for unavailable in (False, True):
        server.unavailable = unavailable
        try:
            tag = "absent" if not unavailable else SECOND
            mutate(panel, "preview", config=cfg | {"image_tag": tag}, expected=400)
            assert review(panel, key, tag)["blocked"]
        finally:
            server.unavailable = False
    server.tags["wrong"] = images["ARM"]
    mutate(panel, "preview", config=cfg | {"image_tag": "wrong"}, expected=400)
    wrong = review(panel, key, "wrong")
    assert any(label["key"] == "server.recipe_update.platform" for label in wrong["blocked_labels"])
    mutate(panel, "template-apply", **approval(wrong), expected=400)
    server.tags["alias"] = a
    ready = review(panel, key, "alias")
    assert ready["selection_only"] and not ready["blocked"]
    previous_grants = panel.node("server-permissions")["enabled"]
    assert previous_grants and "route-targets" not in previous_grants
    try:
        root("arivo", "settings", "--profile", "observe")
        mutate(panel, "template-apply", **approval(ready), expected=400)
    finally:
        # Restore the actual 0.19 grants. Selecting the new all profile
        # would give this upgraded node additional routing authority.
        root("arivo", "settings", "--profile", "observe", "--enable", ",".join(previous_grants))
    assert panel.node("server-permissions")["enabled"] == previous_grants
    assert state(panel, key) == prior
    print("ok  AC4 stale installation and update, invalid, unavailable and wrong-platform targets")

    server.tags["unhealthy"] = images["FAIL"]
    backup(panel, key)
    plan = review(panel, key, "unhealthy")
    assert plan["changed"] and not plan["blocked"]
    mutate(panel, "template-apply", **approval(plan), expected=400)
    result = state(panel, key)
    assert result["release"] == prior["release"] and result["tag"] == prior["tag"]
    verify_image(result, a, "A")
    print("ok  AC6 failed health restored the original release, tag and exact image")


def run(previous, current):
    require_guest()
    assert os.environ.get("ARIVO_LAB_VM") == "yes" and not Path("/etc/arivo").exists()
    assert not Path(INSTALLED).exists() and not root("ip", "route", "show", "default")
    assert version(str(previous)) == "0.19.0-rc.1" and version(str(current)) == "0.20.0-rc.2"
    with tempfile.TemporaryDirectory() as workdir, registry(Path(workdir)) as (server, images):
        work = Path(workdir)
        key = work / "key.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)
        channel = Path(root("mktemp", "-d", "/opt/arivo-channel.XXXXXXXX"))
        publish_fixture(str(previous), key, work / "package", channel)
        setup = root("sh", str(channel / "install.sh"), "panel", "--local", "--profile", "all")
        panel = Panel("http://127.0.0.1:8731")
        password, secret = panel.enroll(owner_code(setup))
        print("stage  install previous template", flush=True)
        configs = {p+":prod": config(p) for p in ("legacy", "second", "unmoved")}
        legacy, second, sibling = [install(panel, cfg) for cfg in configs.values()]
        before = {k: state(panel, k) for k in (legacy, second, sibling)}
        for k, item in before.items():
            verify_image(item, images["A"], "A")
            root("docker", "exec", target(projects(panel)[k]), "/bin/sh", "-ec", "echo persistent >/data/proof")
        grants = panel.node("server-permissions")["enabled"]
        assert "route-targets" not in grants
        step = update_arivo(panel, work, current, key, channel, password, secret)
        assert grants == panel.node("server-permissions")["enabled"]
        assert before == {k: state(panel, k) for k in before}
        print("ok  upgraded real previous deployment without changing saved settings or running images")
        owner = dict(password=password, secret=secret, otp_step=step)
        settings = dict(kind="local", namespace="tags", password=secrets.token_urlsafe(27), keep=12)
        mutate(panel, "backup-save", initialize=True, settings=settings, stored=True)
        browse("install", owner)
        assert not json.loads(root("arivo","update","status"))["rollback"]
        manual, peer = "manual:prod", "peer:prod"
        assert state(panel, "defaulttag:prod")["tag"] == "latest"
        for k in (manual, peer):
            assert state(panel, k)["tag"] == FIRST
            verify_image(state(panel, k), images["A"], "A")
        server.tags[SECOND] = images["B"]
        assert review(panel, manual, SECOND)["needs_backup"]
        backup(panel, manual)
        baseline = {k: state(panel, k) for k in (manual, peer)}
        reads = server.layer_reads
        scans(panel, server, [manual, peer, legacy])
        browse("cancel", owner)
        assert server.layer_reads == reads and baseline == {k: state(panel, k) for k in baseline}
        browse("confirm", owner)
        assert state(panel, manual)["tag"] == SECOND
        verify_image(state(panel, manual), images["B"], "B")
        assert state(panel, peer) == baseline[peer]
        check_offers(panel, [peer])
        center = panel.send("panel/update-center", {"node": "local"})["servers"][0]
        check_versions(center["rows"], manual)
        assert not any(row.get("project") == manual and row.get("template_image_tags")
                       and row.get("offers") for row in center["rows"])
        print("ok  AC9 manual twins cancel without restart and install only on the confirmed instance")
        server.tags["latest"] = images["B"]
        for key_id, tag in ((legacy, SECOND), (second, "latest")):
            backup(panel, key_id)
            apply(panel, key_id, tag)
            app = state(panel, key_id)
            verify_image(app, images["B"], "B")
            check_settings(panel,key_id,configs[key_id],"original")
            for name in ("key", "domains", "bind", "ports"):
                assert app[name] == before[key_id][name]
            assert root("docker", "exec", target(projects(panel)[key_id]), "/bin/busybox", "cat", "/data/proof") == "persistent"
            assert state(panel, sibling) == before[sibling]
        mutate(panel, "lifecycle", id=legacy, action="rollback")
        restored = state(panel, legacy)
        assert restored["release"] == before[legacy]["release"] and restored["tag"] is None
        verify_image(restored, images["A"], "A")
        assert panel.node("server-permissions")["enabled"] == grants
        print("ok  AC8 both prior installs upgraded individually, preserving data, addresses and untouched peer")
        exercise_changes(panel, server, images)
        linked_images(panel, server, images)
        print("ok  template image lab complete")


if __name__ == "__main__":
    run(*[Path(name).resolve() for name in sys.argv[1:3]])
