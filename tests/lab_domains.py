"""Caddy end-to-end using a reserved .test name, no public certificate issuance."""
import time
import uuid
import subprocess
from lab_services import connect, root, mutate

def main():
    p = connect()
    name = "route" + uuid.uuid4().hex[:6]
    c = dict(project=name, instance="prod", method="docker", source="arivo-test:local",
             start="/bin/busybox mkdir -p /tmp; echo verified >/tmp/probe; exec /bin/busybox httpd -f -h /tmp -p 8088",
             port=8088, health="/probe")
    host = name + ".test"
    app = mutate(p, "deploy", config=c)
    key = app["id"]
    try:
        mutate(p, "bind-domains", id=key, domains=[host])
        r = next(x for x in p.node("domains") if x["host"] == host)
        assert r["enabled"] and not r["external"]
        ca = "/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local/root.crt"
        for _ in range(25):
            time.sleep(.25)
            response = subprocess.run(["sudo", "-n", "curl", "--max-time", "2", "--noproxy", "*",
                                       "--resolve", f"{host}:443:127.0.0.1", "--cacert", ca,
                                       "-fsS", f"https://{host}/probe"], capture_output=True)
            if response.returncode == 0:
                break
        assert response.returncode == 0 and response.stdout.strip() == b"verified", response.stderr[:200]
        print("ok  caddy_managed_tls_to_internal_container")
        mutate(p, "bind-domains", id=key, domains=[])
        assert all(r["host"] != host for r in p.node("domains"))
        print("ok  detach_domain_without_stopping_application")
    finally:
        mutate(p, "lifecycle", id=key, action="stop")

if __name__ == "__main__":
    main()
