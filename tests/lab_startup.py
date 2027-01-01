"""Two phases of the boot projection check. Only inside a disposable offline VM.
The harness supplies the reboot between prepare and verify. No reboot here.
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time

from lab_services import connect, mutate, require_guest, root

LAB = Path("/home/tester/lab")
AGENT = "/var/lib/arivo-fixture-agent"
UNITS = ("sample-off.service", "sample-on.service", "sample-by-time.service", "sample-fd.service")
HOST = ("arivo.service", "arivo-agent.service", "docker.service")


def confined():
    require_guest()
    assert socket.gethostname().startswith("arivo-lab-")
    assert os.environ.get("ARIVO_LAB_VM") == "yes"
    assert root("systemd-detect-virt", "--vm") in ("kvm", "qemu")
    assert not root("ip", "route", "show", "default")
    assert Path.cwd() == LAB


def unit(name, spec):
    path = "/etc/systemd/system/" + name
    root("test", "!", "-e", path)
    subprocess.run(["sudo", "-n", "tee", path], input=spec, stdout=subprocess.DEVNULL,
                   text=True, check=True)


def state(s):
    return root("systemctl", "show", "--property=ActiveState", "--value", s)


def containers():
    return {v["Name"][1:]: (v["Id"], v["State"]["Pid"], v["State"]["Running"],
                           v["NetworkSettings"]["Ports"], v["Mounts"])
            for v in json.loads(root("docker", "inspect", "boot-worker", "existing-site", "boot-manual"))}


def wait_for(panel, name):
    until = time.monotonic() + 150
    while time.monotonic() < until:
        item = next((v for v in panel.send("panel/nodes") if v.get("name") == name), None)
        if item and item["online"] and (item.get("snapshot") or {}).get("discovery"):
            return item
        time.sleep(1)
    raise AssertionError("waiting for agent inventory")


def prepare():
    panel = connect()
    root("systemctl", "enable", "docker.service")
    root("docker", "run", "-d", "--init", "--read-only", "--cap-drop=ALL",
         "--restart=on-failure", "--network=none", "--name", "boot-worker",
         "arivo-test:local", "/bin/busybox", "sleep", "86400")
    root("docker", "run", "-d", "--init", "--read-only", "--cap-drop=ALL",
         "--restart=no", "--network=none", "--name", "boot-manual",
         "arivo-test:local", "/bin/busybox", "sleep", "86400")
    root("docker", "run", "-d", "--init", "--read-only", "--cap-drop=ALL", "--restart=always",
         "--label=com.docker.compose.project=shop", "--label=com.docker.compose.service=site",
         "--name", "existing-site", "-p", "127.0.0.1:18080:8080",
         "arivo-test:local", "/bin/busybox", "httpd", "-f", "-p", "8080", "-h", "/tmp")
    before = containers()
    assert all(v[2] for v in before.values())
    for name in UNITS:
        unit(name, "[Service]\nExecStart=/bin/sleep infinity\n[Install]\nWantedBy=multi-user.target\n")
    unit("sample-by-time.timer", "[Timer]\nOnBootSec=20s\nUnit=sample-by-time.service\n[Install]\nWantedBy=timers.target\n")
    unit("sample-fd.socket", "[Socket]\nListenStream=/run/sample-fd.sock\nService=sample-fd.service\n[Install]\nWantedBy=sockets.target\n")
    root("install","-d","-m","700","-o","arivo","-g","arivo",AGENT)
    invite = panel.send("panel/invite", dict(name="lab-observer", local=True, control=False, updates=False,
                                            address="127.0.0.1:18732"))["code"]
    status = subprocess.run(["sudo","-n","-u","arivo","/usr/local/bin/arivo","--home",AGENT,"join","--yes"],
                            input=invite+"\n", capture_output=True, text=True, timeout=90)
    assert status.returncode==0, "observer registration"
    unit("arivo-agent.service","[Unit]\nAfter=arivo.service arivo-broker.socket\n[Service]\nUser=arivo\n"
         "ExecStart=/usr/local/bin/arivo --home "+AGENT+" agent --broker /run/arivo-executor.sock\n"
         "Restart=on-failure\n[Install]\nWantedBy=multi-user.target\n")
    root("systemctl","daemon-reload")
    root("systemctl","enable","sample-on.service")
    root("systemctl","start","sample-off.service")
    root("systemctl","enable","--now","sample-fd.socket","sample-by-time.timer","arivo-agent.service")
    observer=wait_for(panel,"lab-observer")
    assert not observer["control"]
    discovered=observer["snapshot"]["discovery"]
    assert discovered["containers"]==3 and discovered["standalone"]==2 and discovered["groups"]==1
    assert any(p["host"]==18080 and p["name"]=="existing-site" for p in discovered["ports"])
    assert containers()==before
    print("ok  observer connected to occupied host with unchanged site and worker")
    active = panel.node("services",{"refresh":True})["items"]
    for name in UNITS:
        assert any(row["name"]==name for row in active),name
        mutate(panel,"service-config",id="systemd:"+name,monitor=True)
    states={name:state(name) for name in UNITS+HOST}
    report=panel.node("services", {"boot":True})
    by_name={v["name"]:v for v in report["items"]}
    for name,expected in [("sample-off.service","manual"),("sample-on.service","enabled"),
                          ("sample-by-time.service","activation"),("sample-fd.service","activation"),
                          ("boot-worker","conditional"),("boot-manual","manual"),("existing-site","enabled"),*((n,"enabled") for n in HOST)]:
        row=by_name.get(name)
        assert row and row["verdict"]==expected,(name,expected,row)
        print("prediction",name,row["current"],row["verdict"])
    assert states=={name:state(name) for name in UNITS+HOST}
    assert containers()==before
    assert states["sample-off.service"]=="active" and states["sample-on.service"]=="inactive"
    (LAB/"before-boot").write_text(json.dumps({"boot":Path("/proc/sys/kernel/random/boot_id").read_text(),
        "predictions":by_name,"ids":{k:v[0] for k,v in before.items()}}))
    print("ok  boot preview did not start or stop services")


def verify():
    before=json.loads((LAB/"before-boot").read_text())
    assert before["boot"]!=Path("/proc/sys/kernel/random/boot_id").read_text()
    panel=connect()
    assert wait_for(panel,"lab-observer")["control"] is False
    for name in UNITS+HOST+("sample-by-time.timer","sample-fd.socket"):
        status=state(name)
        print("observed",name,status)
        assert status==("inactive" if name in ("sample-off.service","sample-fd.service") else "active")
    current=containers()
    assert before["ids"]=={k:v[0] for k,v in current.items()}
    for k,v in current.items():
        print("observed",k,"running" if v[2] else "stopped")
    # A non-zero exit during shutdown can activate on-failure. It is not
    # either a guaranteed startup or a guarantee of remaining stopped.
    assert current["existing-site"][2] and not current["boot-manual"][2]
    worker = before["predictions"]["boot-worker"]
    assert worker["verdict"]=="conditional" and "on-failure" in worker["mechanism"]
    assert root("docker","inspect","--format","{{.HostConfig.RestartPolicy.Name}}","boot-worker")=="on-failure"
    assert root("systemctl","is-enabled","sample-on.service")=="enabled"
    assert root("systemctl","show","--property=UnitFileState","--value","sample-off.service")=="disabled"
    after=panel.node("services",{"refresh":True})["items"]
    for name, (_, _, running, _, _) in current.items():
        assert next(row for row in after if row["name"]==name)["running"] == running
    print("ok  boot ID changed and startup exceptions confirmed across reboot")


if __name__=="__main__":
    confined()
    {"prepare":prepare,"verify":verify}[sys.argv[1]]()
