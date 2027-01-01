#!/usr/bin/env bash
# Destructive. One fresh disposable Linux guest per initial engine.
set -euo pipefail
[[ $# == 2 && $2 =~ ^(none|caddy|traefik)$ ]] || {
    echo "Usage: bash tests/ci_proxy.sh ./arivo none|caddy|traefik" >&2
    exit 2
}
[[ $(id -u) != 0 && $(uname -s) == Linux && -e /sys/fs/cgroup/cgroup.controllers ]]
[[ ( "${ARIVO_LAB_VM:-}" == yes && "$(hostname)" == arivo-lab-* ) ||
   ( "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted ) ]]
for path in /etc/arivo /var/lib/arivo /usr/local/bin/arivo /etc/arivo-{caddy,traefik} \
            /var/lib/arivo-executor/{instances,kept-apps} /usr/local/lib/arivo/{caddy,traefik,bridge} \
            /etc/systemd/system/arivo-{caddy,traefik,bridge}.service /etc/systemd/system/arivo-bridge.socket; do
    sudo -n test ! -e "$path" || { echo "Guest is not fresh: $path" >&2; exit 1; }
done
binary=$(realpath "$1")
mode=$2
cache=${ARIVO_PROXY_CACHE:-"$HOME"}
if [[ -n "${ARIVO_PROXY_REALITY_DIR:-}" && $mode != traefik ]]; then
    echo "Use a fresh Traefik guest for the optional REALITY check" >&2
    exit 2
fi
sudo -n docker image inspect arivo-test:local >/dev/null
sudo -n docker compose version
export ARIVO_DOCKER_TIMINGS=yes
if [[ $mode != none ]]; then
    for engine in caddy traefik; do
        test -s "$cache/$engine.tar.gz"
    done
fi

umask 077
scratch=$(mktemp -d)
channel="$scratch/channel"
dropin=/run/systemd/system/arivo-broker@.service.d/zz-arivo-proxy-lab.conf
sudo -n test ! -e "$dropin"
admin=(sudo -n env ARIVO_PROXY_HTTP_PORT=19080 ARIVO_PROXY_HTTPS_PORT=19443)
if [[ -n "${ARIVO_CLI_PROFILE:-}" ]]; then
    admin+=("LLVM_PROFILE_FILE=$ARIVO_CLI_PROFILE")
    export LLVM_PROFILE_FILE="$ARIVO_CLI_PROFILE"
fi
installed=no
cleanup() {
    if [[ $installed == yes ]]; then
        "${admin[@]}" sh "$channel/uninstall.sh" --yes >/dev/null || echo "Check failed disposable guest" >&2
    fi
    sudo -n rm -f -- "$dropin"
    sudo -n systemctl daemon-reload
    rm -rf -- "$scratch"
}
trap cleanup EXIT
export NO_PROXY='*' no_proxy='*' PYTHONDONTWRITEBYTECODE=1
unset PYTHONOPTIMIZE ARIVO_PAYLOAD_BASE
openssl genpkey -algorithm ED25519 -out "$scratch/signing.pem"
sh packaging/package.sh "$binary" "$scratch/signing.pem" "$channel" "file://$channel"
(cd "$channel" && sha256sum -c SHA256SUMS)
sh "$channel/install.sh" --help > "$scratch/help"
for choice in caddy traefik none; do
    grep -Fq -- "--proxy $choice" "$scratch/help"
done
sha256sum "$binary"
sudo -n mkdir -p "$(dirname "$dropin")"
printf '%s\n' '[Service]' 'Environment=ARIVO_PROXY_HTTP_PORT=19080 ARIVO_PROXY_HTTPS_PORT=19443' |
    sudo -n tee "$dropin" >/dev/null
sudo -n systemctl daemon-reload

public_ports() {
    sudo -n ss -H -ltunp | awk '$5 ~ /:(80|443)$/ {print $1, $5, $7}' | sort
}
public_ports > "$scratch/ports"
check_free() {
    public_ports | cmp "$scratch/ports" -
    sudo -n ss -H -ltun | awk '$5 ~ /:(8731|19080|19443|18080|28731|28732)$/ {print; occupied=1} END {exit occupied}'
}
install_panel() {
    check_free
    "${admin[@]}" setsid --wait sh "$channel/install.sh" panel --native --profile all --proxy "$mode" "$@" > "$scratch/setup"
    installed=yes
    cmp "$binary" /usr/local/bin/arivo
    curl --noproxy '*' -fsS --max-time 10 http://127.0.0.1:8731/healthz >/dev/null
}
remove_panel() {
    "${admin[@]}" sh "$channel/uninstall.sh" --yes > "$scratch/uninstall"
    installed=no
    for path in /etc/arivo /var/lib/arivo /usr/local/bin/arivo /usr/local/lib/arivo/{caddy,traefik,bridge} \
                /etc/systemd/system/arivo-{caddy,traefik,bridge}.service /etc/systemd/system/arivo-bridge.socket; do
        sudo -n test ! -e "$path"
    done
    check_free
}

retained_traefik() {
    # The preceding test has already checked a same-version reinstall with
    # the original owner. This final disposable case removes that panel.
    RUNNER_TEMP="$scratch" PYTHONPATH=tests python3 -B -u - "$channel" <<'PY'
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
from lab_deploy import place
from lab_domains import free_port
from lab_proxy_wire import HTTP, HTTPS, Gateway, eventually
from lab_services import connect, mutate, root

channel = Path(sys.argv[1])
panel = connect()
project = "kept" + secrets.token_hex(5)
host = project + ".test"
source = project + ".py"
place(source, Path("tests/lab_proxy_service.py").read_text())
try:
    app = mutate(panel, "deploy", config=dict(project=project, instance="web",
                 method="systemd", source=source, port=free_port(), health="/ready",
                 env={"LABEL": "kept"}, domains=[host]))
finally:
    root("unlink", "/srv/arivo/sources/" + source)
gateway = Gateway(panel.node("proxy-ca")["pem"])
mutate(panel, "access-log-save", confirm=True,
       settings=dict(enabled=True, proxy=True, panel=False, domains=[host]))
def observed():
    entries = panel.node("access-log", {"host":host})["items"]
    assert entries and entries[0]["status"] == 200 and entries[0]["instance"] == app["id"]
    assert entries[0]["origin"] == "traefik" and "×" in entries[0]["client"]
    assert "private-request-marker" not in json.dumps(entries)

eventually(lambda: gateway.request(host, "/ready", headers={"X-Test": "private-request-marker"}))
eventually(observed)
mutate(panel, "access-log-save", confirm=True, settings=dict(enabled=False))
mutate(panel, "access-log-clear", confirm=True)
print("ok  optional_traefik_access_collection_masks_addresses_and_excludes_headers")
unit = app["runtime"]["primary"].split(":", 1)[1]
def processes():
    return [int(root("systemctl", "show", u, "-p", "MainPID", "--value"))
            for u in [unit, "arivo-traefik.service"]]

original = processes()
assert min(original) > 0
def ready():
    assert processes() == original
    assert json.loads(gateway.request(host, "/ready")[1])["version"] == "kept"

def renew(binary):
    service = "arivo-gateway-renew.service"
    assert root("systemctl", "is-active", "arivo-gateway-renew.timer") == "active"
    assert "path=" + binary + " " in root("systemctl", "show", service, "-p", "ExecStart", "--value")
    root("systemctl", "start", service)
    assert root("systemctl", "show", service, "-p", "Result", "--value") == "success"
    eventually(ready)

admin = ["sudo", "-n", "env", f"ARIVO_PROXY_HTTP_PORT={HTTP}", f"ARIVO_PROXY_HTTPS_PORT={HTTPS}"]
if os.environ.get("ARIVO_CLI_PROFILE"):
    admin.append("LLVM_PROFILE_FILE=" + os.environ["ARIVO_CLI_PROFILE"])
cli = "/usr/local/bin/arivo"
helper = "/usr/local/lib/arivo/renew"
receipt = "/var/lib/arivo-executor/renew.sha256"
marker = "/var/lib/arivo-executor/kept-apps"
eventually(ready)
subprocess.run([*admin, "sh", channel / "uninstall.sh", "--keep-apps", "--yes"], check=True, timeout=180)
root("test", "!", "-e", cli)
root("test", "-f", marker)
renew(helper)
install = [*admin, "sh", channel / "install.sh", "panel", "--native", "--local", "--profile", "all"]
checksum = root("cat", receipt)
assert root("sha256sum", helper).split()[0] == checksum
try:
    subprocess.run(["sudo", "-n", "tee", receipt], input=b"0" * 64, check=True, stdout=subprocess.DEVNULL)
    refused = subprocess.run(install, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=180)
    assert refused.returncode and "renewal helper" in refused.stderr.decode()
    root("test", "!", "-e", cli)
    root("test", "-x", helper)
    eventually(ready)
finally:
    subprocess.run(["sudo", "-n", "tee", receipt], input=checksum.encode(), check=True, stdout=subprocess.DEVNULL)
subprocess.run(install, check=True, stdout=subprocess.DEVNULL, timeout=180)
for path in [marker, receipt, helper]:
    root("test", "!", "-e", path)
assert root("cat", "/var/lib/arivo-executor/gateway") == "traefik"
renew(cli)
print("ok  retained renewal, tampered receipt rejected, own timer restored, original app, proxy and CA")
PY
}

if [[ $mode == none ]]; then
    # Never bind an insecure test panel on a public interface.
    address=$(ip -j -4 address show scope global | python3 -c '
import ipaddress, json, sys
for link in json.load(sys.stdin):
    if link["ifname"].startswith(("docker", "veth", "br-")):
        continue
    for item in link["addr_info"]:
        ip = ipaddress.ip_address(item["local"])
        if any(ip in ipaddress.ip_network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")):
            print(ip)
            sys.exit(0)
sys.exit("No private IPv4 interface for the explicit HTTP test")')
    if "${admin[@]}" "$binary" install --native --proxy caddy --http-ip "$address" > "$scratch/rejected" 2>&1; then
        echo "HTTP without an explicit proxy opt-out was accepted" >&2
        exit 1
    fi
    grep -Fq -- '--proxy none' "$scratch/rejected"
    test ! -e /etc/arivo
    install_panel --local
    grep -Fq 'http://localhost:8731' "$scratch/setup"
    if grep -Fq "http://$address:8731" "$scratch/setup"; then
        echo "Unexpected HTTP IP advertised after --local" >&2
        exit 1
    fi
    python3 -u tests/lab_proxy.py none --local-only "$address"
    remove_panel
    install_panel --http-ip "$address"
    grep -Fq "http://$address:8731" "$scratch/setup"
    grep -Fq 'HTTP leaves the password and session unencrypted' "$scratch/setup"
    python3 -u tests/lab_proxy.py none --http-ip "$address"
else
    install_panel --local
    sudo -n install -d -m 0700 /var/lib/arivo-executor
    for engine in caddy traefik; do
        sudo -n install -m 0600 "$cache/$engine.tar.gz" /var/lib/arivo-executor/
    done
    python3 -u tests/lab_proxy.py "$mode" --installer "$channel/install.sh"
    if [[ $mode == traefik ]]; then
        retained_traefik
    fi
fi
public_ports | cmp "$scratch/ports" -
remove_panel
echo "ok  $mode signed installation and removal, unchanged public ports"
