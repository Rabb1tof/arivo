<a id="прокси-и-прямой-доступ-к-приложениям"></a>

# Proxies and direct app access

<!-- arivo-languages -->
**English** · [Русский](proxy.ru.md)
<!-- /arivo-languages -->

Select a server and open **Network → Proxy**. The setting affects that node. For example, one server can run the panel and a blog with Caddy, while a second uses Traefik for websites and a separate TLS service.

| Mode | When to choose it |
| --- | --- |
| **Caddy** | Default for websites and APIs with automatic HTTPS. |
| **Traefik** | The same website features plus TLS forwarding by exact SNI name on shared TCP port 443. |
| **No proxy** (`none`) | Background tasks, local apps or direct IP and port access. Arivo disables domains, path routes and SNI rules. |

If your own Nginx, Caddy or Traefik already listens on 80 or 443, see [connect an existing proxy](domains.md#existing-proxy).

<a id="версия-прокси"></a>

## Proxy version

**Network → Proxy** shows the version of the binary on the selected node. The panel shows both versions if it differs from the one for new installations. `arivo update` updates Arivo while keeping the installed proxy. OS package updates also leave the Go libraries embedded in these binaries unchanged.

Before publishing a site, check advisories for the exact proxy build and plan how to restore a working configuration. Use an [external proxy](domains.md#existing-proxy) for your own update process. Avoid replacing managed service files manually.

<a id="установка"></a>

## Installation

In a terminal, run the verified installer from the [Arivo guide](../README.md). On the first interactive panel installation, choose the panel launch method, then how to publish apps. At the **Proxy** prompt, press Enter for Caddy, enter `2` for Traefik or `3` to run without a proxy.

For unattended installation with local panel access, choose one of the following commands. The last line is for a separate agent server.

```sh
sh install.sh panel --native --proxy caddy --local
sh install.sh panel --native --proxy traefik --local
sh install.sh panel --native --proxy none --local
sh install.sh agent --proxy traefik
```

For a containerized panel replace `--native` with `--docker`. When installing from a binary, use a command such as `sudo arivo install --native --proxy traefik --local`. A fresh unattended installation without `--proxy` selects Caddy. Updates and reinstalls preserve each node’s choice. Existing managed installations stay on Caddy. Use the panel to change mode.

**Configure the panel address separately.** With `--local`, use localhost on the server or an SSH tunnel. Without a proxy you can explicitly select an interface’s IPv4 address in place of `--local`, for example `sh install.sh panel --native --proxy none --http-ip 192.168.1.20`. If the installer offers HTTP by IP, the default is to decline. Accepting preserves local sign-in.

> HTTP by IP sends the owner code, password and session unencrypted. Use SSH on untrusted networks. Check the local port in the installer output or under **Settings → Addresses**.

If the local panel port is 8731, run the command on your computer and open `http://localhost:8731/`. Substitute the username and server name.

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:8731:127.0.0.1:8731 admin@server.example.org
```

<a id="как-открыть-приложение-без-прокси"></a>

## Open an app without a proxy

Set the app port during deployment. Arivo defaults to localhost on the server. For port 18080, run `curl -i http://localhost:18080/` **on the server**. To reach the same address from your computer, use an SSH tunnel and replace both occurrences of 8731 in the example above with 18080.

| Launch method | Settings | Local address on the server |
| --- | --- | --- |
| systemd | `port=18080` | `127.0.0.1:18080` if the service uses `HOST` and `PORT` |
| Docker or primary Compose service | `port=18080`, `bind=0` | `127.0.0.1:18080` |
| Docker or primary Compose service | `port=80`, `bind=0` | `127.0.0.1:18080` |
| Docker or primary Compose service | `port=80`, `bind=19001` | `127.0.0.1:19001` |

For containers, **Advanced → Local server port** (`bind`) takes priority. Without it, Arivo adds 18000 to ports 1–1023 and uses the container port number for others. `port=0` disables automatic binding. The app inside the container needs to accept connections on its container network address. Arivo settings replace mappings in the source Compose file.

Stopping an instance closes its socket and keeps its port reserved in Arivo. On conflict, edit the binding or release the port in the previous instance settings. For example, container port 80 and service port 18080 may compete for the same address.

[Docker versions before 28.0.0](https://docs.docker.com/engine/network/port-publishing/#publishing-ports) may allow a neighboring machine on the same network segment to reach a locally published port. Check your Docker version and test access from another device.

<a id="прямой-доступ-по-ip"></a>

### Direct IP access

> **A direct port is available on all IPv4 interfaces.** Traffic goes straight to the app, bypassing managed proxy HTTPS and filters. HTTP transmits data in clear text. [Docker may bypass inbound UFW rules](https://docs.docker.com/engine/network/packet-filtering-firewalls/#docker-and-ufw). Check external reachability and provider rules.
>
> [Browsers do not isolate cookies by port](https://www.rfc-editor.org/rfc/rfc6265.html#section-8.5). Each new Arivo tab has a separate API path. This prevents accidental cookie transmission to a neighboring service’s usual `/api/v1/` path. An app using a matching path could still receive the cookie. Sign-in also requires a separate tab token. For an untrusted app, use another hostname or browser profile. This matters even with two SSH tunnels to localhost.

1. In the editor, enable **Allow access by IP and port**, or select **Direct IP access** on the instance card. Changing the card setting restarts a running instance without rebuilding it. Existing connections may drop.
2. Enter a free external port of 1024 or higher. For systemd, the external and local ports must match. Arivo changes `HOST` from `127.0.0.1` to `0.0.0.0` while keeping `PORT`. If a service ignores `HOST` and listens on all interfaces in local mode, Arivo rejects the launch. Check its startup command.
3. Test access from the intended network. To disable public access, turn off **Direct IP access** and verify that the app still responds on its local port.

For Docker and Compose, changing the external port preserves the local address. For example, a container with `port=18080` and `bind=0` gets the following bindings.

| Access settings | Where the app responds |
| --- | --- |
| Local only, `publish=0` | `127.0.0.1:18080` |
| Public port 18080 matches the local port | One binding on `0.0.0.0:18080` also accepts requests through localhost |
| External port changed to 19001 | Both `127.0.0.1:18080` and `0.0.0.0:19001`. Port 18080 is closed on the network IP. |
| Direct access disabled | `127.0.0.1:18080` remains. Port 19001 is closed. |

The same principle applies to a local port set through `bind`. Direct publication through the API requires `publish` with the external port number and `direct_public: true`. To disable it, pass `publish: 0`.

**Firewall access.** For a running systemd service on a public IPv4 address, Arivo may offer to open the TCP port in UFW. Check the address and sources, then confirm or skip. Select **Check ports** to revisit this step. For Docker and Compose, open **Network → Ports** and [check bindings and rules](ports.md). Verify provider restrictions separately.

<a id="сайты-через-caddy-и-traefik"></a>

## Websites with Caddy and Traefik

Both engines support [panel and app domains](domains.md), aliases, Compose routes, WebSocket, streaming responses and [local .test names](domains.md#test-locally-without-public-dns). A website needs only an internal HTTP port. To add IP access, select **Publish port** and choose an external port different from the occupied local one. For example, `http://192.168.1.20:18080` can route to a service on port 8080.

The proxy serves this additional port over unencrypted HTTP. On both this port and HTTPS domains, both engines strip Arivo session cookies (`arivo_…`) from requests to apps and forward the apps’ own cookies.

**Network → Proxy** shows mode, status and installed version. **Check** refreshes the status. **Starts on first publication** is normal on a new node. Arivo downloads the chosen engine on demand and verifies its checksum. When no active managed routes remain, the service stops. Active Traefik TCP rules also count as routes.

Traefik reads rules from Arivo files without Docker socket access. Changing a domain, path or container IP usually requires no process restart. Adding or removing a listening port may restart Traefik. Internal components need local TCP ports 28731 and 28732. Keep them private.

<a id="домен-для-сторонней-службы"></a>

### Give a third-party service a domain

1. On the same server, open **Services → Service settings**. Choose **Resource access → Management** for the service or container. This permission also allows starting and stopping the service.
2. Select **Domains → Routes → External service**. Enter the fully qualified name, running service and internal HTTP port. Save the route and check HTTPS from a client device.

For systemd, the main service process itself must listen on `127.0.0.1` at the specified port. For a third-party Compose container, declare the port with `expose` or `EXPOSE`, for example `8090/tcp`. The container needs its own private IPv4 address and an isolated network. Public mappings of that port, privileged containers and `host` networking are unsupported. You cannot select an arbitrary URL, another server’s IP or a reserved service port.

Revoking management disables the route. After granting access, check and enable it manually. If an external tool recreated the container under the same name, verify it again and renew the grant.

<a id="сайты-и-tcp-на-одном-порту-443"></a>

### Share port 443 between websites and TCP

For Docker or Compose, choose an internal TCP port from a [local binding](ports.md). Arivo finds the current primary container address and forwards the connection there. The list excludes additional public ports and UDP. Among built-in templates, 3x-ui supports additional destinations. Select a TLS client port such as 9443. Port 2053 serves its web interface.

On a server with Traefik, open **Domains → Routes → TCP by SNI**. With Caddy the button offers to open proxy selection. Switching requires a separate action.

1. Keep a name such as `app.example.org` for the website. Give the separate service an exact name such as `stream.example.org`. It must differ from names used by the panel, websites, aliases or other enabled rules. Wildcards are unsupported.
2. Choose a running instance with its internal port or an authorized third-party service. For example, let it accept TLS on 9443. Keep 9443 closed externally and save the enabled route.
3. Connect the client to the server IP on TCP 443 and specify SNI `stream.example.org`. The connection address and name in the TLS handshake can differ. Check the client response and verify the ordinary website too.

Traefik passes the entire matching connection through. The destination service terminates TLS and handles certificates or client verification. Arivo issues no certificate for a name used only in this rule. The service logs the proxy as the source. Normal HTTPS routes serve other names. UDP 443 stays available for HTTP/3. Two destinations with identical SNI, address and port are indistinguishable.

The card shows **Enabled**, **Disabled** or **Target unavailable**. **Check** tests connectivity to the internal port. Use a real client to verify SNI and the protocol. Disabling a route frees its name for a website. Once reused, the name blocks reenabling the rule. Removing the rule preserves the service and its data.

<a id="смена-режима"></a>

## Switch modes

A remote node needs agent 0.3.0 or later with management allowed. Monitoring mode provides read-only settings. Change the panel’s own domain on the primary server.

1. Keep local sign-in or an SSH tunnel working. In **Network → Proxy**, check the node name and select a new mode. Review the current and target modes, addresses, local certificate details and any blockers in the plan.
2. Resolve listed conflicts. Disable TCP rules before moving from Traefik back to Caddy. They remain paused. When switching back, manually enable the ones you need. Arivo rechecks names and destinations. To switch to `none`, detach addresses and close proxied ports even on stopped instances. Before leaving `none`, disable **Direct IP access** on every instance, including stopped ones. Local bindings can stay.
3. Select **I understand the effects of switching** and press **Switch** once. Arivo tests the new engine on isolated ports, verifies current websites and backs up the settings. Port handover may briefly interrupt service and drop long-lived connections. The tab reconnects and displays the result automatically. No refresh is needed. Projects stay intact.
4. During the countdown, open the panel, site, alias and API in a new tab. Check certificates with your usual client. Select **Everything works, save** or **Restore previous mode**. Arivo blocks route changes, deployments and [UFW rule](ports.md) changes on this node during verification. Retry a rejected action after verification finishes.

Switching to `none` leaves existing container bindings unchanged. If an instance card shows **Internal Docker network**, choose **Bind to localhost**. Running apps need a restart for this change.

<a id="если-переход-не-удался"></a>

## If switching fails

- **The plan changed.** Refresh the page, verify the selected server and reopen the plan. Switching a running proxy requires at least 512 MiB of free space.
- **Ports are occupied.** Identify the owner under **Network → Ports → Listening**. Keep unrelated services running. For an external proxy, use [manual setup](domains.md#existing-proxy). While an address is marked external, Arivo will not move it to a different engine automatically.
- **The browser warns about the certificate.** Never enter a password or bypass the warning. Wait for switching to finish, then open the HTTPS domain in a new tab. If the warning persists, check the certificate name and issuer, A and AAAA records, port 443 and trust in the previous root for `.test`. For a site serving plain HTTP inside the container, the proxy provides the certificate. With SNI passthrough the service supplies it. The additional HTTP port by IP stays unencrypted.
- **Website check failed.** Check app availability. Preserve both engines’ storage. Keep active keys intact instead of restoring old copies over them.
- **Connection lost.** Without confirmation, the node starts rollback 150 seconds after application began. If it reboots earlier, recovery starts at boot. Return to the previous address and check **Network → Proxy → Last network change**.

If access is still unavailable, connect to the selected server over SSH or the provider console. Check services and recent messages.

```sh
sudo ss -ltnup
sudo journalctl -u 'arivo-network-*.service' -u arivo-caddy.service -u arivo-traefik.service -u arivo-bridge.service -n 80 --no-pager
```

If a network operation is incomplete and you need to **cancel** it, run `sudo systemctl start arivo-network-recover.service`. The same service restores previous rules for an incomplete UFW operation. Verify you are cancelling the intended change. Then check access again. Keep the pending operation directory and avoid running two proxies on the same ports.

[Lab checks](proxy-testing.md) · [Certificate migration and renewal test](proxy-acme.md)
