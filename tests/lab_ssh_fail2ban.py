"""Offline QEMU only. Read a real Fail2ban jail through the Arivo HTTPS API.

Run as the VM's unprivileged lab user with ARIVO_LAB_VM=yes. The argument is
the directory of the two Ubuntu 24.04 packages below. No package is installed,
no live Fail2ban is used, and only the inert fixture can receive ban commands.
"""
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import uuid

from lab_services import root
from lab_ssh_config import guest_only
from lab_ssh_https import https_panel

PACKAGES = {
    "fail2ban.deb": "f0f1047f6787d3cbf2552bdbcadd5752e50d618b7b9bb3eafdb9ec50f44ee469",
    "python3-pyasyncore.deb": "3e96681aafcad04d13f8587c0ddbba9b3df23a65088a7128cffc66bdc4ec13d7",
}


def exercise(panel, base, write, action):
    assert action in ("fixture", "nftables", "nftables[type=allports]")
    ident = uuid.uuid4().hex[:12]
    conf, pkg = base/"config", base/"pkg"
    state = base/ident
    root("mkdir", "-m", "0700", "--", str(state))
    sock, pid, watch = state/"jail.sock", state/"jail.pid", state/"empty.log"
    write(watch, "")
    write(conf/"fail2ban.conf", f"""[Definition]
loglevel = ERROR
logtarget = {state}/fixture.log
socket = {sock}
pidfile = {pid}
dbfile = None
allowipv6 = auto
""")
    # The stock actions never receive a ban. They have no host network,
    # no CAP_NET_ADMIN and no access to the firewall CLI.
    selected = {"fixture":"fixture", "nftables":"nftables[actionstart_on_demand=true]",
                "nftables[type=allports]":"nftables[type=allports,actionstart_on_demand=true]"}[action]
    write(conf/"jail.conf", f"""[sshd]
enabled = true
backend = polling
logpath = {watch}
filter = fixture
usedns = no
ignoreself = false
ignoreip = 127.0.0.0/8 ::1
maxretry = 5
bantime = 600
findtime = 600
action = {selected}
""")
    unit = "arivo-test-jail-" + ident + ".service"
    # The fixture probes the daemon repeatedly through short-lived Python
    # clients. Allow the whole sequence on an emulated CPU, while preserving
    # every per-command timeout and the isolation of the jail.
    isolated = ["systemd-run","--quiet","--collect",
                "--property=PrivateNetwork=true","--property=RestrictAddressFamilies=AF_UNIX",
                "--property=ProtectSystem=strict","--property=ReadWritePaths="+str(state),
                "--property=PrivateTmp=true","--property=ProtectHome=true",
                "--property=NoNewPrivileges=true","--property=CapabilityBoundingSet=",
                "--property=InaccessiblePaths=-/usr/sbin/nft -/usr/sbin/iptables -/usr/sbin/ip6tables",
                "--property=UMask=0077","--property=RuntimeMaxSec=360s",
                "--setenv=PYTHONPATH="+str(pkg/"usr/lib/python3/dist-packages")]

    def command(tool):
        return ["--","/usr/bin/python3","-B",str(pkg/"usr/bin"/("fail2ban-"+tool)),
                "-c",str(conf),"-s",str(sock),"-p",str(pid)]

    def read():
        status = panel.node("ssh-protection")
        safe = {k:status.get(k) for k in ("installed","running","jails_known","blocked_known",
                                          "writable","reason")}
        assert status["installed"] and status["running"] and status["jails"]==["sshd"], safe
        assert status["blocked_known"] and status["rules"] and status["rules"]["maxretry"]==5, safe
        assert status["can_unban"] == (action=="nftables"), safe
        # The broker has a private network namespace and cannot attest to
        # the SSH listener. A recognised action alone must not enable bans.
        assert not status["writable"] and not status["ssh_ports"]["listening"], safe
        return status

    root(*isolated, "--unit="+unit, *command("server"), "-f","start")
    try:
        for _ in range(50):
            probe = subprocess.run(["sudo","-n","test","-S",sock], capture_output=True, timeout=5)
            if probe.returncode == 0:
                try:
                    if root(*isolated,"--wait","--pipe",*command("client"),"get","sshd","maxretry")=="5":
                        break
                except subprocess.CalledProcessError:
                    pass
            time.sleep(.2)
        else:
            raise RuntimeError("The isolated jail did not become ready")
        status = read()
        assert not status["blocked"]
        if action=="fixture":
            # The action consists solely of shell built-ins which do nothing.
            address="192.0.2.19"
            for operation,blocked in [("banip",True),("unbanip",False)]:
                assert root(*isolated,"--wait","--pipe",*command("client"),
                            "set","sshd",operation,address)=="1"
                rows=read()["blocked"]
                if blocked:
                    assert len(rows)==1 and rows[0]["ip"]==address and rows[0]["seconds"]==600
                else:
                    assert not rows
        elif action=="nftables":
            assert status["rules"]["port"]==22 and status["rules"]["action"]=="nftables"
            assert status["port_status"]=="unknown"
            panel.node("ssh-protection-plan", dict(action="ban", ip="192.0.2.19"), 400)
        else:
            assert status["reason"]
        print("ok  isolated Fail2ban API",action,flush=True)
    finally:
        subprocess.run(["sudo","-n","systemctl","stop",unit], capture_output=True, timeout=20)


def run(packages):
    guest_only()
    assert os.environ.get("ARIVO_LAB_VM")=="yes"
    assert all(row.split(":")[0].strip()=="lo" for row in Path("/proc/net/dev").read_text().splitlines()[2:])
    assert not Path("/run/fail2ban/fail2ban.sock").exists()
    dropin = Path("/run/systemd/system/arivo-broker@.service.d")/("test-jail-"+uuid.uuid4().hex+".conf")
    assert not dropin.exists()
    base = Path(root("mktemp","-d","/opt/arivo-f2b.XXXXXXXXXX"))
    assert re.fullmatch(r"/opt/arivo-f2b\.[a-zA-Z0-9]{10}",str(base))
    pkg,conf=base/"pkg",base/"config"
    try:
        for package,checksum in PACKAGES.items():
            path = base/package
            root("install","-m","0600","--",str(packages/package),str(path))
            assert root("sha256sum",str(path)).split()[0]==checksum, "Use verified Ubuntu fixture packages"
            root("dpkg-deb","-x",str(path),str(pkg))
        with tempfile.TemporaryDirectory() as work:
            def write(target,body):
                source=Path(work)/"input"
                source.write_text(body)
                root("install","-D","-m","0600","--",str(source),str(target))
            write(conf/"filter.d/fixture.conf","[Definition]\nfailregex = ^Failed fixture <HOST>$\n")
            write(conf/"action.d/fixture.conf","[Definition]\nactionstart =\nactionstop =\nactionban = :\nactionunban = :\n")
            root("install","-m","0600",str(pkg/"etc/fail2ban/action.d/nftables.conf"),str(conf/"action.d/nftables.conf"))
            # Only transient broker units see these paths. The package is
            # read-only, including all Python imports. No host files replaced.
            write(dropin, "[Service]\nPrivateNetwork=true\nRestrictAddressFamilies=AF_UNIX\n"
                  + f"BindReadOnlyPaths={conf}:/etc/fail2ban\n"
                  + f"BindReadOnlyPaths={pkg}/usr/bin/fail2ban-client:/usr/bin/fail2ban-client\n"
                  + f"BindReadOnlyPaths={pkg}/usr/lib/python3/dist-packages:/usr/lib/python3/dist-packages\n")
            root("systemctl","daemon-reload")
            with https_panel() as panel:
                for action in ["fixture","nftables","nftables[type=allports]"]:
                    exercise(panel,base,write,action)
    finally:
        if dropin.exists():
            root("unlink",str(dropin))
            root("systemctl","daemon-reload")
        root("rm","-rf","--one-file-system","--",str(base))


if __name__=="__main__":
    run(Path(sys.argv[1]))
