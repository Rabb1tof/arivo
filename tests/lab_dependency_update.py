"""Checked updates using disposable Git, Docker and registry fixtures only."""
import json
import uuid
from control_scenarios import machine, policy
from lab_remove_instance import key, projects
from lab_services import mutate, require_guest, root


def confirm(plan):
    return {k: plan[k] for k in ("id", "release", "reference", "plan", "expires")} | {"confirm": True}


def private_update(panel, item, path, run, commit, credential):
    require_guest()
    identity = item["id"]
    source = dict(id=identity, release=item["runtime"]["release"])
    current = item["runtime"]["revision"]
    marker = "/var/lib/" + key(item) + "/checked-update"
    # This additional CI-only component belongs exclusively to the old release.
    document = dict(format="arivo.ci.v1", artifact=current,
                    components=[dict(ecosystem="npm", name="old-ci-only", version="2.0.0")])
    mutate(panel, "dependency-attach", **source, artifact=current, confirm=True, document=document)
    access = panel.send("panel/api-keys", dict(action="create", name="dependency-review",
        policy=policy(zones=["applications", "dependencies"], rights=["read", "install"],
                      targets=[dict(node="local", project=item["project"], instance=item["instance"])],
                      mode="allow")))
    token = access["token"]

    def rpc(name, data):
        body = dict(jsonrpc="2.0", id=11, method="tools/call",
                    params=dict(name=name, arguments=data))
        reply = machine(panel, token, "mcp", body)["result"]
        assert not reply["isError"], reply["content"][0]["text"][:150]
        return json.loads(reply["content"][0]["text"])

    run(path, "git", "switch", "-c", "ready/updates")
    try:
        requirements = path / "manual" / "requirements.txt"
        requirements.write_text("sample==1.1.0\n--index-url https://do-not-export@packages.example.org\n")
        (path / "manual" / "app.sh").write_text(
            '#!/bin/sh\nprintf "%s" "$MARKER" > "$STATE_DIRECTORY/checked-update"\nexec /bin/sleep 1200\n')
        first = commit(path, "new dependencies")
        check = source | dict(reference="ready/updates")
        old_plan = machine(panel, token, "control/nodes/local/dependency-plan", check)
        assert old_plan["artifacts"][0]["current"] == current
        assert old_plan["artifacts"][0]["target"] == first and old_plan["changed"]
        assert old_plan["diff"]["count"] == 1
        assert old_plan["diff"]["rows"][0]["before"] == "1.0.1"
        assert old_plan["diff"]["rows"][0]["after"] == "1.1.0"
        assert all(secret not in json.dumps(old_plan) for secret in
                   [credential, "do-not-export", "app-secret-marker", "old-ci-only"])
        root("test", "!", "-e", marker)
        requirements.write_text("sample==1.2.0\n")
        wanted = commit(path, "branch moved")
        mutate(panel, "dependency-apply", expected=400, **confirm(old_plan))
        assert projects(panel)[identity]["runtime"]["release"] == source["release"]
        root("test", "!", "-e", marker)
        # Recheck an explicit commit over the previously scoped read-only connection.
        plan = rpc("node_dependency_plan", dict(node="local", reference=wanted, **source))
        assert plan["artifacts"][0]["target"] == wanted and plan["diff"]["rows"][0]["after"] == "1.2.0"
        request = dict(node="local", request_id=str(uuid.uuid4()), **confirm(plan))
        pending = rpc("node_dependency_apply", request)
        assert pending["state"] == "pending" and credential not in json.dumps(pending)
        assert projects(panel)[identity]["runtime"]["release"] == source["release"]
        root("test", "!", "-e", marker)
        panel.send("panel/decision", dict(id=request["request_id"], approve=True))
        assert rpc("operation_result", dict(id=request["request_id"]))["state"] == "done"
        assert rpc("node_dependency_apply", request)["state"] == "done"
        new = projects(panel)[identity]
        assert new["runtime"]["revision"] == new["branch"] == wanted and new["runtime"]["running"]
        assert new["runtime"]["previous"] == source["release"]
        assert new["connections"] == item["connections"]
        assert root("cat", marker) == "app-secret-marker"
        report = panel.node("dependencies", dict(id=identity))
        assert report["release"] == new["runtime"]["release"]
        assert [(row["name"], row["version"]) for row in report["items"]] == [("sample", "1.2.0")]
        assert panel.node("dependency-plan", dict(id=identity, release=report["release"],
                                                  reference=wanted))["changed"] is False
        mutate(panel, "dependency-apply", expected=400, **confirm(plan))
        print("ok  private Git preview, moved branch refusal, exact SHA, MCP approval, preserved state, new lock report")
        return new
    finally:
        run(path, "git", "switch", "main")
        panel.send("panel/api-keys", dict(action="revoke", id=access["key"]["id"]))


def registry_update(panel, item, server, versions, tag, digest):
    require_guest()
    source = dict(id=item["id"], release=item["runtime"]["release"], reference=tag)
    server.version = versions[2]
    reads = server.layer_reads
    plan = panel.node("dependency-plan", source)
    assert plan["changed"] and not plan["diff"]["available"]
    assert server.password not in json.dumps(plan)
    assert plan["artifacts"][0]["manifest"] == digest(versions[2])
    assert plan["artifacts"][0]["target"] == json.loads(versions[2])["config"]["digest"]
    assert reads == server.layer_reads
    server.version = versions[0]
    mutate(panel, "dependency-apply", expected=400, **confirm(plan))
    assert reads == server.layer_reads
    assert projects(panel)[item["id"]]["runtime"]["release"] == source["release"]
    server.version = versions[2]
    original_tag = root("docker", "image", "inspect", "-f", "{{.Id}}", tag)
    result = mutate(panel, "dependency-apply", **confirm(plan))
    new = projects(panel)[item["id"]]
    report = panel.node("dependencies", dict(id=item["id"]))
    assert result["healthy"] and result["release"] == new["runtime"]["release"] == report["release"]
    actual = root("docker", "image", "inspect", "-f", "{{.Id}}", tag.rsplit(":",1)[0]+"@"+digest(versions[2]))
    assert actual in [plan["artifacts"][0]["target"], plan["artifacts"][0]["manifest"]]
    assert report["artifact"] == actual and not report["reported"]
    assert not panel.node("dependency-plan", dict(source,release=report["release"]))["changed"]
    assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == original_tag
    assert not mutate(panel, "project-version", id=item["id"])["available"]
    assert original_tag != actual
    config = dict(project=new["project"], instance=new["instance"], method="docker", source=tag,
                  connections=new["connections"], env={"ARIVO_PIN_TEST": "changed"})
    edited = mutate(panel, "deploy", config=config, edit=True, merge_env=True)
    assert edited["runtime"]["previous"] == new["runtime"]["release"]
    assert edited["runtime"]["registry_manifests"] == new["runtime"]["registry_manifests"]
    assert "ARIVO_PIN_TEST" in edited["variables"]
    assert root("docker", "inspect", "-f", "{{.Image}}", key(edited)) == actual
    assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == original_tag
    assert not mutate(panel, "project-version", id=item["id"])["available"]
    restored = mutate(panel, "lifecycle", id=item["id"], action="rollback")
    assert restored["runtime"]["release"] == new["runtime"]["release"]
    assert "ARIVO_PIN_TEST" not in restored["variables"]
    assert root("docker", "inspect", "-f", "{{.Image}}", key(restored)) == actual
    assert root("docker", "image", "inspect", "-f", "{{.Id}}", tag) == original_tag
    print("ok  private registry checked digest survives an env-only edit and rollback without retagging")
    return restored


def local_compose_update(panel, item, image, build, info):
    require_guest()
    source = dict(id=item["id"], release=item["runtime"]["release"], reference="")
    original_image = info(item["runtime"]["primary"].split(":", 1)[1])["Image"]
    build(image, "4", broken=True)
    broken = panel.node("dependency-plan", source)
    assert broken["changed"]
    failure = mutate(panel, "dependency-apply", expected=400, **confirm(broken))
    assert "previous release was restored" in failure["error"], failure
    active = projects(panel)[item["id"]]
    restored = info(active["runtime"]["primary"].split(":", 1)[1])
    assert restored["State"]["Running"] and restored["Image"] == original_image
    assert active["runtime"]["running"] and active["runtime"]["release"] == source["release"]
    print("ok  first project read after failed Compose update matches the restored container")
    target = build(image, "5")
    plan = panel.node("dependency-plan", source)
    assert plan["artifacts"][0]["target"] == target
    assert mutate(panel, "dependency-apply", **confirm(plan))["healthy"]
    active = projects(panel)[item["id"]]
    assert active["runtime"]["previous"] == source["release"]
    assert info(active["runtime"]["primary"].split(":", 1)[1])["Image"] == target
    print("ok  local Compose without registry, actual startup failure recovery and immutable image replacement")
