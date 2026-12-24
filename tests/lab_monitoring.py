"""Two unrelated system services, one managed project and a real service restart."""
import json
import os
import time
from pathlib import Path
from urllib import error, request
from http_smoke import code_for
import uuid
from lab_deploy import place
from lab_services import connect, root, mutate


def wait_for(check, seconds=15):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = check()
        if result:
            return result
        time.sleep(.25)
    raise AssertionError("Timed out waiting for " + check.__name__)


def main():
    panel = connect()
    suffix = uuid.uuid4().hex[:8]
    units = ["weather-" + s + suffix + ".service" for s in ["a", "b"]]
    selected, other = ("systemd:" + name for name in units)
    started = []
    project = None

    def inventory():
        return {s["id"]: s for s in panel.node("services")["items"]}

    def discovered():
        services = inventory()
        return all(services.get(k, {}).get("running") for k in (selected, other))

    def pids():
        return [int(root("systemctl", "show", u, "-p", "MainPID", "--value")) for u in units]

    def history(series):
        return panel.node("history", {"series": series, "range": 86400})

    try:
        before = panel.node("services")["version"]
        for unit in units:
            root("systemd-run", "--quiet", "--collect", "--unit=" + unit,
                 "--property=DynamicUser=yes", "/bin/sh", "-ec",
                 "echo INFO weather-started; exec /bin/sleep 1200")
            started.append(unit)
        # Do not call the refresh endpoint. Both new units must appear on their own.
        wait_for(discovered)
        assert panel.node("services")["version"] > before
        services = inventory()
        assert all(not services[name]["monitor"] and not services[name]["restart"]
                   for name in (selected, other))
        print("ok  two_external_units_autodiscovered_without_manual_refresh")
        with panel.stream("stream?services=1") as feed:
            for i,line in enumerate(feed):
                if not line.startswith(b"data:"):
                    continue
                live=json.loads(line[5:])["services"]
                if all(live.get(key,{}).get("cpu") is not None and live[key]["ram"]>0 for key in [selected,other]):
                    break
                assert i<35, "missing automatic live metrics"
        wait_for(lambda:not panel.node("usage")["subscribers"])
        wait_for(lambda:other not in panel.node("overview")["services"],24)
        assert not inventory()[other]["monitor"]
        print("ok  all_running_services_live_without_opting_into_history")
        initial = pids()
        assert all(initial)
        mutate(panel, "service-config", id=selected, monitor=True)
        mutate(panel, "service-restart", id=selected, expected=400)
        assert pids() == initial
        with panel.stream("logs/" + selected) as journal:
            output = ""
            for line in journal:
                if line.startswith(b"data:"):
                    entry = json.loads(line[5:])
                    assert not entry["gap"] and not entry["end"]
                    output += entry["text"]
                    if "weather-started" in output:
                        break
            assert "weather-started" in output
        mutate(panel, "service-config", id=selected, restart=True)
        mutate(panel, "service-restart", id=selected)
        after = pids()
        assert after[0] and after[0] != initial[0] and after[1] == initial[1]
        print("ok  journal_and_granted_restart_change_only_the_selected_pid")

        place("monitor-" + suffix, "#!/bin/sh\nexec /bin/sleep 1200\n")
        project = mutate(panel, "deploy", config=dict(project="sample" + suffix, instance="prod",
                                                     method="systemd", source="monitor-" + suffix))
        target = project["runtime"]["targets"][0]
        assert inventory()[target]["monitor"] and inventory()[target]["managed_by"] == project["id"]
        mutate(panel, "service-config", id=target, monitor=False, expected=400)
        with panel.stream() as stream:
            for line in stream:
                if not line.startswith(b"data:"):
                    continue
                data = json.loads(line[5:])
                groups = data["services"]
                assert other not in groups
                if all(groups.get(key, {}).get("cpu") is not None for key in (selected, target)):
                    break
            assert groups[selected]["ram"] and groups[target]["ram"]
            assert data["inventory_version"] > before
        wait_for(lambda: not panel.node("usage")["subscribers"])
        mutate(panel, "service-config", id=selected, restart=False, monitor=False)
        mutate(panel, "service-restart", id=selected, expected=400)
        assert pids() == after
        previous = panel.node("overview")["ts"]

        def collected_without_viewers():
            snapshot = panel.node("overview")
            return (snapshot["ts"] > previous and target in snapshot["services"]
                    and selected not in snapshot["services"] and other not in snapshot["services"])

        wait_for(collected_without_viewers, 24)
        assert not panel.node("usage")["subscribers"]
        print("ok  background_host_and_project_continue_after_deselect_and_disconnect")
        # A normal SIGTERM flushes partial minutes. The test reconnects as the same owner.
        root("systemctl", "restart", "arivo")
        def healthy():
            try:
                with request.urlopen(panel.base + "/healthz", timeout=2) as response:
                    return response.read() == b"ok"
            except error.URLError:
                return False

        wait_for(healthy)
        panel.node("overview", expected=401)
        panel.token = None
        creds = Path(os.environ.get("RUNNER_TEMP", ".")) / ".owner-fixture"
        user = json.loads(creds.read_text())
        panel.token = panel.send("auth/login", dict(name="owner", password=user["password"],
                                                   otp=code_for(user["secret"])))["token"]
        user["token"] = panel.token
        creds.write_text(json.dumps(user))
        wait_for(discovered)
        assert history("host") and history(target) and history(selected) and not history(other)
        assert not inventory()[selected]["monitor"] and inventory()[target]["monitor"]
        assert pids() == after
        print("ok  retained_history_after_panel_restart_excludes_unselected_unit")
    finally:
        for unit in started:
            root("systemctl", "stop", unit)
        if project is not None:
            mutate(panel, "lifecycle", id=project["id"], action="stop")


if __name__ == "__main__":
    main()
