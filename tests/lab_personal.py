"""Independent test instances only. Invoked by the installed disposable Git fixture."""
import json
import uuid
from lab_external import build
from lab_remove_instance import key, projects, remove
from lab_services import mutate, require_guest, root


def saved(panel, app, secret):
    origin = dict(id=app["id"], release=app["runtime"]["release"])
    draft = panel.node("personal-preview", origin)
    assert secret not in json.dumps(draft)
    request = origin | dict(node="local", name=app["project"], plan=draft["plan"], confirm=True)
    panel.send("panel/personal-save", request | dict(plan="stale"), 400)
    entry = panel.send("panel/personal-save", request)
    result = panel.send("panel/personal-template", dict(id=entry["id"]))
    assert secret not in json.dumps(result) and result["recipe"] == draft["recipe"]
    assert projects(panel)[app["id"]]["runtime"]["release"] == origin["release"]
    return result


def discard(panel, item):
    panel.send("panel/personal-delete", dict(id=item["id"], plan=item["plan"], confirm=True))


def polling(panel, url, path, run, commit):
    require_guest()
    project = "profile" + uuid.uuid4().hex[:8]
    run(path, "git", "switch", "-c", project)
    apps = []
    try:
        # The program does not connect to a real messaging provider.
        (path / "bot.py").write_text(
            "import os, time\n"
            "from pathlib import Path\n"
            "assert not os.getenv('PORT')\n"
            "Path(os.environ['STATE_DIRECTORY'], 'profile').write_text(os.environ['BOT_TOKEN'])\n"
            "time.sleep(900)\n")
        revision = commit(path, "polling example")
        files = mutate(panel, "detect", repo=url, branch=project)
        assert files["commit"] == revision and projects(panel).get(project + ":prod") is None
        preset = next(r for r in files["profiles"] if r["id"] == "python-bot")
        assert preset["mode"] == "bot" and preset["port"] == 0 and not preset["build"]
        secret = "fresh" + uuid.uuid4().hex
        cfg = dict(project=project, instance="prod", method=preset["method"], start=preset["start"],
                   port=preset["port"], repo=url, branch=project, env={"BOT_TOKEN": secret})
        mutate(panel, "deploy", expected=400, config=cfg, delivery="webhook")
        source = mutate(panel, "deploy", config=cfg, delivery="polling")
        apps.append(source)
        assert source["runtime"]["running"] and not source["runtime"]["endpoint"]
        assert not source["domains"] and not source["port"] and not source["publish"]
        assert root("cat", "/var/lib/" + key(source) + "/profile") == secret
        entry = saved(panel, source, secret)
        clone = entry["recipe"]["config"]
        assert clone["start"] == preset["start"] and clone["env"] == {}
        clone["env"]["BOT_TOKEN"] = "independent"
        copied = mutate(panel, "deploy", config=clone, delivery="polling")
        apps.append(copied)
        discard(panel, entry)
        assert source["id"] != copied["id"]
        assert root("cat", "/var/lib/" + key(copied) + "/profile") == "independent"
        assert root("cat", "/var/lib/" + key(source) + "/profile") == secret
        assert projects(panel)[source["id"]]["runtime"]["release"] == source["runtime"]["release"]
        print("ok  polling bot starts without port, webhook needs an address, template creates isolated instance")
        # A site serves only its public output, with Caddy as an unprivileged
        # project process. No change to the server's proxy mode or DNS.
        from lab_domains import free_port
        from urllib.request import build_opener, ProxyHandler
        from urllib.error import HTTPError
        web = path / "public"
        web.mkdir()
        (web / "index.html").write_text("arivo-static-fixture")
        (web / ".env").write_text("skip-me")
        (web / "link.html").symlink_to(".env")
        commit(path,"static site")
        files = mutate(panel,"detect",repo=url,branch=project)
        static=next(p for p in files["profiles"] if p["id"]=="static")
        port=free_port()
        site=mutate(panel,"deploy",config=dict(project=project,instance="site",method=static["method"],
            repo=url,branch=project,build=static["build"],start=static["start"],port=port,health="/"))
        apps.append(site)
        assert site["runtime"]["endpoint"]=="127.0.0.1:"+str(port)
        client=build_opener(ProxyHandler({}))
        base="http://127.0.0.1:"+str(port)
        with client.open(base+"/",timeout=8) as response:
            assert response.read()==b"arivo-static-fixture"
        for name in ("/.env","/link.html"):
            try:
                client.open(base+name,timeout=8)
                raise AssertionError("Private file presented by static site")
            except HTTPError as exc:
                assert exc.code==404
        print("ok  isolated local static site profile without hidden files or symbolic links")
    finally:
        run(path, "git", "switch", "main")
        for app in reversed(apps):
            remove(panel, app, True)


def compose(panel):
    require_guest()
    project = "draft" + uuid.uuid4().hex[:8]
    image = project + ":local"
    secret = "private" + uuid.uuid4().hex
    build(image, "1")
    apps = []
    try:
        yaml = json.dumps({"services": {"web": dict(image=image, pull_policy="never", init=True,
            stop_grace_period="1s", environment={"TOKEN":secret}, volumes=["store:/data"])},
            "volumes": {"store": {}}})
        config = dict(project=project, instance="prod", method="compose", service="web",
                      source="compose.yaml", compose_yaml=yaml)
        initial = mutate(panel, "preview", config=config)
        original = mutate(panel, "deploy", config=config, preview=initial["hash"])
        apps.append(original)
        container = original["runtime"]["primary"].split(":",1)[1]
        root("docker", "exec", container, "/bin/busybox", "touch", "/data/existing")
        entry = saved(panel, original, secret)
        clone = entry["recipe"]["config"]
        assert entry["recipe"]["volumes"] == ["store"] and "template" not in clone
        assert mutate(panel, "preview", config=clone)["missing"] == ["TOKEN"]
        clone["env"]["TOKEN"] = "fresh"
        review = mutate(panel, "preview", config=clone)
        assert not review["missing"]
        copied = mutate(panel, "deploy", config=clone, preview=review["hash"])
        apps.append(copied)
        new_container = copied["runtime"]["primary"].split(":",1)[1]
        assert container != new_container
        root("docker", "exec", new_container, "/bin/busybox", "test", "!", "-e", "/data/existing")
        root("docker", "exec", container, "/bin/busybox", "test", "-e", "/data/existing")
        # The minimal test image includes ash but not the printenv applet.
        # Read only our synthetic value from the actual running container.
        for name, expected in ((new_container, "fresh"), (container, secret)):
            assert root("docker", "exec", name, "/bin/sh", "-ec", 'printf "%s" "$TOKEN"') == expected
        discard(panel, entry)
        print("ok  reusable Compose contains no environment values, source volume untouched, fresh data required")
    finally:
        for app in reversed(apps):
            remove(panel, app, True)
        root("docker", "image", "rm", "--no-prune", image)
