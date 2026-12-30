"""Installed catalog and application update checks, restricted to a fresh CI VM."""
import hashlib
import json
import os
import subprocess
import time
import uuid

from lab_domains import free_port
from lab_remove_instance import projects, remove, state
from lab_services import BASIC, connect, mutate, root


def checkpoint(file, content):
    assert file.startswith("/var/lib/arivo-executor/instances/arivo-")
    subprocess.run(["sudo", "-n", "tee", file], input=content, check=True,
                   stdout=subprocess.DEVNULL)
    root("chmod", "600", file)


def check_scheduled_fetch(panel):
    # The first catalog may not be published yet. Network failure also has to
    # produce a terminal result without damaging the installed catalog.
    initial = panel.node("catalog-status")["active"]
    job = panel.send("panel/job-save", {"job":dict(action="catalog", targets=["local"],
        paused=True, notify=False, title="Catalog probe", zone="UTC", cron="0 5 * * *")})
    panel.send("panel/job-run", {"id":job["id"]})
    for _ in range(90):
        row = next(j for j in panel.send("panel/jobs")["jobs"] if j["id"]==job["id"])
        if not row["running"]:
            break
        time.sleep(0.5)
    assert row["last"]["state"] in ("done", "failed") and row["last"]["targets"][0]["message"]
    assert panel.node("catalog-status")["active"] == initial
    panel.send("panel/job-delete", {"id":job["id"]})


def run():
    assert os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    panel = connect()
    check_scheduled_fetch(panel)
    config = dict(project="catalog"+uuid.uuid4().hex[:6],instance="test",method="compose",
                  source="templates/it-tools/compose.yaml",template="it-tools",service="app",
                  port=80,bind=free_port(),health="/")
    # Only the existing application owner in this hosted guest changes
    # profiles. Restore the exact previous grants before fixture removal.
    previous_grants = panel.node("server-permissions")["enabled"]
    assert "apps" in previous_grants
    key = None
    try:
        root("arivo", "settings", "--profile", "basic")
        assert set(panel.node("server-permissions")["enabled"]) == BASIC
        review = mutate(panel, "preview", config=config)
        app = mutate(panel, "deploy", config=config, preview=review["hash"])
        key = app["id"]
        assert panel.node("installed-recipe", {"id": key})["hash"] == app["template_hash"]
        target = app["runtime"]["targets"][0]
        services = panel.node("services", {"refresh": True})["items"]
        service = next(item for item in services if item["id"] == target)
        assert service["managed_by"] == key and service["monitor"]
        history = panel.node("service-log-read", {
            "id": target, "container": service["docker"]["id"], "period": 900
        })
        assert isinstance(history["lines"], list)
        assert panel.node("backup-status", {"id": key})["executor"]
        panel.node("log-export", {"target": "server:journal", "lines": 500}, 400)
        print("ok  basic_catalog_start_app_history_backup_status_and_refused_host_journal")
        # Go through the normal registry observation branch on a real tag.
        current = panel.node("template-plan",{"id":key})
        assert current["installed"] == current["revision"] == app["template_hash"]
        location = state(app)
        directory = location+"/"+app["runtime"]["release"]
        # Represent a prior recipe with the same image and a different restart
        # policy. Only the test's own receipt is changed, never the trusted key.
        old = json.loads(root("cat",location+"/active.json"))
        raw = root("cat",directory+"/template.yaml").replace("restart: unless-stopped","restart: always")+"\n"
        assert "restart: always" in raw
        previous = hashlib.sha256(raw.encode()).hexdigest()
        old["config"]["template_hash"] = previous
        checkpoint(directory+"/template.yaml",raw.encode())
        checkpoint(location+"/active.json",json.dumps(old,ensure_ascii=False).encode())
        plan = panel.node("template-plan", {"id":key})
        assert plan["changed"] and not plan["blocked"],plan["blocked"]
        assert plan["services"][0]["change"] == "configuration"
        assert plan["services"][0]["current_digest"] == plan["services"][0]["next_digest"]
        assert plan["installed"] == previous and plan["revision"] == app["template_hash"]
        approval={"plan":plan["plan"],"expires":plan["expires"],"confirm":True}
        mutate(panel,"template-apply",id=key,approval=approval|{"plan":"stale"},expected=400)
        updated=mutate(panel,"template-apply",id=key,approval=approval)
        assert updated["healthy"] and updated["http"] and updated["release"] != app["runtime"]["release"]
        assert projects(panel)[key]["bind"] == config["bind"]
        mutate(panel,"template-apply",id=key,approval=approval,expected=400)
        assert projects(panel)[key]["runtime"]["release"] == updated["release"]
        print("ok  scheduled catalog check, configuration-only upgrade, immutable image, HTTP, stale and replay refusal")
    finally:
        root("arivo", "settings", "--profile", "observe", "--enable", ",".join(previous_grants))
        assert panel.node("server-permissions")["enabled"] == previous_grants
        if key:
            remove(panel, projects(panel)[key], True)


if __name__=="__main__":
    run()
