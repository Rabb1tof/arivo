"""Disposable Docker clients for the two network templates. No host DNS changes."""
from contextlib import contextmanager
import json
from pathlib import Path
import tempfile
import time

CADDY = "caddy:2.10.2@sha256:c3d7ee5d2b11f9dc54f947f68a734c84e9c9666c92c88a7f30b9cba5da182adb"
TAILSCALE = "tailscale/tailscale:v1.92.5@sha256:4a0aaacee6f28e724c1f80c986e5776c9c979d8f7e19274c2cae2d495cc8d625"
CLIENT = "python:3.12.12-alpine@sha256:2d91681153dd4b8cdb52d4fd34a17b9edbafa4dd3086143cfd4b6c3a84c1acb0"

# A fixed local record makes both transports testable without public resolution.
UPSTREAM = r"""
import socket,struct
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM)
s.bind(("0.0.0.0",5053))
while True:
    packet,peer=s.recvfrom(4096)
    if len(packet)<17 or packet[4:6]!=b"\0\1":continue
    try: end=packet.index(b"\0",12)+5
    except ValueError: continue
    question=packet[12:end]
    answer=b""
    if question.endswith(b"\0\1\0\1"):
        answer=b"\xc0\x0c"+struct.pack(">HHIH",1,1,1,4)+socket.inet_aton('192.0.2.10')
    header=packet[:2]+struct.pack(">HHHHH",0x8180,1,int(bool(answer)),0,0)
    s.sendto(header+question+answer,peer)
"""

QUERY = r"""
import socket,struct,sys
ip,port,allow,*source=sys.argv[1:]
from secrets import token_bytes
def exact(sock,size):
    data=b""
    while len(data)<size:
        chunk=sock.recv(size-len(data))
        if not chunk:break
        data+=chunk
    return data
for kind in [socket.SOCK_DGRAM,socket.SOCK_STREAM]:
    ident=token_bytes(2)
    query=ident+b"\x01\x00\x00\x01"+b"\x00"*6+b"\x08verified\x05arivo\x04test\x00\x00\x01\x00\x01"
    reply=b""
    with socket.socket(socket.AF_INET,kind) as s:
        s.settimeout(2)
        if source:s.bind((source[0],0))
        try:
            s.connect((ip,int(port)))
            if kind==socket.SOCK_DGRAM:
                s.send(query)
                reply=s.recv(4096)
            else:
                s.sendall(struct.pack(">H",len(query))+query)
                size=exact(s,2)
                if size:reply=exact(s,struct.unpack(">H",size)[0])
        except (TimeoutError,ConnectionError):
            pass
    if allow=="yes":
        assert reply[:2]==ident and len(reply)>=12 and reply[3]&15==0
        assert int.from_bytes(reply[6:8],"big")>0 and socket.inet_aton("192.0.2.10") in reply
    else:
        assert not reply
print("checked")
"""


def ip(docker, container):
    return docker("inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", container)


@contextmanager
def private_network(docker, name, bridge=None):
    if not name.startswith("arivo-test-"):
        raise ValueError("use an isolated Docker fixture")
    flags = ["--opt", "com.docker.network.bridge.name=" + bridge] if bridge else []
    docker("network", "create", "--internal", *flags, name)
    try:
        yield name
    finally:
        docker("network", "rm", name)


def disposable(stack, docker, network, *args):
    container = docker("run", "--detach", "--network", network, "--security-opt",
                       "no-new-privileges:true", "--log-driver", "none", *args, timeout=300)
    stack.callback(docker, "rm", "--force", "--volumes", container)
    return container


def query(docker, client, server, port, allowed):
    result = docker("exec", client, "python", "-c", QUERY, server, str(port), "yes" if allowed else "no")
    assert result == "checked"


class DnsClients:
    def __init__(self, stack, docker, network):
        def guest(*cmd):
            return disposable(stack, docker, network, "--read-only", "--cap-drop", "ALL",
                              CLIENT, "python", "-B", "-c", *cmd)
        self.docker = docker
        self.allow = guest("import time;time.sleep(900)")
        self.deny = guest("import time;time.sleep(900)")
        self.upstream = ip(docker, guest(UPSTREAM)) + ":5053"
        self.address = ip(docker, self.allow)
        self.denied = ip(docker, self.deny)
        assert self.address != self.denied

    def check(self, address, port=1053):
        eventually(lambda: query(self.docker, self.allow, address, port, True))
        query(self.docker, self.deny, address, port, False)

    def closed(self, address, port=1053):
        for client in (self.allow, self.deny):
            query(self.docker, client, address, port, False)


def eventually(test, seconds=35):
    deadline = time.monotonic() + seconds
    while True:
        try:
            return test()
        except (RuntimeError, AssertionError, ValueError):
            if time.monotonic() >= deadline:
                raise
            time.sleep(1)


def cli(docker, container, *args):
    return json.loads(docker("exec", container, "/ko-app/headscale", "--config",
                             "/etc/headscale/config.yaml", "--output", "json", *args))


def registered(docker, container, member=None):
    users = cli(docker, container, "users", "list")
    nodes = cli(docker, container, "nodes", "list")
    assert any(u.get("name") == "qa" for u in users)
    found = [n for n in nodes if n.get("name") == "arivo-device" or n.get("given_name") == "arivo-device"]
    assert len(found) == 1
    identifier = str(found[0]["id"])
    if member is not None:
        assert member == identifier
    return identifier


def register(stack, docker, server, network, url, ca, extra=()):
    cli(docker, server, "users", "create", "qa")
    uid = next(str(u["id"]) for u in cli(docker, server, "users", "list") if u["name"] == "qa")
    invitation = cli(docker, server, "preauthkeys", "create", "--user", uid, "--expiration", "10m")
    secret = invitation["key"]
    assert secret and not invitation.get("reusable")
    # Keep both the key and tailnet state off argv, the host network, logs,
    # persistent client volumes, and the runner's trusted root certificate list.
    trust = Path(stack.enter_context(tempfile.TemporaryDirectory())) / "lab-ca.pem"
    trust.write_bytes(Path(ca).read_bytes())
    trust.chmod(0o644)
    guest = disposable(stack, docker, network, "--tmpfs", "/tmp:mode=0700",
                       "--cap-drop", "ALL", "--env", "SSL_CERT_FILE=/run/lab-ca.pem",
                       "-v", str(trust)+":/run/lab-ca.pem:ro",
                       "--env", "TS_NO_LOGS_NO_SUPPORT=true", *extra,
                       "--entrypoint", "tailscaled", TAILSCALE, "--tun=userspace-networking",
                       "--socket=/tmp/ts.sock", "--state=mem:", "--port=0")
    # Write through stdin to a private tmpfs. No key appears in docker inspect.
    docker("exec", "-i", guest, "tee", "/tmp/key", stdin=secret)
    docker("exec", guest, "tailscale", "--socket=/tmp/ts.sock", "up", "--hostname=arivo-device",
           "--accept-dns=false", "--login-server="+url, "--auth-key=file:/tmp/key", "--timeout=45s")
    docker("exec", guest, "rm", "-f", "/tmp/key")
    assert secret not in docker("logs", server)
    return eventually(lambda: registered(docker, server))


class NetworkFixture:
    """An internal-only Compose network and explicitly named test peers."""

    def __init__(self, stack, docker, project, name, model, directory, work):
        self.stack, self.docker, self.name, self.work = stack, docker, name, work
        network = stack.enter_context(private_network(docker, project))
        self.network = network
        model["networks"] = {"default": {"external": True, "name": network}}
        if name == "adguard-home":
            self.clients = DnsClients(stack, docker, network)
            source = model["services"]["dns"]["configs"][0]["source"]
            assert source.startswith("acl-") and model["configs"][source] == {"file":"./Corefile"}
            policy = (directory / "Corefile").read_text()
            assert "allow net 192.168.10.2/32" in policy and "drop net *" in policy
            (work / "Corefile").write_text(policy.replace("192.168.10.2/32", self.clients.address + "/32"))
            (work / "Corefile").chmod(0o444)
            config = json.loads((directory / "AdGuardHome.yaml").read_text())
            config["dns"]["upstream_dns"] = [self.clients.upstream]
            config["filters"] = []
            (work / "AdGuardHome.yaml").write_text(json.dumps(config))
        else:
            # Use a private HTTPS endpoint with exactly the server_url from the
            # renderer. A local DERP document keeps the fixture off the Internet.
            source = model["services"]["app"]["configs"][0]["source"]
            assert source.startswith("headscale-") and model["configs"][source] == {"file":"./headscale.yaml"}
            content = (directory / "headscale.yaml").read_text()
            assert "https://app.example.org" in content
            settings = work / "headscale.yaml"
            settings.write_text(content.replace(
                "https://controlplane.tailscale.com/derpmap/default", "http://app.example.org:9080/map"))
            settings.chmod(0o444)
            node = {"Name":"999a", "RegionID":999, "HostName":"app.example.org", "STUNPort":-1, "DERPPort":443}
            region = {"RegionID":999, "RegionCode":"lab", "RegionName":"Local test", "Nodes":[node]}
            (work / "map").write_text(json.dumps({"Regions":{"999":region}}))
            (work / "Caddyfile").write_text("""{
    admin off
    auto_https disable_redirects
    skip_install_trust
}
http://:9080 {
    root * /srv
    file_server
}
https://app.example.org {
    tls internal
    reverse_proxy app:8080
}
""")
            self.proxy = disposable(stack, docker, network, "--network-alias", "app.example.org",
                "-v", str(work / "Caddyfile")+":/etc/caddy/Caddyfile:ro",
                "-v", str(work / "map")+":/srv/map:ro", CADDY)
            eventually(lambda: docker("cp", self.proxy+":/data/caddy/pki/authorities/local/root.crt", str(work / "lab-ca.pem")))

    def prepare(self, compose):
        if self.name == "adguard-home":
            compose("create", "--no-build", "--pull", "missing")
            primary = compose("ps", "--all", "--quiet", "app")
            self.docker("cp", str(self.work / "AdGuardHome.yaml"), primary+":/opt/adguardhome/conf/AdGuardHome.yaml")

    def verify(self, compose, second):
        app = compose("ps", "--all", "--quiet", "app")
        if self.name == "adguard-home":
            gate = compose("ps", "--all", "--quiet", "dns")
            mounts = json.loads(self.docker("inspect", "-f", "{{json .Mounts}}", gate))
            assert any(m["Destination"] == "/etc/coredns/Corefile" and not m["RW"] for m in mounts)
            target = ip(self.docker, gate)
            self.clients.check(target)
            if second:
                self.docker("stop", gate)
                self.clients.closed(target)
                print("ok  DNS TCP and UDP allowed, other client silent, stopped gate fails closed")
        elif second:
            mounts = json.loads(self.docker("inspect", "-f", "{{json .Mounts}}", app))
            assert any(m["Type"] == "bind" and m["Destination"] == "/etc/headscale/config.yaml"
                       and not m["RW"] and m["Source"] == str(self.work / "headscale.yaml") for m in mounts)
            registered(self.docker, app, self.member)
            print("ok  HTTPS user-space Tailscale node registration and retained Headscale node")
        else:
            self.member = register(self.stack, self.docker, app, self.network, "https://app.example.org", self.work / "lab-ca.pem")
