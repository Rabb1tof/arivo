"""Destructive test, permitted only on disposable hosted runners or our lab VM."""

import os
import subprocess
import sys
import uuid
from pathlib import Path

from lab_deploy import COMPOSE, place
from lab_domains import assert_closed, fetch_ip, free_port
from lab_services import connect, mutate, require_guest, root, stoppable


def fail_without_changes(*command):
    res = subprocess.run(
        ["sudo", "-n", *command],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        check=False,
        timeout=60,
    )
    assert res.returncode != 0, "unsafe uninstall was accepted"
    assert root("systemctl", "is-active", "arivo") == "active"


def main():
    require_guest()
    assert (
        os.environ.get("ARIVO_LAB_VM") == "yes"
        or os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    )
    script = str(Path(sys.argv[1]).resolve())
    panel = connect()
    name = "removal" + uuid.uuid4().hex[:6]
    user_file = "/srv/arivo/sources/leave-" + name
    place("leave-" + name, "this file belongs to the owner")
    place(
        "native-" + name,
        '#!/bin/sh\necho ready > "$STATE_DIRECTORY/status"\nexec /bin/sleep 1200\n',
    )
    place(name + ".yaml", COMPOSE)
    common = {"project": name}
    native = mutate(
        panel,
        "deploy",
        config=dict(
            **common,
            instance="native",
            method="systemd",
            source="native-" + name,
            env={"EXAMPLE": "value"},
        ),
    )
    service = native["runtime"]["targets"][0].split(":")[1]
    account = service.removesuffix(".service")
    state = "/var/lib/" + account
    direct = mutate(
        panel,
        "deploy",
        config=dict(
            **common,
            instance="standalone",
            method="docker",
            source="arivo-test:local",
            start=stoppable("/bin/busybox sleep 3600"),
        ),
    )
    domain = name + ".test"
    app = mutate(
        panel,
        "deploy",
        config=dict(
            **common,
            instance="prod",
            method="compose",
            source=name + ".yaml",
            service="web",
            port=8900,
            publish=free_port(),
            health="/ready",
            domains=[domain],
        ),
    )
    containers = [x.split(":")[1] for x in app["runtime"]["targets"] + direct["runtime"]["targets"]]
    web = next(t for t in containers if "-web-" in t)
    private_tags = [
        direct["runtime"]["targets"][0].split(":")[1] + ":" + direct["runtime"]["release"][:12],
        root("docker", "inspect", "-f", "{{.Config.Image}}", web).strip(),
    ]
    for tag in private_tags:
        assert tag.startswith("arivo-") and tag != "arivo-test:local"
        assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag)
    volume = root(
        "docker",
        "inspect",
        "-f",
        '{{range .Mounts}}{{if eq .Destination "/data"}}{{.Name}}{{end}}{{end}}',
        web,
    )
    assert volume and volume.startswith("arivo-")
    root("docker", "exec", web, "/bin/sh", "-ec", "echo yes > /data/keep")
    other = "arivo-other-" + uuid.uuid4().hex[:8]
    root("docker", "volume", "create", other)
    root(
        "docker",
        "run",
        "-d",
        "--name",
        other,
        "--network",
        "none",
        "arivo-test:local",
        "/bin/busybox",
        "sleep",
        "1500",
    )
    root("systemd-run", "--unit=" + other, "--collect", "--quiet", "/bin/sleep", "1500")
    root("ln", "-s", user_file, state + "/link-to-owner")
    my_site = "panel-" + domain
    panel.send("panel/access-stage", {"domain": my_site})
    caddy = "/etc/arivo-caddy/Caddyfile"
    assert my_site in root("cat", caddy)

    def pid(unit):
        return root("systemctl", "show", unit, "-p", "MainPID", "--value")

    def running():
        return [pid(service)] + [
            root("docker", "inspect", "-f", "{{.State.Pid}}", v) for v in containers
        ]

    expected = running()
    assert all(int(x) > 0 for x in expected)
    unchanged = pid("arivo")
    plans = root("arivo", "uninstall", "--dry-run")
    assert name + ":prod" in plans and volume in plans
    for tag, warning in (("en", "permanently deleted"), ("ru", "удалены безвозвратно"),
                         ("de", "unwiderruflich gelöscht")):
        translated = root("arivo", "uninstall", "--dry-run", "--language", tag)
        assert warning in translated and "--keep-apps" in translated
        assert name + ":prod" in translated and volume in translated
    fail_without_changes("arivo", "uninstall")
    cancelled = subprocess.run(
        ["script", "-qec", "sudo -n arivo uninstall", "/dev/null"],
        input="CANCEL\n",
        text=True,
        capture_output=True,
        timeout=60,
        check=True,
    )
    assert "Type DELETE to confirm" in cancelled.stdout and "Cancelled. Nothing was deleted." in cancelled.stdout
    # The first release did not have a separate owner receipt. The root-owned
    # active and historical manifests alone still identify this application.
    root("unlink", "/var/lib/arivo-executor/instances/" + account + "/owner")
    assert name + ":native" in root("arivo", "uninstall", "--dry-run")
    fail_without_changes(
        "flock", "/var/lib/arivo-executor/deployment.lock", "arivo", "uninstall", "--yes"
    )
    assert pid("arivo") == unchanged and running() == expected
    print("ok  uninstall_preview_no_prompt_and_concurrent_operation_do_not_remove_anything")

    root(
        "docker",
        "run",
        "--rm",
        "-d",
        "--name",
        other + "-reader",
        "-v",
        volume + ":/snapshot:ro",
        "arivo-test:local",
        "/bin/busybox",
        "sleep",
        "600",
    )
    fail_without_changes("arivo", "uninstall", "--yes")
    assert running() == expected
    root("docker", "stop", "-t", "1", other + "-reader")
    print("ok  shared_volume_refuses_destructive_removal_before_stopping_any_service")

    network = root(
        "docker",
        "inspect",
        "-f",
        "{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}",
        web,
    ).split()[0]
    root(
        "docker",
        "run",
        "--rm",
        "-d",
        "--name",
        other + "-neighbor",
        "--network",
        network,
        "arivo-test:local",
        "/bin/busybox",
        "sleep",
        "600",
    )
    fail_without_changes("arivo", "uninstall", "--yes")
    assert pid("arivo") == unchanged and running() == expected
    root("docker", "stop", "-t", "1", other + "-neighbor")
    print("ok  shared_network_refuses_uninstall_before_stopping_any_service")

    meta = "/var/lib/arivo-executor/instances/" + account
    root("ln", "-s", user_file, meta + "/owner")
    fail_without_changes("arivo", "uninstall", "--yes")
    root("unlink", meta + "/owner")
    assert root("cat", user_file) == "this file belongs to the owner"
    assert running() == expected
    print("ok  symlink_in_ownership_receipt_cannot_redirect_uninstall")

    root("arivo", "uninstall", "--keep-apps", "--yes")
    assert not Path("/usr/local/bin/arivo").exists()
    assert not Path("/etc/systemd/system/arivo.service").exists()
    assert not Path("/etc/systemd/system/arivo-broker.socket").exists()
    assert not Path("/var/lib/arivo").exists() and not Path("/etc/arivo").exists()
    assert running() == expected
    assert root("cat", state + "/status") == "ready"
    assert root("docker", "exec", web, "/bin/busybox", "cat", "/data/keep") == "yes"
    assert my_site not in root("cat", caddy) and domain in root("cat", caddy)
    assert root("systemctl", "is-active", "arivo-caddy") == "active"
    assert fetch_ip(app, "/ready") == "ok"
    root("systemctl", "restart", service)
    assert root("systemctl", "is-active", service) == "active"
    print("ok  keep_apps_preserves_pids_volume_restart_and_application_routes")

    # The standalone, signed script also works when the local executable is gone.
    root("sh", script, "--yes")
    assert_closed(app["publish"])
    for item in [
        "/var/lib/arivo-executor",
        state,
        "/var/lib/arivo-apps/" + account,
        caddy,
        "/etc/systemd/system/" + service,
        "/etc/systemd/system/arivo-caddy.service",
        "/usr/local/lib/arivo/caddy",
    ]:
        root("test", "!", "-e", item)
    assert root("cat", user_file) == "this file belongs to the owner"
    volumes = root("docker", "volume", "ls", "-q").splitlines()
    assert volume not in volumes and other in volumes
    assert network not in root("docker", "network", "ls", "--format", "{{.Name}}").splitlines()
    remaining = root("docker", "ps", "-a", "--format", "{{.Names}}").splitlines()
    assert not set(containers).intersection(remaining)
    assert other in remaining and "weather-api" in remaining
    assert int(pid(other)) > 0
    assert root("docker", "image", "inspect", "-f", "{{.Id}}", "arivo-test:local")
    tags = root("docker", "image", "ls", "--format", "{{.Repository}}:{{.Tag}}").splitlines()
    assert not set(private_tags).intersection(tags)
    assert not root("docker", "ps", "-aq", "--filter", "label=io.arivo.instance")
    assert "No Arivo installation found" in root("sh", script, "--yes")
    print("ok  signed_uninstall_cleans_own_apps_and_preserves_foreign_services_and_files")


if __name__ == "__main__":
    main()
