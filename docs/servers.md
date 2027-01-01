<a id="серверы-и-агенты"></a>

# Servers and agents

<!-- arivo-languages -->
**English** · [Русский](servers.ru.md)
<!-- /arivo-languages -->

The top of the sidebar identifies the selected server. **Overview** shows its metrics and projects. **Servers** lets you manage your entire infrastructure. With one connected server, its card fills the row. When you switch servers, the panel keeps the current section open when safe. Check the instance name before working on a different one.

![Server card showing available actions and the agent listener status](servers.png)

*Russian interface in 0.18.0-rc.2.*

| Task | Action on the card |
| --- | --- |
| Create a system account | [Linux users or Linux groups](accounts.md#linux-users) |
| Check SSH or grant access | [SSH access](ssh.md) |
| Install a utility or update packages | [Components or Updates](system-updates.md) |
| Check a service, SMART or free space | [Services or Disks and cleanup](services-storage.md) |
| Save data and verify recovery | [Backups](backups.md) |

**Server permissions** lists the capabilities the administrator granted to the executor. Each action also depends on your rights, server state and OS restrictions. [Check these settings](server-permissions.md).

<a id="ещё-один-сервер"></a>

## Add another server

Open **Servers → Add server** first. For a prerelease, use the command with the exact version in the invitation. If you installed Arivo from your own mirror, get the signed package of the same release from that mirror.

For a stable release, use the standard command on the additional server.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- agent
```

Run the connection command from the dialog on that server, paste the invitation when prompted and verify the fingerprint. For monitoring only, the command looks like this.

```sh
sudo arivo join
```

The agent initiates a gRPC connection to the panel with mutual certificate authentication. Both ends must permit app management and updates separately. Management allows access to the agent’s system-wide journal. Monitoring mode provides individual service logs. Assign panel users [roles and access to servers, projects and actions](automation.md). Disk measurements, selective cleanup and systemd settings require agent 0.10.0 or later.

For deployments, enable **Allow project management** in the invitation and run `sudo arivo join --control`. If you also allowed remote agent updates, use `sudo arivo join --control --updates`. The single-use invitation expires in 10 minutes. The agent needs access to the main panel address and its agent port (TCP 8732 by default). Without a tunnel, `localhost` refers to the second machine itself. For container projects, check that every target has Docker and Compose.

<a id="первый-обзор-уже-работающего-узла"></a>

### First look at a running node

Start with monitoring. Copy installation commands separately and enter the one-time invitation at the agent prompt. Reopening the form issues no second code. Creating an invitation takes an explicit request. Wait for the first successful exchange.

In **Servers**, open the machine card. **Show containers** opens the full list. **Compose**, **Standalone** and **Linux services** open filtered lists for this server. If a container has Compose labels but its engine is unknown, check the full list. The summary uses the latest snapshot and shows the first six known Docker port mappings with their consumers. Each container card shows its details and ports. Viewing this information leaves packages, ports and running apps unchanged.

With partial results, counts cover only the objects found. If Docker is unavailable, check Linux services separately. Older agents may lack the summary. Open **Services** instead. If disconnected, check the last exchange time if available and select **Check connection**. Before doing more than viewing, verify your rights and server permissions.

<a id="если-агент-не-подключается"></a>

### If the agent cannot connect

For a direct connection, check the incoming TCP port **on the panel server**. The invitation includes the actual port. “Accepting connections” confirms only that the listener is running. Issuing an invitation leaves UFW rules unchanged.

1. In the panel, open **Network → Ports → Check IP address**. Enter the agent server’s outgoing IP, TCP and the port from the invitation. For source restrictions, use the address after NAT.
2. On a TCP timeout, also check the provider firewall and the route. A timeout alone cannot identify where the connection failed. For a local connection, check the tunnel address and port. You can keep this port private.
3. For a DNS error, check the panel hostname. For a TLS error, check the fingerprint, clocks on both servers and the agent port. After fixing connectivity, repeat `sudo arivo join` with a valid invitation. You can reuse the installed agent. If registration may have succeeded, check the server list in the panel first.

<a id="когда-отключать-приём-агентов"></a>

## When to disable agent connections

**Servers → Agent connections** shows the actual port, number of active connections and unused invitations. If you use only the local panel with the listener off, no action is needed.

**Stop accepting agent connections** closes Arivo’s listener on the panel. Every remote agent disconnects. Metrics stop arriving and panel commands can no longer reach remote machines. Running apps continue. Unused invitations become invalid. External firewall settings and panel sign-in remain unchanged.

To resume listening, create an invitation with the previous address and port. Previously connected agents with valid credentials can reconnect. To permanently disconnect just one server, revoke its access on its card. The revoked agent needs a new invitation to rejoin.

Before disabling connections, Arivo rechecks connected agents and invitations. If the list changed, refresh it and review the consequences again. Revoking a specific agent pauses its associated external checks and rules. Verify their targets before reenabling them.

<a id="мониторинг-нескольких-серверов"></a>

## Monitor multiple servers

**Servers → All servers** shows overall CPU load weighted by core count, memory use, disk and network rates. Totals use available readings from the last minute. Open individual machines below the summary. Configure channels once on the central panel. Then select a server in the sidebar and open **Alerts**. Set thresholds, deployment event recipients and daily summary time separately for each machine. Agents need no bot token.

**No recent metrics** means the panel has received no readings recently. If the agent is connected and the project list refreshes, management remains available. When you see **Disconnected**, check the connection on the server card before repeating a command.

<a id="деплой-сразу-на-несколько-серверов"></a>

## Deploy to multiple servers

1. Update the panel and agents to 0.2.0 or later. Open **Projects → Deploy**. Change the **Deployment server** without losing the draft.
2. Expand **Add servers** and select additional machines. A group launch supports up to 16 servers. All copies receive the same settings and variables. Place any local source file in `/srv/arivo/sources` on every machine.
3. Review the servers, domains and published ports. For Git, the plan shows the shared commit. Different commits across nodes or an occupied instance name stop the group check before launch. If no agent reports a revision, update the agents. Confirmation lasts 10 minutes.
4. After confirmation, each server runs its own task. Open **Projects → Placements** for results. Reloading the tab never resubmits a task. After a definitive rejection, retry only on failed machines. For a settings placement marked **Needs reconciliation**, wait for the agent to reconnect and select **Check result**. The panel checks the agent receipt and running release without launching again. If the agent is older than 0.17 or the receipt is unavailable, verify the instance manually. You cannot stop the source through this placement until the result is confirmed. Recent placements stay in panel memory until restart. Each server’s events retain permanent history.

<a id="перенос-инстанса"></a>

## Move an instance

Select **Move or copy** on the instance card. Compatible Compose and template apps support [data transfers](migration.md) between two servers. Arivo checks versions, space, addresses and sample throughput. After confirmation it transfers settings, variables and named volumes. An isolated restore precedes the production launch. The source remains available. Switch domains, external webhooks and port mappings manually.

A successful move with data leaves the source stopped. An independent copy of a running service requires separate permission for two active instances. Choose a move for bots and queue consumers.

**Settings only** keeps the original workflow. Select one server for a move or several for independent copies. Prepare data, files and connections beforehand. Variable values go to the selected servers without returning to the browser. For Git, Arivo verifies the source revision matches. For mutable image tags, verify the desired build on each server. The source instance stays active. **Stop source instance** becomes available separately for a single target after the new launch is verified.

For a systemd service, the panel compares the loaded startup command with the release on the new server before stopping the source. Background services also require this check. If the target agent or executor lacks support, update them or choose an independent copy.

When an external proxy serves the domains, the panel owner opens each listed address and verifies the request in the **new** server’s log. Then acknowledge the traffic switch and select **Check and stop** within three minutes. If addresses or the version change or time expires, restart verification. API and MCP cannot confirm external traffic on the owner’s behalf.

[← All guides](README.md) · [Home](../README.md)
