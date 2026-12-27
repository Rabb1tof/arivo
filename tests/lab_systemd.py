"""Real temporary unit on a disposable Actions worker. Never use on a VPS."""
import json
import os
from pathlib import Path
import socket
import tempfile
import time
import uuid

from control_scenarios import machine,policy
from lab_services import connect,mutate,root
from lab_domains import free_port


def run():
    assert os.environ.get("GITHUB_ACTIONS")=="true" and os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
    panel=connect()
    unit="sample-queue-"+uuid.uuid4().hex[:8]+".service"
    timer=unit.removesuffix(".service")+".timer"
    target="systemd:"+unit
    port=free_port()
    files={unit:f"""[Unit]
Description=Sample worker for Arivo tests
After=network.target
[Service]
DynamicUser=yes
ExecStart=/usr/bin/python3 -I -m http.server {port} --bind 127.0.0.1 --directory /var/empty
[Install]
WantedBy=multi-user.target
""",timer:f"""[Unit]
Description=Sample timer
[Timer]
OnActiveSec=12h
Unit={unit}
"""}
    paths=[]
    with tempfile.TemporaryDirectory() as work:
        for name,content in files.items():
            dest=Path("/etc/systemd/system")/name
            assert not dest.exists()
            src=Path(work)/name
            src.write_text(content)
            root("install","-m","0644",str(src),str(dest))
            paths.append(dest)
    def inspect():
        return panel.node("unit-info",dict(id=target))
    def request(action,**extra):
        data=dict(id=target,action=action,**extra)
        plan=mutate(panel,"unit-plan",**data)
        mutate(panel,"unit-apply",expected=400,**data,confirm=True,plan="stale")
        return mutate(panel,"unit-apply",**data,confirm=True,plan=plan["plan"])
    try:
        root("systemctl","daemon-reload")
        root("systemctl","start",timer,unit)
        for _ in range(60):
            try:
                with socket.create_connection(("127.0.0.1",port),timeout=.6):
                    break
            except OSError:
                time.sleep(.2)
        listed=panel.node("services",{"refresh":True})["items"]
        assert next(row for row in listed if row["id"]==target)["autostart"]=="disabled"
        status=inspect()
        assert status["state"]=="active" and status["autostart"]=="disabled"
        assert any(p["port"]==port and p["protocol"]=="tcp" for p in status["ports"]),status["ports"]
        assert any(t["unit"]==timer for t in status["timers"]),status["timers"]
        assert not status["managed"]
        mutate(panel,"unit-plan",expected=400,id=target,action="enable")
        mutate(panel,"service-config",id=target,monitor=True,manage=True,restart=False)
        assert inspect()["managed"]
        view=panel.send("panel/api-keys",dict(action="create",name="unitreader",
            policy=policy(zones=["services","systemd"],rights=["read"])))
        reader=view["token"]
        assert machine(panel,reader,"control/nodes/local/unit-info",dict(id=target))["state"]=="active"
        machine(panel,reader,"control/nodes/local/unit-apply",dict(id=target,action="enable"),403)
        rpc=dict(jsonrpc="2.0",id=34,method="tools/call",
                 params=dict(name="node_unit_info",arguments=dict(node="local",id=target)))
        assert not machine(panel,reader,"mcp",rpc)["result"]["isError"]
        rpc["params"]["name"]="node_unit_apply"
        assert machine(panel,reader,"mcp",rpc)["result"]["isError"]
        panel.send("panel/api-keys",dict(action="revoke",id=view["key"]["id"]))
        agent=panel.send("panel/api-keys",dict(action="create",name="unitwriter",
            policy=policy(zones=["systemd"],rights=["read","change"],mode="allow")))
        try:
            prefix="control/nodes/local/"
            manifest=machine(panel,agent["token"],prefix+"unit-plan",dict(id=target,action="enable"))
            change=dict(request_id=str(uuid.uuid4()),id=target,action="enable",plan=manifest["plan"],confirm=True)
            pending=machine(panel,agent["token"],prefix+"unit-apply",change,202)
            assert pending["state"]=="pending" and inspect()["autostart"]=="disabled"
            assert pending["summary"]["Служба"]==target
            panel.send("panel/decision",dict(id=change["request_id"],approve=True))
            assert inspect()["autostart"]=="enabled"
        finally:
            panel.send("panel/api-keys",dict(action="revoke",id=agent["key"]["id"]))
        initial=root("systemctl","show",unit,"-p","MainPID","--value")
        disabled=request("disable")
        assert disabled["after"]["autostart"]=="disabled" and disabled["after"]["state"]=="active"
        assert root("systemctl","show",unit,"-p","MainPID","--value")==initial
        changed=request("limits",limits={"cpu_percent":25,"memory_high_mib":128,"tasks_max":64})
        assert changed["after"]["cpu_percent"]==25 and changed["after"]["tasks_max"]==64
        assert changed["after"]["memory_high"]==128*1024*1024
        mutate(panel,"service-control",id=target,action="stop")
        assert inspect()["state"]=="inactive"
        mutate(panel,"service-control",id=target,action="start")
        mutate(panel,"service-control",id=target,action="restart")
        assert inspect()["state"]=="active"
        history=panel.node("timeline",{"target":target})
        assert any("autostart" in json.dumps(r["changes"]) for r in history["items"])
        assert any("cpu_percent" in json.dumps(r["changes"]) for r in history["items"])
        assert panel.node("unit-info",{"id":"systemd:docker.service"})["protected"]
        mutate(panel,"unit-plan",expected=400,id="systemd:docker.service",action="disable")
        mutate(panel,"service-config",id=target,monitor=False,manage=False,restart=False)
        mutate(panel,"unit-plan",expected=400,id=target,action="enable")
        print("ok  live systemd active vs disabled, ports, timer, stale plan, CPU, memory, tasks, journal and revocation")
    finally:
        root("systemctl","stop",timer,unit)
        root("systemctl","disable",unit)
        root("systemctl","revert",unit)
        for path in paths:
            if path.exists():
                root("unlink",str(path))
        root("systemctl","daemon-reload")


if __name__=="__main__":
    run()
