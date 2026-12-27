from lab_services import connect, root, mutate
from control_scenarios import machine, policy
import os
import uuid


def main():
    panel = connect()
    path = "/var/lib/arivo-executor/cache/"
    file = path + uuid.uuid4().hex + ".tmp"
    keep = file + ".backup"
    root("install", "-d", "-m", "0700", path)
    root("touch", "-d", "30 days ago", file, keep)
    rules = panel.node("cleanup-policy")["policy"]
    rules.update(mode="report", selected=[False, True, False, False])
    mutate(panel, "save-cleanup", policy=rules)
    images = panel.node("cleanup-preview")
    busybox = root("docker", "image", "inspect", "-f", "{{.Id}}", "arivo-test:local")
    assert not any(i["id"] == busybox for i in images["items"])
    print("ok  cleanup_preview_excludes_foreign_container_image")
    rules.update(mode="report", selected=[False, False, True, False])
    mutate(panel, "save-cleanup", policy=rules)
    report = panel.node("cleanup-preview")
    assert any(row["name"] == os.path.basename(file) for row in report["items"])
    mutate(panel, "cleanup-run", expected=400, confirmed=report["confirmed"])
    root("test", "-f", file)
    print("ok  cleanup_report_never_deletes")
    rules["mode"] = "off"
    mutate(panel, "save-cleanup", policy=rules)
    report = panel.node("cleanup-preview")
    root("touch", file)
    mutate(panel, "cleanup-run", expected=400, confirmed=report["confirmed"])
    root("test", "-f", file)
    second = path + uuid.uuid4().hex + ".tmp"
    root("touch", "-d", "30 days ago", file, second)
    initial = panel.node("cleanup-preview")
    only = [next(i["id"] for i in initial["items"] if i["name"] == os.path.basename(second))]
    chosen = panel.node("cleanup-preview", {"only": only})
    assert chosen["count"] == 1 and chosen["items"][0]["id"] == only[0]
    assert chosen["confirmed"] != initial["confirmed"] and chosen["snapshot"] == initial["confirmed"]
    mutate(panel,"cleanup-run",expected=400,confirmed=chosen["confirmed"])
    agent = panel.send("panel/api-keys", dict(action="create",name="cleaner",
        policy=policy(zones=["servers"],rights=["read","delete"],mode="allow")))
    try:
        proposal = dict(request_id=str(uuid.uuid4()),only=only,confirmed=chosen["confirmed"])
        pending = machine(panel,agent["token"],"control/nodes/local/cleanup-run",proposal,202)
        assert pending["state"]=="pending" and pending["summary"]["Объекты"]==os.path.basename(second)
        root("test","-f",second)
        panel.send("panel/decision",dict(id=proposal["request_id"],approve=True))
    finally:
        panel.send("panel/api-keys",dict(action="revoke",id=agent["key"]["id"]))
    root("test","-f",file)
    root("test","!","-e",second)
    print("ok  cleanup_subset_requires_selected_token_and_preserves_every_unselected_file")
    preview = panel.node("cleanup-preview")
    done = mutate(panel, "cleanup-run", confirmed=preview["confirmed"])
    assert done["count"] == preview["count"]
    root("test", "!", "-e", file)
    root("test", "-e", keep)
    print("ok  stale_preview_refused_and_foreign_backup_preserved")


if __name__ == "__main__":
    main()
