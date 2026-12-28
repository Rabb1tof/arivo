"""Capture actual Fail2ban CLI replies in a disposable network namespace.

A synthetic jail monitors only an empty temporary file. The action is the
shell no-op, so the daemon cannot alter any firewall or launch a network tool.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def stock_actions(payload):
    """Render the distribution's templates without activating any of them."""
    sys.path.insert(0, str(payload / "usr/lib/python3/dist-packages"))
    from fail2ban.client.actionreader import ActionReader

    actions = {}
    for action, scope in [("nftables", None), ("iptables", None), ("nftables", "allports")]:
        reader = ActionReader(action, "sshd", {"type": scope} if scope else {},
                              basedir=str(payload / "etc/fail2ban"))
        assert reader.read()
        reader.getOptions({})
        fields = dict(reader.convert()[1][-1])
        key = action if not scope else action + "-" + scope
        actions[key] = {field: fields[field] for field in (
            "actionstart", "actioncheck", "actionban", "actionunban", "port", "protocol", "name"
        )}
    return actions


def sample(payload):
    if not __debug__ or os.getuid() == 0:
        raise SystemExit("Use a non-privileged isolated test user")
    links = {line.split(":")[0].strip() for line in Path("/proc/net/dev").read_text().splitlines()[2:]}
    assert links == {"lo"}, "The fixture requires a private network namespace"
    with tempfile.TemporaryDirectory(prefix="arivo-f2b-") as directory:
        home = Path(directory)
        (home / "filter.d").mkdir()
        (home / "action.d").mkdir()
        sock = home / "test.sock"
        pid = home / "test.pid"
        watch = home / "empty.log"
        watch.touch()
        (home / "fail2ban.conf").write_text(f"""[Definition]
loglevel = ERROR
logtarget = {home}/fixture.log
socket = {sock}
pidfile = {pid}
dbfile = None
allowipv6 = auto
""")
        (home / "jail.conf").write_text(f"""[sshd]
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
action = fixture
""")
        (home / "filter.d/fixture.conf").write_text("[Definition]\nfailregex = ^Failed fixture <HOST>$\n")
        (home / "action.d/fixture.conf").write_text("[Definition]\nactionstart =\nactionstop =\nactionban = :\nactionunban = :\n")
        env = dict(PATH="/usr/bin:/bin", HOME=directory, LC_ALL="C.UTF-8",
                   PYTHONPATH=str(payload / "usr/lib/python3/dist-packages"))

        def command(utility):
            return ["/usr/bin/python3", "-B", str(payload / "usr/bin" / ("fail2ban-" + utility)),
                    "-c", directory, "-s", str(sock), "-p", str(pid)]

        def call(cmd):
            return subprocess.check_output(command("client") + cmd.split(), env=env, text=True,
                                            stderr=subprocess.DEVNULL, timeout=10).strip()

        def read():
            return {cmd: call(cmd) for cmd in [
                "status", "get sshd maxretry", "get sshd bantime", "get sshd findtime",
                "get sshd ignoreip", "get sshd actions", "get sshd banip --with-time"]}

        server = subprocess.Popen(command("server") + ["-f", "start"], env=env, cwd=home,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for _ in range(60):
                if server.poll() is not None:
                    raise RuntimeError("The test Fail2ban daemon did not start")
                if sock.exists():
                    try:
                        if call("get sshd maxretry") == "5":
                            break
                    except subprocess.CalledProcessError:
                        pass
                time.sleep(.1)
            else:
                raise TimeoutError("Fail2ban did not activate its fixture jail")
            assert call("set sshd banip 192.0.2.19") == "1"
            before = read()
            assert call("set sshd unbanip 192.0.2.19") == "1"
            assert call("set sshd maxretry 4") == "4"
            return {"blocked": before, "released": read(), "stock": stock_actions(payload)}
        finally:
            if server.poll() is None:
                server.terminate()
            try:
                server.wait(timeout=8)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait(timeout=5)


if __name__ == "__main__":
    print(json.dumps(sample(Path(sys.argv[1]).resolve(strict=True))))
