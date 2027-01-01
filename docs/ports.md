<a id="порты-сервера"></a>

# Server ports

<!-- arivo-languages -->
**English** · [Русский](ports.ru.md)
<!-- /arivo-languages -->

<a id="как-опубликовать-порт-контейнера"></a>

## Publish a container port

In **Projects → Deploy → Advanced → Resources and launch → Direct TCP and UDP ports**, enter a host port and the port inside the container. For an existing project, open launch settings. Bindings work in all three proxy modes. You can define separate TCP and UDP rules on the same number. Docker and the main Compose service support up to 16 bindings.

By default the port is reachable on `127.0.0.1`. **All IPv4** enables direct connections on the server’s addresses. Check addresses and protocols in the preview. Changes apply when you deploy the instance. Remove the binding and update the instance to close the port. Release rollback keeps the current list of direct ports.

Publishing sends traffic straight to the container. Caddy and Traefik provide no HTTPS or request filtering on this path. [Docker can bypass UFW rules](https://docs.docker.com/engine/network/packet-filtering-firewalls/#docker-and-ufw). Check actual reachability from the intended network. Prefer an HTTPS domain for a typical website.

In **No proxy** mode, changing the direct HTTP port of a running app may restart the instance immediately. A stopped app opens its port on the next launch. If service status or proxy mode changed after you opened the form, refresh the card and review consequences again. On older agents without this check, plan for a possible restart.

<a id="dns-для-домашней-сети-или-vpn"></a>

## DNS for a home network or VPN

Only the [AdGuard Home template](templates.md#adguard-home) can bind TCP and UDP 53 to one selected private IPv4 address. Regular HTTP publication and additional container ports still start at 1024. The wizard checks both protocols on the selected IP. For example, DNS on `127.0.0.53` can coexist with `10.70.0.1:53`. A listener on all addresses may occupy both. On conflict, check the owner in the port list or choose another private address. Keep system DNS running.

In **Network → Ports**, check the AdGuard Home address, clients and status. **Edit DNS rules** opens instance settings. Select an interface, enter up to 16 nonoverlapping addresses or subnets and confirm the binding again. Editing settings restarts the service. App rollback preserves the current client list.

CoreDNS passes allowed addresses and drops other traffic. The internal resolver has no direct public binding. If CoreDNS stops, clients get no responses. UFW rules and host DNS settings stay intact. Check cloud provider and firewall restrictions separately.

<a id="правила-ufw"></a>

## UFW rules

Select a server and open **Network → Ports**. Monitoring mode allows viewing and IP checks. Changes on a remote server require an agent with management enabled.

<a id="кто-принимает-подключения"></a>

## Identify listeners

On the **Listening** tab, search by port, IP or app. Each row represents a specific protocol, address and IP family. Different TCP and UDP services can use the same number simultaneously.

- **Server only** means the service binds to a local address. A UFW allow rule alone cannot make it public.
- **Docker** shows the published host port and destination container port. A process and a port mapping can both describe the same port. Docker may forward traffic around incoming UFW rules.
- **UFW rules** also lists ports with no current listener. Rules appear in their actual order. The first matching rule takes priority. If none matches, the default policy applies.

**Check IP address** calculates which inbound UFW rule matches a given client IP, port and protocol. For rules bound to a specific server address, include that address too. Additional restrictions can make the result uncertain. The panel sends no packets to the entered addresses. Test internet reachability with a new connection from the intended network. NAT, routing, other filters and the provider firewall also affect the result.

<a id="как-изменить-доступ"></a>

## Change access

1. For a new rule choose **Open port** or **Close port**. Enter a number from 1 to 65535 or a range such as `8000-8010`. Select one protocol for a range. A single port can use both TCP and UDP.
2. Select all addresses, one IP or a network, for example 192.0.2.7 or 192.0.2.0/24. A new all-addresses rule goes first in every enabled IP family. To restrict an open port, edit the existing allow rule in **UFW rules**. Adding an allow rule for one IP leaves the previous rule in effect for others.
3. Review the old and new settings, overlaps and affected services. Pay particular attention to SSH, the panel address, agent connectivity, sites and certificate renewal. If correct, acknowledge the warning and select **Apply temporarily**.
4. Keep your current session open and test a **new** connection. Established sessions can keep working after new connections are blocked. Select **Connection works, save rules** or **Restore previous rules**. You can refresh the page.

<a id="если-связь-прервалась"></a>

## If the connection drops

The server starts a timer before applying the change. After **150 seconds** without confirmation, it starts rollback even if the tab closed or the agent disconnected from the panel. If the server reboots before confirmation, recovery starts at boot. The service retries if UFW is temporarily unavailable.

Arivo allows saving only after every step completes, UFW is active and current rules match the verified result. If someone changes rules before the first step, the operation stops and preserves their changes.

Avoid editing UFW in other programs during verification. Rollback undoes Arivo’s change and preserves independent manual rules. If another administrator changes the same entry and Arivo cannot separate the edits, recovery stops. The same applies if the original backup is damaged. Check UFW on the server. New network changes remain blocked until recovery finishes.

After recovery, open **Network → Ports** and verify the outcome. The server records rollback with its original timestamp. The journal attributes the event to the system, including after an agent reconnects.

<a id="что-сохранится"></a>

## What persists

You can edit or delete inbound TCP and UDP rules, including manual entries. Editing preserves order, IP family, destination address, interface, logging and the owner’s comment. Edit IPv4 and IPv6 separately. Removing an allow rule passes control to the next matching rule. To explicitly block incoming traffic, choose **Deny**. The service itself keeps running.

Arivo leaves disabled UFW off and preserves the default policy. Missing UFW, read errors, forwarding, outbound rules and ambiguous compound rules allow viewing only. If a UFW trial run affects unrelated entries, the panel rejects the change.

Rules you create manually here stay after Arivo removal. If you edit a rule added automatically by the installer or a route, the panel excludes it from automatic cleanup and warns you. On cancellation, Arivo restores the removed ownership marker unless a new one already exists.

Read the [UFW guide](https://manpages.ubuntu.com/manpages/noble/man8/ufw.8.html) and [Docker documentation](https://docs.docker.com/engine/network/packet-filtering-firewalls/#docker-and-ufw) for rule order and port publication.
