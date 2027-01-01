"""Manual destructive retention test. Only run in an offline throwaway QEMU."""
from datetime import datetime, timedelta, timezone
from pathlib import Path
import os
import time
import uuid

from lab_services import connect, mutate, root
from lab_ssh_config import guest_only


def main():
    guest_only()
    assert os.environ.get("ARIVO_LAB_RETENTION") == "yes"
    assert all(row.split(":")[0].strip() == "lo"
               for row in Path("/proc/net/dev").read_text().splitlines()[2:])
    panel = connect()
    before = panel.node("cleanup-policy")
    assert before["server_sources"] and before["policy"]["mode"] == "off"
    name = "fixture-" + uuid.uuid4().hex[:10]
    folder = "/srv/" + name + "/logs"
    archived = "/var/log/" + name + ".log.1"
    package = "/var/cache/apt/archives/" + name + "_1.0_all.deb"
    app_log = folder + "/old.log"
    keep = folder + "/backup.sql"
    live = folder + "/live.log"
    root("install", "-d", "-m", "0755", folder, "/var/cache/apt/archives")
    root("touch", "-d", "30 days ago", archived, package, app_log, keep, live)
    custom = dict(path=folder, days=14, kind="logs")
    rules = before["policy"] | dict(selected=[False]*4, server=dict(
        journal=30, apt=14, rotated=14, folders=[custom]))
    alias = "/srv/" + name + "-alias"
    root("install", "-d", "-m", "0755", alias)
    root("mount", "--bind", "/srv/" + name, alias)
    try:
        # Even with identical inodes the mount changes the authorized source.
        attempt = rules | dict(server=dict(folders=[custom | dict(path=alias + "/logs")]))
        blocked = panel.node("cleanup-preview", {"policy":attempt}, 400)
        assert "local folders" in blocked["error"] and alias in blocked["error"], blocked
        assert Path(app_log).is_file()
        print("ok  a bind mount above the selected log directory stops the preview")
    finally:
        root("umount", alias)
    with open(live, "rb"):
        draft = panel.node("cleanup-preview", {"policy":rules})
        assert draft["draft"] and not draft.get("confirmed") and not draft["selectable"]
        assert panel.node("cleanup-policy")["policy"] == before["policy"]
        panel.node("save-cleanup", dict(request_id=str(uuid.uuid4()), policy=rules, expected=before["policy"]))
        panel.node("save-cleanup", dict(request_id=str(uuid.uuid4()), policy=rules, expected=before["policy"]),400)
        plan = panel.node("cleanup-preview")
        chosen = [f for f in plan["items"] if f["kind"] == 4 or f["name"] in (archived, package, app_log)]
        assert len(chosen) == 4 and plan["journal"] and plan["server"]["active"] >= 1, (
            len(chosen), plan["server"])
        assert not any(f["name"] in (keep, live) for f in plan["items"])
        only = [f["id"] for f in chosen]
        confirm = panel.node("cleanup-preview", {"only":only})["confirmed"]
        # Even re-saving identical rules cancels both forms of consent.
        active = panel.node("cleanup-policy")
        mutate(panel, "save-cleanup", policy=rules, expected_revision=active["revision"])
        assert panel.node("cleanup-policy")["revision"] != active["revision"]
        for prior in (dict(confirmed=plan["confirmed"]), dict(confirmed=confirm, only=only)):
            refusal = mutate(panel, "cleanup-run", expected=400, **prior)
            assert refusal["presentation"]["key"] == "server.clean_run.changed", refusal
            assert "Reopen the preview" in refusal["error"], refusal
            for path in (archived, package, app_log, keep, live):
                root("test", "-f", path)
        print("ok  identical rule save revokes full and selective preview consent")
        fresh = panel.node("cleanup-preview", {"only":only})["confirmed"]
        assert fresh != confirm
        done = mutate(panel, "cleanup-run", only=only, confirmed=fresh)
        assert done["count"] == 4 and done["journal_done"]
        root("journalctl", "--disk-usage")
        for path in (archived, package, app_log):
            root("test", "!", "-e", path)
        for path in (keep, live):
            root("test", "-f", path)
        print("ok  real systemd rotation and selected rotated log, APT and closed app files only")
    normal = root("journalctl","--no-pager","-b","-o","cat","_PID=1").splitlines()
    routine = [x for x in normal if "arivo-broker@" in x and
               (x.startswith(("Starting ", "Started ")) or x.endswith("Deactivated successfully."))]
    print("ok  number of broker lifecycle lines under current systemd policy",len(routine))
    moscow = timezone(timedelta(hours=3))
    for mode in ("report", "auto"):
        slot = (datetime.now(moscow)+timedelta(seconds=70)).replace(second=0, microsecond=0)
        policy = rules | dict(hour=slot.hour, minute=slot.minute, weekday=0, mode=mode,
                              server=dict(folders=[custom]))
        mutate(panel, "save-cleanup", policy=policy)
        due = int(slot.timestamp())
        assert panel.node("cleanup-policy")["schedule"]["next"] == due
        while time.time() < due + 25:
            state = panel.node("cleanup-policy")["schedule"]
            last = state["last"] or {}
            if last.get("slot") == due and last.get("state") != "running":
                break
            time.sleep(1)
        assert last["slot"] == due and last["state"] == "done" and last["count"] == 1, last
        assert state["next"] == due + 86400
        assert Path(live).exists() == (mode == "report")
        assert Path(keep).exists()
        print("ok  real scheduled", mode, "at Moscow minute", slot.strftime("%H:%M"))
    mutate(panel, "save-cleanup", policy=before["policy"])


if __name__ == "__main__":
    main()
