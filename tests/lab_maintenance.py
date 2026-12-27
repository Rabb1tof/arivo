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
        assert not any(v["area"] in ("DNS","TLS","Порт приложения") for v in report["items"])
        assert "sites" in panel.send("panel/probe-options",{"node":"local"})
        candidates=[build(ref,"v2") for ref in refs]
        # Pin the intended second tag before changing the tag that Arivo will observe.
        root("docker","image","tag",candidates[1],project+":approved")
        ordered=[{"node":"local","id":a["id"]} for a in apps]
        choices=panel.send("panel/app-update-options")["servers"][0]["items"]
        assert all(any(v["id"]==a["id"] for v in choices) for a in apps)
        now=int(time.time())
        review=panel.send("panel/app-update-plan",dict(targets=ordered,start=now+15,end=now+900))
        assert all(step["state"]=="waiting" for step in review["steps"])
        request={k:review[k] for k in ("id","start","end","created")}
        request.update(targets=ordered,confirm=True,reviewed=True)
        panel.send("panel/app-update-start", request|dict(targets=ordered[::-1]),400)
        panel.send("panel/app-update-start",request)
        build(refs[1],"v3")
        stopped=wait_for(panel,"paused")
        assert [s["state"] for s in stopped["steps"]]==["done","failed","waiting"]
        current=projects(panel)
        first=current[apps[0]["id"]]["runtime"]["release"]
        assert first!=apps[0]["runtime"]["release"]
        assert all(current[a["id"]]["runtime"]["release"]==a["runtime"]["release"] for a in apps[1:])
        assert panel.send("panel/app-update-status")["plan"]==stopped
        root("docker","image","tag",project+":approved",refs[1])
        panel.send("panel/app-update-resume",dict(id=review["id"],confirm=True))
        done=wait_for(panel,"done")
        assert [s["state"] for s in done["steps"]]==["done"]*3
        assert projects(panel)[apps[0]["id"]]["runtime"]["release"]==first
        assert all(s["after"] and s["after"]!=s["release"] for s in done["steps"])
        print("ok  three real apps, second tag moved, third untouched, retry starts at second")
    finally:
        for app in apps:
            remove(panel,projects(panel)[app["id"]],True)


if __name__=="__main__":
    assert os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
    panel=connect()
    packages(panel)
    smart(panel)
    sequential(panel)
