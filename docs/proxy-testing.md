<a id="проверка-режимов-прокси-на-одноразовых-linux-вм"></a>

# Test proxy modes in disposable Linux VMs

<!-- arivo-languages -->
**English** · [Русский](proxy-testing.ru.md)
<!-- /arivo-languages -->

For server configuration, see [proxy selection](proxy.md) and [domains and HTTPS](domains.md). This guide covers testing. The [installation scenario](../tests/ci_proxy.sh) installs and removes Arivo, manages systemd services, runs apps and changes test container networks. Run it only on an isolated VM without an existing Arivo installation or apps.

<a id="подготовка"></a>

## Preparation

- Use a GitHub-hosted runner or a VM named `arivo-lab-*` with `ARIVO_LAB_VM=yes`. You need a regular user with passwordless `sudo`.
- Install Linux with systemd and cgroup v2, Python 3.10 or later, Bash, OpenSSL, iproute2, `/usr/bin/curl` with HTTP/2 support and the standard Arivo utilities.
- Keep TCP ports 8731, 18080, 19080 and 19443, UDP 19443 and local TCP ports 28731 and 28732 free. Start without an Arivo installation or saved apps. HTTP by IP checks require a private IPv4 address on an interface in an isolated network.
- All three runs require Docker Engine, Compose and a local `arivo-test:local` image containing `/bin/busybox`, `/bin/sh` and `/tmp`. See the [installation scenario](../tests/ci_install.sh) for image build instructions.
- For Caddy and Traefik runs, put the pinned archives for both engines for the guest architecture in `$HOME/caddy.tar.gz` and `$HOME/traefik.tar.gz`. To use another directory set `ARIVO_PROXY_CACHE`. Arivo verifies checksums during extraction. In CI, [proxy_setup.sh](../tests/proxy_setup.sh) prepares the archives.

<a id="запуск"></a>

## Run

Start at the repository root. Replace `./arivo` with the path to the Linux binary under test. On a VM outside GitHub Actions, run `export ARIVO_LAB_VM=yes` first. You can run sequentially on one guest after successfully removing Arivo. Restore a clean snapshot after a failed run.

```sh
bash tests/ci_proxy.sh ./arivo none
ARIVO_PROXY_TIMEOUT=yes bash tests/ci_proxy.sh ./arivo caddy
bash tests/ci_proxy.sh ./arivo traefik
```

<a id="проверка-восстановления-после-перезагрузки"></a>

### Verify recovery after reboot

The [separate boot test](../tests/lab_reboot.py) requires a disposable VM named `arivo-lab-7` with a clean native installation at the version in [Cargo.toml](../Cargo.toml), Caddy mode, test UFW and a working hypervisor console. Use `--local`. Store both verified proxy archives in the test user’s home directory. Configure executor ports 19080 and 19443 as in the main scenario. The test creates its own owner and requires a fresh panel.

1. Run `ARIVO_LAB_VM=yes python3 -B tests/lab_reboot.py ports`. After successfully creating an unconfirmed UDP rule, reboot the VM within 150 seconds.
2. After boot, run `ARIVO_LAB_VM=yes python3 -B tests/lab_reboot.py proxy`. The test checks both IP rule families and the rollback reason. It starts switching the test site to Traefik. Reboot again before confirmation.
3. Run `ARIVO_LAB_VM=yes python3 -B tests/lab_reboot.py verify`. This checks restoration of Caddy, trust in the previous root, working HTTPS and another engine switch in both directions.

The script leaves rebooting to the operator. Restore a clean test VM snapshot before repeating the run.

<a id="что-проверяет-общий-сценарий"></a>

### Main scenario setup

For each installation, the scenario creates a temporary signing key and local `file://` channel, verifies SHA-256 and compares the installed file with the supplied binary. The installer starts the panel as a service. Owner credentials exist only during the test. The test clients resolve `.test` names to loopback. They send the original Host and SNI, verify the TLS chain against the root from the API and leave DNS, the hosts file and system trust store intact.

A temporary `arivo-broker@.service` override sets ports 19080 and 19443. The scenario compares listeners on 80 and 443 with the initial state. External NAT and internet access are outside this test.

<a id="что-проверяет-прогон"></a>

## Checks by run

| Run | Observable result |
| --- | --- |
| All three | Sign-in, sign-out, repeated sign-in, rejection without authorization, deployment of two instances, restart, log, live CPU and memory, removal of a stopped instance, unchanged neighboring process PID and full Arivo removal. |
| `none` | Localhost-only panel first, then explicit `--http-ip` with private IPv4 and preserved localhost. Checks include a different Origin, a mismatched Host and session binding to the address. Apps respond on the local port. Direct network access needs separate confirmation. Domains and TCP routes remain disabled. |
| `caddy` and `traefik` | Deferred installation, preservation of an occupied port, HTTPS via the managed engine, two domains for the panel and site, 307 retaining the URI and 405 for POST to a panel alias. An app on the same host and another port gets its own cookies without panel cookies. Checks include port 18080, a port change, WebSocket data transfer, streaming, HTTP/2 and HTTP/3 where supported by the client. |
| `caddy` and `traefik` | Compose serves `/api`, `/api/v2`, `/apix` and a nested path. Check responses, addresses and PIDs after Docker IP changes. A third-party Compose container requires permission and a declared port. Revocation disables the route. Regranting leaves it paused. Separate checks cover app update and rollback, then reinstall without specifying an engine. |
| `caddy` | Switch to Traefik and back, including switch and cancellation requests through the panel’s HTTPS domain with an open metrics stream. Expect an immediate task ID, closure of the old stream and a new one in the same session. Check app PIDs, the previous trusted CA, stale plan, occupied internal port, backup permissions and prevention of concurrent deployment. Stopping the trial Traefik must block confirmation. Cancellation must restore Caddy. With `ARIVO_PROXY_TIMEOUT=yes`, also check automatic recovery after 150 seconds without confirmation. |
| Both runs involving Traefik | A test service echoes the received bytes inside TLS. The client checks the certificate against the service’s own certificate, SNI and the actual client address. Test name conflicts in both directions, service stop while sites stay reachable, blocked engine switch, pause, repeated conflict check and deletion. |
| `traefik` | A TCP route keeps working after deleting the last HTTPS site and disabling the panel domain. Removing that route closes the listeners. |

The baseline run uses a test TLS service to check data transfer and SNI selection. A GitHub-hosted runner with Chromium prepared and `ARIVO_INSTALLED_UI=yes` also checks [browser sign-in over HTTP by IP](../tests/http_ip_browser.cjs) in `none` mode. Verify a real SSH tunnel and VM reboot separately.

[Certificate transfer and renewal with Pebble](proxy-acme.md) requires a separate clean installation with ports 80 and 443 free. The main scenario calls `gateway-renew` to check reachable routes and preserved app processes after maintenance. This call alone cannot confirm certificate issuance.

<a id="локальные-порты-и-прямой-доступ-в-режиме-none"></a>

### Local ports and direct access in `none` mode

For systemd, Docker and Compose, the test requests `http://localhost:18080/ready` and `http://127.0.0.1:18080/ready` in turn. Each app has a distinct response. With `port=18080`, `bind=0` and `publish=0`, the app must respond locally and remain inaccessible over the guest’s network IPv4 address. The test systemd service reads `HOST` and `PORT`. For Docker and Compose the test also verifies actual port bindings. A `ports` entry in the source Compose file alone cannot authorize network access.

Deploying another instance on the same port must fail while the app runs and after it stops with the socket closed. The test checks startup, restart and release of the reservation after deletion. An explicit `bind` lets a container use a different local port while a systemd service occupies 18080.

The test temporarily opens TCP 18080 and selected free ports on every IPv4 interface of the guest. Apps return a single test word. Network address requests originate on that same VM. They leave provider rules and access from other computers untested.

- For each launch method, check rejection of `publish=18080` without consent, creation and switching with `direct_public=true`, then closure with `publish=0`. Changing publication on a running instance changes the PID and preserves the release.
- For Docker and Compose, after changing the external port, test both bindings through Docker and HTTP. Port 18080 must respond only on localhost. The new port must also respond on the network IPv4 address. Disabling it leaves localhost:18080.
- For systemd, assigning a different external port must fail before stopping the process. A separate service ignores `HOST` and binds to `0.0.0.0` in local mode. Check rejection and socket closure.
- For systemd, the test requests a UFW preview without confirming a change. For containers, check that the panel offers no UFW opening prompt. View Docker bindings under **Network → Ports**.
- While direct access is enabled, plans to switch to Caddy and Traefik must identify the owner and port even after the instance stops. Disabling access clears the blocker. A stopped instance remains stopped and responds locally only on its next start.

This scenario uses internal port 18080. See [local access settings](proxy.md#open-an-app-without-a-proxy) for the rule covering container ports below 1024.

<a id="дополнительный-прогон-с-xray-reality-и-3x-ui"></a>

## Additional Xray REALITY and 3x-ui run

The [separate scenario](../tests/lab_proxy_reality.py) runs only on installations starting with Traefik. Transfer verified official archives for [Xray-core v26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) and [3x-ui v3.13.0](https://github.com/MHSanaei/3x-ui/releases/tag/v3.13.0) to a disposable amd64 Linux VM in advance. Verify checksums before extraction. You also need `setpriv` from util-linux.

| Archive | Files to keep in `/opt/arivo-lab-reality` |
| --- | --- |
| `Xray-linux-64.zip` | `xray` |
| `x-ui-linux-amd64.tar.gz` | `x-ui/x-ui` and all of `x-ui/bin/` including `xray-linux-amd64` and data |

The temporary systemd user must have read access to the directory. Use mode 0755 for directories and the three executables and mode 0644 for remaining files. Use a clean extraction without user databases, profiles or keys. The scenario copies working data into a temporary directory. It installs no third-party services and downloads no programs.

A quick client and server test without Arivo installation requires only the `xray` binary. The command starts a separate temporary service using loopback only. It checks 8,192 random bytes, then stops the server and checks rejection of a repeated request. This short run does not exercise Traefik or 3x-ui.

```sh
python3 -u tests/lab_proxy_reality.py --self-check /opt/arivo-lab-reality
```

For the shared port, apps and subscription, run the full scenario.

```sh
ARIVO_PROXY_REALITY_DIR=/opt/arivo-lab-reality bash tests/ci_proxy.sh ./arivo traefik
```

Xray and 3x-ui run under a separate `DynamicUser` with `PrivateNetwork=yes` and `PrivateTmp=yes`. The isolated network must contain only `lo`. The test creates its own `.test` names, TLS 1.3 target site, temporary keys, database and subscription. On the client side, one local address `127.0.0.1:443` relays the stream through a Unix socket to Traefik’s `127.0.0.1:19443` entry point in the guest OS. In the reverse direction, three Arivo apps forward bytes to fixed Unix sockets in the isolated environment. The relays parse neither ClientHello, HTTP nor app data.

Through this address, the test checks the Arivo panel, two sites, 3x-ui sign-in HTML, the issued subscription contents and 8,192 random bytes echoed by the local HTTP handler through the REALITY client and server. After server shutdown the request must no longer reach the handler, and all five HTTPS routes are checked again. The 3x-ui subscription profile and REALITY client account are independent. The client is restricted to one local destination. Within the isolated network, [Xray rules](https://xtls.github.io/en/config/outbounds/freedom.html) permit outbound TCP only to the test HTTP handler at `127.0.0.1:25006`. The guest firewall stays unchanged.

Parameters match the [VLESS format in Xray 26.12.22](https://github.com/XTLS/Xray-core/blob/v26.12.22/infra/conf/vless.go), [REALITY settings](https://xtls.github.io/en/config/transports/reality.html) and [3x-ui 3.13.0 API](https://github.com/MHSanaei/3x-ui/blob/v3.13.0/internal/web/controller/inbound.go). The `reality_lab` lines identify stages and counters without keys, subscription contents or API token. `entry` covers the shared port, `sni_backend` measures data after Traefik route selection and `transfer.received` counts bytes at the HTTP handler. If bytes passed both stages but the handler received 0, check `server.blocked` and local destination settings. Success requires an exact match between the full response and sent data.

<a id="как-читать-результаты"></a>

## Interpret results

A successful scenario prints `ok`. Failure of any required check exits with a nonzero status. An HTTP/3 `skip` indicates the curl client lacks protocol support. The test checks for a UDP listener separately.

When starting with Caddy, `proxy_measure` lines contain JSON. Compare on one VM using the same site and `/load` route. The test also measures a single TLS service directly and through Traefik. Four persistent connections each send 20 requests per second with 8,192 bytes per response. Load defaults to 10 seconds. `ARIVO_PROXY_BENCH_SECONDS` accepts 4–120.

- `p95_ms` measures elapsed request and body reception time over an established connection. `errors` counts invalid responses and missed exchanges after disconnects.
- `success_per_s` and `reply_mib_per_s` show achieved throughput at the specified request rate. This bounded load does not measure peak capacity.
- `before`, `load` and `after` separate the initial state, load and two seconds after load. Process and cgroup CPU are percentages of one core. Process RSS and group `memory.current` are in KiB. Memory peaks come from 200 ms samples. For HTTPS via Traefik, include the separate `bridge` process.
- `proxy_switch` reports failed requests, longest interval between successful probes and state of the previous HTTPS connection. Probes normally run 200 ms apart and accelerate to 20 ms after failure. Certificate name or trust errors abort the test. A brief interruption between probes can go unnoticed.
