"""Package and sequential rollout checks. Disposable GitHub runner only."""
import os
import time
import uuid
from lab_external import build
from lab_remove_instance import projects, remove
from lab_services import connect, mutate, root
from control_scenarios import machine, policy


def packages(panel):
    status=panel.node("package-list")
    assert status["manager"]=="apt" and status["available"]
    check=dict(method="compose",git=True,ssh=True)
    tools={item["kind"]:item for item in panel.node("package-requirements",check)["tools"]}
    assert tools["ssh"]["providers"]==["openssh-client"] and tools["git"]["ready"]
    assert tools["docker"]["ready"] and tools["compose"]["ready"],tools
    assert "docker-compose-plugin" in tools["compose"]["providers"]
    python=panel.node("package-requirements",dict(method="systemd",runtime="python-venv"))
    assert python["tools"][0]["kind"]=="python" and python["tools"][0]["ready"]
    assert python["tools"][1]["providers"]==["python3-venv"]
    review=mutate(panel,"advisory-check",vendor=True)
    evidence=panel.node("advisories")
    assert review["count"]>=1 and evidence["checked"]==review["checked"]
    assert evidence["vendor_state"] in ("checked","unavailable") and "HTTP 422" not in evidence["vendor_error"]
    key=panel.send("panel/api-keys",dict(action="create",name="package-test",policy=policy(
        zones=["package-install","components"],rights=["read","install"],packages=["tree"],mode="allow")))["token"]
    granted=machine(panel,key,"control/nodes/local/package-list",{})
    assert all(c["name"]=="tree" for c in granted["choices"])
    filtered=machine(panel,key,"control/nodes/local/package-requirements",check)
    assert all(not item["providers"] for item in filtered["tools"])
    machine(panel,key,"control/nodes/local/package-install-plan",dict(component="smartmontools"),403)
    machine(panel,key,"control/nodes/local/package-install-plan",dict(component="restic"),403)
    machine(panel,key,"control/nodes/local/server-reboot",{},403)
    choices=[c for target in ["tree","ncdu","htop","tmux","nano","lsof","sqlite3","rsync"]
             for c in status["choices"] if not c["current"] and c["name"]==target and c["trusted"]]
    assert choices,[(c["name"],bool(c["current"]),c["trusted"]) for c in status["choices"]]
    choice=choices[0]
    plan=panel.node("package-install-plan",dict(component=choice["name"]))
    assert plan["changes"] and not plan["blocked"] and not plan["possible_reboot"]
    if choice["name"]=="tree":
        preview=machine(panel,key,"control/nodes/local/package-install-plan",dict(component="tree"))
        assert preview["transaction"]==plan["transaction"] and preview["changes"]==plan["changes"]
    request={k:plan[k] for k in ("transaction","plan","start","end")}
    request.update(component=choice["name"],confirm=True)
    mutate(panel,"package-install",expected=400,**(request|dict(plan="stale")))
    result=mutate(panel,"package-install",**request)
    assert result["applied"] and result["system"]["last"]["state"]=="done"
    assert mutate(panel,"package-install",**request)["unchanged"]
    installed=panel.node("package-install-plan",dict(component=choice["name"]))
    assert installed["changes"]==[] and root("dpkg-query","-W","-f="+chr(36)+"{Version}",choice["name"])==choice["version"]
    state=panel.node("system-boot")
    assert state["kernel"]==root("uname","-r")
    # The runner is never asked to reboot. The refusal is checked on the actual binary.
    mutate(panel,"server-reboot",expected=400,boot="wrong",confirmation="test",confirm=False)
    print("ok  trusted component dependency review, API restriction, install, exact version, repeat and no reboot")
    check_profile(panel,choice["name"])


def check_profile(panel,installed):
    """Compare the package installed above. This cannot request another install."""
    existing=panel.node("storage")["minutes"]
    changed=1 if existing==5 else 5
    current=panel.node("cleanup-policy")["policy"]
    profile=panel.send("panel/profile-save",{"settings":dict(
        name="Verify setup "+uuid.uuid4().hex[:6], packages=[installed], minutes=changed,retention=35)})
    target={"node":"local","id":profile["id"]}

    def review():
        result=panel.send("panel/profile-review",target)
        rows={item["key"]:item for item in result["rows"]}
        request=target|dict(plan=result["plan"],created=result["created"])
        return rows,request

    try:
        rows,before=review()
        assert rows["package:"+installed]["state"]=="matched"
        panel.send("panel/profile-exceptions",before|dict(exceptions=["retention"]))
        panel.send("panel/profile-apply",before|dict(only=["metrics"],confirm=True),400)
        rows,verified=review()
        assert rows["retention"]["state"]=="excluded" and rows["metrics"]["state"]=="change"
        panel.send("panel/profile-apply",verified|dict(only=["metrics"],confirm=True))
        assert panel.node("storage")["minutes"]==changed
        assert panel.node("cleanup-policy")["policy"]==current
        assert not any(row["state"]=="change" for row in review()[0].values())
        print("ok  live profile assignment, local exceptions, stale comparison and idempotent recheck")
    finally:
        mutate(panel,"save-storage",minutes=existing)
        panel.send("panel/profile-delete",dict(id=profile["id"],revision=profile["revision"],confirm=True))


def care_app(panel,app,ref):
    build(ref,"v3")
    draft=panel.send("panel/care-plan",dict(servers=[dict(node="local",apps=[app["id"]])],min_free_mib=1))
    assert not draft["blocked"] and draft["risk"]
    assert projects(panel)[app["id"]]["runtime"]["release"]==app["runtime"]["release"]
    payload=dict(id=draft["id"],confirm=True,**draft["spec"])
    panel.send("panel/care-start",payload,400)
    panel.send("panel/care-start",payload|dict(impact=True))
    for _ in range(120):
        result=panel.send("panel/care-status")["plan"]
        if result["state"] not in ("waiting","running"):
            break
        time.sleep(.5)
    assert result["state"]=="done" and result["steps"][-1]["applied"],result["message"]
    updated=projects(panel)[app["id"]]
    assert updated["runtime"]["running"] and updated["runtime"]["release"]!=app["runtime"]["release"]
    print("ok  confirmed live maintenance step updates and verifies an installed app")


def event_rule(panel):
    name="worker-"+uuid.uuid4().hex[:8]
    target="docker:"+name
    root("docker","run","-d","--name",name,"--network","none","--user","65534:65534",
         "--cap-drop=ALL","--read-only","arivo-test:local","/bin/busybox","sleep","300")
    rule=None
    def latest():
        return next(v for v in panel.send("panel/trigger-list",{"node":"local"})["items"]
                    if v["id"]==rule["id"])
    try:
        panel.node("services",{"refresh":True})
        mutate(panel,"service-config",id=target,manage=True,monitor=True)
        args=dict(name=name,service=target,action="restart",signal="service",delay=0,cooldown=10,
                  ask=False,dry_run=False)
        rule=panel.send("panel/trigger-save",dict(node="local",rule=args,confirm=True))
        root("docker","stop","-t","1",name)
        # A concurrent scheduled evaluation may already own the reservation.
        state=latest()
        if not state["last_fired"]:
            try:
                panel.send("panel/trigger-check",dict(node="local",id=state["id"],generation=state["generation"]))
            except AssertionError:
                assert latest()["last_fired"]
        for _ in range(40):
            state=latest()
            if state["last"] and state["last"]["status"]=="done":
                break
            time.sleep(.25)
        assert state["last"]["status"]=="done",state["last"]
        pid=root("docker","inspect","-f","{{.State.Pid}}",name)
        assert int(pid)>0
        panel.send("panel/trigger-check",dict(node="local",id=state["id"],generation=state["generation"]))
        assert root("docker","inspect","-f","{{.State.Pid}}",name)==pid
        print("ok  stopped Docker service uses one authorized restart and confirms recovery")
    finally:
        if rule:
            state=latest()
            panel.send("panel/trigger-delete",dict(node="local",id=state["id"],generation=state["generation"],confirm=True))
        mutate(panel,"service-config",id=target,restart=False,monitor=False)
        root("docker","rm","-f",name)


def smart(panel):
    # Keep system changes confined to the same disposable hosted Linux worker.
    before=mutate(panel,"disk-devices")
    assert before["smart_install"]
    if not before["supported"]:
        plan=panel.node("package-install-plan",dict(component="smartmontools"))
        assert not plan["blocked"] and any(p["name"]=="smartmontools" and p["trusted"] for p in plan["changes"])
        request={k:plan[k] for k in ("transaction","plan","start","end")}
        request.update(component="smartmontools",confirm=True,impact=plan["possible_reboot"])
        assert mutate(panel,"package-install",**request)["applied"]
    after=mutate(panel,"disk-devices")
    assert after["supported"] and isinstance(after["devices"],list)
    assert all("serial_number" not in p and "serial_number" not in (p.get("smart") or {}) for p in after["devices"])
    assert root("dpkg-query","-W","-f="+chr(36)+"{Status}","smartmontools")=="install ok installed"
    print("ok  SMART component package and device recheck on a virtual machine, installed now:",not before["supported"])


def wait_for(panel, desired):
    deadline=time.monotonic()+145
    while time.monotonic()<deadline:
        plan=panel.send("panel/app-update-status")["plan"]
        if plan["state"]==desired:
            return plan
        if plan["state"] in ("paused","cancelled","done"):
            raise AssertionError((desired,plan))
        time.sleep(0.5)
    raise AssertionError("Group did not settle")


def sequential(panel):
    project="serial"+uuid.uuid4().hex[:6]
    refs=[project+"-"+str(n)+":local" for n in range(3)]
    apps=[]
    try:
        for i,ref in enumerate(refs):
            build(ref,"v1")
            apps.append(mutate(panel,"deploy",config=dict(project=project,instance="slot"+str(i),
                                                            method="docker",source=ref)))
        report=panel.send("panel/diagnose",dict(node="local",id=apps[0]["id"]))
        assert report["type"]=="worker"
        assert not any(v["labels"]["area"]["key"] in (
            "server.diagnosis.dns","server.diagnosis.tls","server.diagnosis.port") for v in report["items"])
        assert "sites" in panel.send("panel/probe-options",{"node":"local"})
        candidates=[build(ref,"v2") for ref in refs]
        # Prepare the moved tag before the window. Only retagging belongs
        # between approval and the first execution.
        moved=build(project+":moved","v3")
        # Pin the intended second tag before changing the tag that Arivo will observe.
        root("docker","image","tag",candidates[1],project+":approved")
        ordered=[{"node":"local","id":a["id"]} for a in apps]
        choices=panel.send("panel/app-update-options")["servers"][0]["items"]
        assert all(any(v["id"]==a["id"] for v in choices) for a in apps)
        now=int(time.time())
        review=panel.send("panel/app-update-plan",dict(targets=ordered,start=now+5,end=now+900))
        assert all(step["state"]=="waiting" for step in review["steps"])
        request={k:review[k] for k in ("id","start","end","created")}
        request.update(targets=ordered,confirm=True,reviewed=True)
        panel.send("panel/app-update-start", request|dict(targets=ordered[::-1]),400)
        panel.send("panel/app-update-start",request)
        root("docker","image","tag",moved,refs[1])
        stopped=wait_for(panel,"paused")
        assert [s["state"] for s in stopped["steps"]]==["done","failed","waiting"]
        current=projects(panel)
        first=current[apps[0]["id"]]["runtime"]["release"]
        assert first!=apps[0]["runtime"]["release"]
        assert all(current[a["id"]]["runtime"]["release"]==a["runtime"]["release"] for a in apps[1:])
        assert panel.send("panel/app-update-status")["plan"]==stopped
        root("docker","image","tag",project+":approved",refs[1])
        panel.send("panel/app-update-resume",dict(id=review["id"],generation=stopped["generation"],confirm=True))
        done=wait_for(panel,"done")
        assert [s["state"] for s in done["steps"]]==["done"]*3
        assert projects(panel)[apps[0]["id"]]["runtime"]["release"]==first
        assert all(s["after"] and s["after"]!=s["release"] for s in done["steps"])
        print("ok  three real apps, second tag moved, third untouched, retry starts at second")
        care_app(panel,projects(panel)[apps[2]["id"]],refs[2])
    finally:
        for app in apps:
            remove(panel,projects(panel)[app["id"]],True)


if __name__=="__main__":
    assert os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
    panel=connect()
    packages(panel)
    smart(panel)
    sequential(panel)
    event_rule(panel)
