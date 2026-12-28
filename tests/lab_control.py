"""Exercise authenticated delegated writes against a disposable installed server."""
import json
import uuid
from control_scenarios import machine, policy
from lab_services import connect, require_guest, mutate, stoppable
from lab_remove_instance import remove


def main():
    require_guest()
    panel=connect()
    project="delegated"+uuid.uuid4().hex[:6]
    key=panel.send("panel/api-keys",dict(action="create",name="release-test",
        policy=policy(targets=[dict(node="local",project=project,instance="test")],
                      zones=["applications","logs"],rights=["read","install","change"],mode="ask")))
    token=key["token"]
    def rpc(tool,**arguments):
        packet=dict(jsonrpc="2.0",id=4,method="tools/call",params={"name":tool,"arguments":arguments})
        result=machine(panel,token,"mcp",packet)["result"]
        assert not result["isError"], result["content"][0]["text"][:150]
        return json.loads(result["content"][0]["text"])
    def current():
        return next((row for row in panel.node("projects") if row["project"]==project),None)
    try:
        # The test runner already contains a local image, no registry credentials are needed.
        cfg=dict(project=project,instance="test",method="docker",source="arivo-test:local",
                 env={"MARKER":"not-part-of-the-inbox"},start=stoppable("/bin/busybox sleep 900"))
        identifier=str(uuid.uuid4())
        proposal=rpc("node_deploy",node="local",config=cfg,request_id=identifier)
        assert proposal["state"]=="pending" and current() is None
        assert "sleep" in proposal["summary"]["Настройки · Запуск"]
        assert "Настройки · Адреса" in proposal["summary"]
        inbox=panel.send("panel/inbox",{"action":"read-all"})
        assert "not-part-of-the-inbox" not in json.dumps(inbox)
        assert any(row.get("operation_id")==identifier and row["can_decide"] for row in inbox["items"])
        assert current() is None
        choice=dict(id=identifier,approve=True)
        panel.send("panel/decision",choice)
        app=current()
        assert app and app["runtime"]["running"]
        assert rpc("operation_result",id=identifier)["state"]=="done"
        assert [x["id"] for x in rpc("node_projects",node="local")]==[app["id"]]
        panel.send("panel/decision",choice,400)
        assert rpc("node_deploy",node="local",config=cfg,request_id=identifier)["state"]=="done"
        assert current()["runtime"]["release"]==app["runtime"]["release"]
        # A broader key still needs the owner's approval for new launch settings.
        direct = panel.send("panel/api-keys",dict(action="create",name="release-test-direct",
            policy=policy(targets=[dict(node="local",project=project,instance="test")],
                          zones=["applications"],rights=["read","install","change"],mode="allow")))
        try:
            edit = dict(config=cfg | dict(start="exec /bin/busybox sleep 3600 && echo hidden-value"),
                        edit=True, request_id=str(uuid.uuid4()))
            edited = machine(panel, direct["token"],"control/nodes/local/deploy",edit,202)
            assert edited["state"] == "pending" and "hidden-value" not in json.dumps(edited)
            assert "echo" in edited["summary"]["Настройки · Запуск"]
            panel.send("panel/decision",dict(id=edit["request_id"],approve=False))
            assert current()["runtime"]["release"]==app["runtime"]["release"]
        finally:
            panel.send("panel/api-keys",{"action":"revoke","id":direct["key"]["id"]})
        second=str(uuid.uuid4())
        change=dict(id=app["id"],action="restart",request_id=second)
        machine(panel,token,"control/nodes/local/lifecycle",change,202)
        mutate(panel,"lifecycle",id=app["id"],action="stop")
        panel.send("panel/decision",dict(id=second,approve=True),400)
        assert not current()["runtime"]["running"]
        machine(panel,token,"control/nodes/local/lifecycle",dict(change,id=project+":prod"),403)
        print("ok  mcp_deploy_human_approval_replay_and_stale_target_rejection")
    finally:
        panel.send("panel/api-keys",{"action":"revoke","id":key["key"]["id"]})
        if current():
            remove(panel,current(),True)


if __name__=="__main__":
    main()
