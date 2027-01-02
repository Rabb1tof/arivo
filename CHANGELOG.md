# Arivo release history

<!-- arivo-notes-v1 en -->

**English** · [Русский](CHANGELOG.ru.md) · [Deutsch](CHANGELOG.de.md)

<a id="история-версий-arivo"></a>

## v0.20.0-rc.3

- The SSH page compares the listening port, OpenSSH settings and Fail2ban rule. Correct the protection port on its own or opt in during an SSH port change. A new sign-in must confirm the trial within 3 minutes. Keep recovery access and check external firewall rules.
- Arivo recognizes a single dual-stack override for ssh.socket and mixed-case OpenSSH settings. Unknown rules stay read-only. Updating Arivo alone does not change SSH or Fail2ban.
- Notifications identify the server, event and next step. SSH alerts include the sign-in method when known. Set a message language and time zone per destination without changing the schedule. Previously queued messages keep their wording.
- Traefik Dashboard opens on a separate page with your Arivo session. A dedicated domain on the panel server returns you to the Dashboard after sign-in. Access stays read-only and requires proxy access on that server.
- The browser remembers your display language on the sign-in page and across tabs. Changing it keeps open forms intact and leaves notification preferences alone.
- Short-lived systemd services no longer trigger repeated scans of all unit files and Docker containers. Arivo keeps checking for changes and refreshes the full inventory periodically.
- Prerelease for testing. Back up the configuration, database and app data. Update the panel first, then agents and executors. Finish any pending SSH recovery before changing versions. The rollback limits from 0.20.0-rc.1 still apply.

## v0.20.0-rc.2

- Arivo now reads recent SSH events without scanning historical service names on every poll. This reduces recurring CPU spikes on servers with large journals.
- The panel queues simultaneous requests for interface files and lets you retry stalled pages without pressing F5. Reconnecting does not repeat changes.
- Overview groups server tools, keys and updates under Quick actions. The project header keeps the instance selector beside the project and aligns the service buttons.
- Change your display language in the sidebar. The sign-in and setup pages use a compact selector. Each notification destination keeps its own language.
- Update alerts show the target and versions when known, explain what changed and point to the review screen. Official Arivo releases can include verified highlights and a link. Messages already queued keep their original wording.
- Prerelease for testing. Back up the configuration, panel database and app data. Update the panel first, then the agents and executors. The SSH improvement takes effect on each updated server. The rollback restrictions for 0.20.0-rc.1 still apply.

## v0.20.0-rc.1

- Prerelease for testing. Back up the panel configuration, database and app data. Update the panel first, then agents and executors. Manual rollback to a version that cannot read saved template image tags is blocked while a current or previous app release uses one.
- On supported templates, choose an image tag for each instance. New installs suggest latest where compatible. A check can offer a newer version or a changed image behind the same tag. Review and confirm the exact images before switching. Scheduled checks install nothing.
- Linked app images update together. Unrelated services keep their images during an image-only update. Changing the tag without changing images requires no restart. An app rollback restores the previous image selection. If the app changed stored data, you may also need a verified backup.
- New Immich installations keep PostgreSQL 19 data on the named volume. Before replacing an older container, check the actual data mount and test a database restore. Arivo also checks version records when reusing saved database volumes. Earlier Arivo versions cannot read these records.
- In Network → Proxy, review and edit Traefik routes for one server. Choose an HTTP path, SNI passthrough or a separate TCP or UDP port. The owner can authorize one external service port without service control. This requires network and route-targets on the server.
- For an external or template installation of 3x-ui, select an Arivo website for the same domain on TCP 443. Enter the private HTTPS target shown by Arivo in 3x-ui. Manage VLESS REALITY and its users in 3x-ui.
- Traefik Dashboard is off by default. When enabled, it uses your Arivo session and proxy read access. An optional domain on the panel server redirects to the verified panel address. Before reverting to 0.19, remove editor rules, revoke routing grants, turn off Dashboard and review local permissions.

## v0.19.0-rc.1

- Prerelease for testing. Back up the panel configuration and database independently. Update the panel first, then agents and executors. Check each server with sudo arivo settings --show. Manual rollback keeps current permissions and SSH settings. It is blocked if Arivo cannot verify that the previous build can read them.
- New panels default to basic. Owners can install, start, stop, restart, update and roll back apps, read app logs, set up manual backups and use Git, registries and monitoring. New agents default to observation. Upgrades and reinstalls keep permissions. Unavailable actions explain why and what to do next.
- Choose English, Russian or German for your account and separately for each notification channel. New accounts start in English. Retried deliveries keep their original language. English and Russian guides link to each other on the same topic.
- Owners with ssh-admin permission can change the SSH port and sign-in methods over HTTPS on supported servers. Keep your session and the old port open. Check the firewall and recovery console first. Open a separate SSH connection as the selected administrator and confirm within 3 minutes or the server will undo the change.
- Under the bell, enable SSH alerts on each server you want to monitor. Select every successful sign-in to see repeated logins from the same IP. External recipients will also see usernames when available. SSH protection warns if the Fail2ban port differs from the SSH listener.
- Inspect Docker containers, port mappings and mounts. Compare logs from multiple containers and match events to operations. Review service load, startup behavior and missing monitoring data. Launch diagnostics identify configuration, Git, registry and DNS issues.
- Owners can link a reviewed external Compose project with compose-link permission. Linking and unlinking leave containers and data unchanged. Review source files, storage and backups before considering a separate deployment.

## v0.18.1-rc.2

- Prerelease for test installations. Keep an independent backup of the panel configuration and database. Update the panel first, then the agents and executors. The local permission format has changed. The built-in manual rollback to 0.18.1-rc.1 is unavailable.
- Completing dpkg configuration for all unpacked packages requires both packages and dpkg-recovery permissions and separate confirmation by the owner. The new permission stays off on upgrade. Check each node with sudo arivo settings --show.
- Arivo saves the package maintenance window, its status and the log entry together. If a write fails after a command was accepted, the panel shows the result and a warning. If the reboot response is lost, check the server before retrying.
- Traefik can reopen the access log without restarting. Arivo frees space occupied by entries it has read and warns of gaps if recent entries are lost. Cleanup lets you continue through long lists of Docker images.
- If one restic snapshot has damaged metadata, you can still use healthy backups. Retention pruning pauses until reconciliation finishes. The selected archive determines whether you can keep a test instance.
- Arivo checks actual container bindings when you change a port. Migration checks server compatibility, images and the systemd service start command. If recovery after reinstallation is interrupted, run sudo arivo update status and check the result.
- Fixed agent invitations, retries of approved job changes and read receipts across tabs. After a restart the panel resumes notifications for each recipient. Scheduled checks take server load into account.

## v0.18.1-rc.1

- Prerelease with fixes for 0.18.0-rc.2. Back up the panel configuration and database independently before upgrading. Update the panel first, then the agents and executors. The backup index format has changed. Manual rollback to 0.18.0-rc.2 is blocked.
- An incomplete restic index protects previous backups from automatic deletion. If a snapshot was created but verification did not finish, reconcile and verify the same snapshot without copying the data again.
- Maintenance → Updates → System packages shows the result of a partial APT update. For unconfigured packages, the owner can review the plan and separately confirm completion of dpkg configuration. System services may restart.
- Agent setup shows the required port and UFW tips. A full SSH log retains the latest sign-ins. Alerts account for groups of completed attempts with an unknown username.
- Setting Docker and Compose log limits preserves the restart policy. Fixed image selection for related services, checks for occupied ports, domain replacement and migration of background apps.
- Cleanup identifies partial lists and lets you continue browsing. Fixed overlapping schedules, disk usage threshold checks and notification delivery. If a node update response is lost, the panel checks the previous attempt.
- The access log uses the actual route. If the panel warns about the old Traefik format, schedule a time to turn collection off and back on. The proxy may restart briefly.

## v0.18.0-rc.2

- Cumulative prerelease. Keep an independent backup of the panel configuration and database. Update the panel first, then the agents. A data format change prevents manual rollback to rc.1.
- After upgrading, open existing backup jobs. Verify the instance, destination and downtime. Save to restart a schedule that was previously active. For paused jobs, also select Resume. A new installation with the same name does not inherit approval to stop. If verification fails, the last verified backup is retained.
- Maintenance → Disks and cleanup includes the system journal, rotated logs, APT cache and app folders. Review the list before saving. For new sources on upgraded servers, enable host-cleanup locally with sudo arivo settings. Existing automatic cleanup leaves new sources alone.
- For automatic deletion the owner can compare old and new retention times, folders and schedules. Changing rules invalidates the previously approved list. Old app versions keep working folders that contain extra files.
- The container card shows Docker and Compose log limits. Changes take effect during a confirmed deployment. Revised startup for services with long names, image selection and background job checks during migration.
- Linux user cards now offer Add SSH key. After preparing the first key, you grant access in a separate step. The connection command uses the IP and port. The web terminal explains what you still need to sign in. SSH notifications refresh more frequently.
- The log groups similar requests into expandable rows. Client recognition and saving the User-Agent string are separate options. You can hide internal executor messages.
- Click the backdrop to close dialogs. Fixed TCP button placement, permission refresh without reloading the tab, checks for unfinished actions and notification delivery after a gap.
- The first deployment from Git uses the reviewed commit. After stopping Compose for a backup, Arivo checks routes to running containers. You can verify an existing backup again without creating a new snapshot.

## v0.18.0-rc.1

- A single cumulative prerelease on top of 0.17.0. Update the panel first, then the agents. Advanced SSH settings are off after the upgrade. On the relevant server, run sudo arivo settings and select the permissions you need.
- The server selector is now at the top of the menu. From Servers, go straight to Linux users and groups, SSH keys, services and components. Review whether the panel accepts agent connections and what happens if you disable them before confirming.
- You can also update the panel from About. On desktop, notifications open on the right. Panorama uses the original image without an intermediate resize.
- SSH now supports named keys with expiry and IP restrictions, key generation on the recipient’s device, profile keys, one-time invitations and a review of assignments across multiple servers.
- Password sign-in and the Linux password have separate settings. Confirm changes to supported OpenSSH settings with a new sign-in within three minutes. Otherwise the server restores the previous settings automatically.
- The second factor, Fail2ban protection, notifications and web terminal each have their own settings. The web terminal requires HTTPS and password sign-in for a regular user created through Arivo. You can still use a key in your own SSH client.
- Check existing backups and reconfirm schedules missing destination or downtime details. Archives are retained. Manual rollback of the panel requires a verified pair of program and data snapshot.
- Fixed stale confirmations in the editor and during copying. Before stopping a migration source, Arivo checks publication on the new node. Reconcile unfinished operations before cleanup.
- Skipping an update applies to a specific image and service. The panel flags incomplete container data. Checks pause for disconnected nodes.

## v0.17.0-rc.1

- This cumulative prerelease includes personal templates, launch profiles and network apps from stages 0.15 and 0.16. There are no separate installation releases for those stages.
- On first installation, choose Allow all, manual management, the app profile or individual permissions. An optional bundle includes Docker, Compose, Buildx, Git, an SSH client, restic and smartmontools.
- After upgrading, run sudo arivo settings on each node to review permissions. New features default to off. To access Outline and Headscale clients on an upgraded node, enable clients.
- A new API or MCP key defaults to 90 days. When launch settings change, the owner sees commands, volumes and addresses before confirmation. Automatic deployment checks the current branch and previously approved settings.
- Update the version and change the launch mode in two separate steps. Manual rollback to a compatible binary preserves current accounts, permissions and jobs. The emergency panel snapshot is stored separately from restic data.
- Arivo checks the selected files before cleanup. It keeps the last verified backup until the next one passes verification. If the migration result is uncertain, the destination volumes stay in place.
- Approval to retry an update is tied to one step and server. Checks distinguish source dates, tag contents, compatible versions and major versions.
- Editing a paused job keeps it paused. After a connection failure, the panel checks the placement result with the agent. If removal is interrupted, review what remains and explicitly choose the next action.
- Counting unread notifications and repeating metric history queries are faster. Running services and disks use data confirmed by the server itself.
- The Outline and Headscale cards now have a Clients button. Issue and revoke Outline keys. In Headscale, create users, issue and revoke 10-minute invitations and disconnect individual devices.
- Only the owner sees a new key, once. If the response is lost, the panel suggests checking the client list. The secret stays out of the log and the reply to the requesting agent.
- A separate permission scope controls client management over the API and MCP. The owner reviews the server, recipient and consequences before confirming changes.

<a id="сетевые-шаблоны"></a>

### Network templates

- The catalog now has 24 apps. Added Headscale with an HTTPS check and AdGuard Home with separate settings for allowed DNS clients.
- Choose a private IPv4 address for DNS. Arivo checks port 53 over TCP and UDP, overlapping networks and conflicts with other services. System DNS and UFW rules remain unchanged unless you change them yourself.
- Built-in network templates verify the exact image. The interface and allowed networks stay tied to the selected server and are excluded from personal templates.
- The catalog ships in two signed variants. The panel verifies release compatibility and the signature. Earlier versions retain the 22-app catalog.

<a id="личные-шаблоны-и-профили-запуска"></a>

### Personal templates and launch profiles

- Open an instance card and choose Save as template. Under Templates → Mine, review the contents and create an independent instance. Enter secrets, addresses and access details again.
- The From Git wizard suggests commands and launch settings based on project files. It supports Python and FastAPI, Node.js, .NET, static sites and background workers.
- The wizard checks tools for the chosen profile and offers to install available packages through the panel. For a standard static site, Arivo prepares Caddy if needed without switching proxies.
- For a Telegram or Discord bot, choose polling to avoid publishing a port. If you choose a webhook, the panel asks you to check the incoming address.
- The API and MCP can grant separate access to personal templates and list supported profiles. Automatic detection runs no repository code.

## v0.14.0-rc.1

- The instance card offers migration with data or copying settings alone. For compatible Compose projects, you can transfer named volumes between two servers.
- If restic is missing, install it from the migration form or Backups. The selected servers and settings are kept during installation.
- Before starting, review space and version requirements, estimated time, and addresses and keys to check separately. Transfers use secure agent connections.
- Arivo checks the copy and app startup before switching addresses. Running both instances at once requires confirmation. Removing the source is always a separate action.
- The API and MCP require access to both servers and separate approval by the owner before starting.

## v0.13.0-rc.1

- All servers now includes provisioning profiles. Compare a selected node with a profile, select changes or save a local exception.
- In Jobs, create an event-based rule, test it in dry-run mode and limit how often it can run. Triggers include service status, disk usage and new updates.
- The maintenance plan shows server order, space and backup checks, selected updates and possible downtime. Execution pauses if a problem occurs. Rebooting requires a separate decision.
- Profiles, rules and plans have separate API and MCP permissions. Arivo rechecks the author’s permissions, including group access, before taking action.
- Template checks respect catalog version order. Republishing an old build no longer hides a newer catalog.

## v0.12.1-rc.1

- Go to Settings → Access → Users and roles to create Arivo groups, invite colleagues and adjust access. The effective permissions check shows which assignment authorizes a selected action.
- Revoking permissions invalidates previous sessions and pending approvals. Before removal the panel shows who will be affected. The primary owner is protected.
- Users and SSH on the selected server now has a section for local Linux users and groups. Create entries and change group membership. Removing an entry preserves home directories and files.
- System accounts and users created outside the panel are read-only. Management via API and MCP requires separate Linux permissions, a plan review and the owner’s decision.

## v0.12.0-rc.1

- Open Map in server management or Connections for a specific service. The map shows consumers, ports, domains, dependencies and volumes. Manual connections are marked separately.
- Before stopping an instance or service, check what depends on it. The same information is available as a list on phones.
- Users and SSH shows system accounts, sessions, available history and key fingerprints. On a prepared server you can grant and revoke temporary access. When a key expires, OpenSSH blocks new sign-ins with that key even if the panel is offline. Existing sessions stay open.
- The map and SSH have separate API and MCP permission scopes. Granting or revoking temporary access requires the owner’s confirmation.

## v0.11.2-rc.1

- Select up to eight packages on the Git project’s dependencies page and review changes before creating a branch. Supported inputs include exact versions in requirements.txt and direct npm dependencies with a compatible package-lock.json.
- Writing requires a separate short-lived token. The deployment key keeps its existing permissions. Branch creation requires the owner’s approval and does not trigger an Arivo deployment.
- From the result, open a PR or MR and inspect the prepared commit for the update. Checking the app and launching it are separate actions.
- The API and MCP use separate operations to prepare a branch and install a finished build. Write credentials stay out of the queue and log.
- Before updating, the panel checks whether agents can access the selected prerelease. For an incompatible node, it tells you whether to change channels or update the agent with the installer.
- Members and API keys receive the results of instance operations without launch commands, variables or saved connections.

## v0.11.1-rc.1

- The deployment wizard and instance card check for Git, the SSH client and Docker components. Review the plan and install missing packages from a trusted source without closing the form.
- Advanced disk settings now let you install smartmontools and repeat the SMART check. The panel explains when the server does not report disk readings.
- Under Build dependencies, select a prepared commit or image. Compare the previous and new versions before deployment. If the source changes after review, review it again.
- An updated project pins the image to the verified manifest. An outdated dependency report does not carry over to the new build.

## v0.11.0-rc.1

- Choose prereleases under Maintenance → Updates → Panel and agents. Cards, warnings and the queue identify preview versions. Switching channels and daily checks do not install packages.
- The installer preserves the original channel. Updates verify the source, signature, platform and exact version. Installing a prerelease requires separate consent. Older versions are excluded from offers.
- The channel is available through the API and MCP. Read-only keys cannot change it or install updates.
- System packages shows repository download progress and check results. The panel indicates when a source is unavailable or the package manager is busy.
- Fixed the query for Ubuntu advisories. Stopped instances are shown separately from failed checks.
- The access log shows the source, destination and known reason for a denial. You can enable recognition of bot and program names from the User-Agent.
- Create an SSH key for a single repository in the deployment wizard and check access. A GitHub.com connection with a repository picker supports multiple private projects.
- Desktop notifications open next to the bell. The feed abbreviates long IDs. Select an entry to see details.

## v0.10.0-rc.1

- The systemd service card separates current state from startup behavior. It shows the last exit, timers, ports and dependencies. For permitted services, preview and change startup settings and limits.
- Disks and cleanup shows partition and inode usage, Docker volumes, app files and logs, with history and scheduled forecasts. Select individual items and confirm cleanup.
- Advanced mode shows SMART readings when available and lets you mount administrator-prepared ext4 partitions read-only. Separate API and MCP permissions cover the new operations.
- The catalog check retries reads after transient network errors and shows where a download stopped. Signature checks and separate confirmation before applying the catalog remain in place.

## v0.9.0-rc.1

- The new Security filter in the update center distinguishes vendor fixes, CI report findings, support deadlines and cases with insufficient information.
- In the instance card, inspect dependencies from lockfiles and upload an SBOM for the selected build. Open PRs and MRs are available through the configured Git connection.
- After a brief registry outage, Arivo retries the Docker image download within the original timeout. The panel distinguishes access, tag, certificate and download limit errors.
- The event log now has filters, parameter changes and a link from a selected time on a chart.
- Under Overview → Availability, configure HTTP, TLS, DNS and TCP checks from another connected server. Observer failures are identified separately.
- App diagnostics show process, port, route and resource status. Background services do not require a website check.

## v0.8.0-rc.1

- Under Services → Components, install a system package from the allowed list. The plan shows versions, dependencies, source and space requirements.
- Maintenance → Updates includes APT and DNF updates, security fixes and maintenance windows. Rebooting requires a separate decision. Once the server returns, check the running kernel.
- Apps update one at a time in the specified order. Each installation is checked. An error pauses the queue. Resuming skips completed steps.
- Keys and members now have separate permission scopes for system packages, reboots and batch updates.

## v0.7.0-rc.1

- Review and accept a signed catalog under Projects → Templates. This requires neither a panel update nor a restart of installed apps.
- Arivo checks changes to images and related services before publishing a catalog. You can upload a signed file manually or use a scheduled job.
- Maintenance includes protected app backups and test restores. The instance card shows the backup date and the date of successful verification.
- Before updating an app from a template, Arivo shows changes and checks settings, resources and the data backup.

## v0.6.0-rc.1

- Services → Components shows details of OS packages, Docker tools, services and apps. The latest snapshot remains available while the server is disconnected.
- Maintenance → Updates brings together component versions from multiple servers. Configure scheduled checks and notifications separately from installation.
- Under Maintenance → Jobs, choose a time zone, preview schedules and view run history. Simple schedules and cron use the same scheduler.
- Under Log → Requests, enable HTTP event collection for the panel, Caddy and Traefik. Collection is off by default. Storing full IP addresses requires a separate setting.

## v0.5.0-rc.1

- In Settings, invite users, restrict access to a server, project or single instance and revoke active sessions. The primary owner account is retained.
- In Integrations, issue API keys with selected scopes, operations and approval requirements. The OpenAPI description and MCP tools use the same permission checks.
- The bell in the header shows notifications and plans awaiting a decision. Reading a message does not approve the operation.
- Navigation now has eight sections. Open domains under Network, updates under Maintenance and delivery history under Log. Existing links still work.

## v0.4.0-rc.1

- Under Projects → Deploy, choose an image, Compose, a Linux program, Git or a template. For a file on a VPS, review the server, root directory and final path. Paste a Compose file using prebuilt images or upload it from your device.
- For a private repository, add a token or SSH key in the wizard. Grant access for one deployment or save it for the project. To reuse access on the server, go to Integrations → Git and registries.
- Private registries use separate credentials. Check the image manifest, architecture and version before deployment. This check downloads no layers.
- To use the new features on a remote server, update its agent to this version. Use the link for this specific prerelease to install it. The stable channel stays unchanged.

## v0.3.3

- Start, stop, restart and rollback show job progress and update status without F5. If the proxy closes the connection during a port change, the panel checks the result by job ID. You do not need to send the command again.
- You can remove an individual Arivo instance from Projects or the managed service card, including prod or the last instance in a project. Choose whether to keep or delete persistent data. For removal on another server, its agent must run 0.3.3 or later.
- Use Detach next to an app address to return the name to the available domain list. If the assignment has changed, Arivo asks you to review it again. DNS stays with the provider.
- When you remove the last Git instance, Arivo disables the project webhook and clears its queue. A new app with the same name will not receive old jobs.

## v0.3.2

- When you switch between Caddy and Traefik through the panel’s own domain, the tab reconnects and shows the result without F5. Check addresses and confirm the switch within 150 seconds. Without confirmation, the server restores the previous mode.
- Traefik loads prepared certificates immediately at startup. Fixed brief exposure of the internal certificate when switching proxies. Individual services using TLS passthrough via SNI still use their own certificates.
- In Services, select CPU, memory, read or write to see the busiest services and containers. Select a second time to reverse the sort order and a third time to restore the original order. The list refreshes with the metrics.
- Before restoring, Arivo saves an emergency backup and verifies that the panel service and container have stopped. If it cannot confirm the stop, files stay in place. Update status shows the cause of the failure.
- The panel identifies update attempts by operation ID even when server clocks differ. It remains compatible with 0.3.1 agents.
- Signing back in or following browser history no longer opens an instance with the same name on another server. When you return to the tab, Arivo refreshes deployment status and resumes monitoring. Background refresh waits for the dialog to close.
- The panel warns of stale data after 35 seconds without new measurements. Average traffic speed accounts for observation time. Reports show how much of the period was measured.

## v0.3.1

- Projects → Templates now offers 22 apps. Before launching, check server compatibility, prepare passwords and see which ports will open. To install on another server, update its agent to 0.3.1.
- Add up to 16 direct TCP and UDP bindings for Docker and the main Compose service. They default to access from the server itself. Enable publication by IP separately.
- The Telegram proxy provides a link and QR code. Set up Outline Manager access through SSH. For 3x-ui, choose an internal TCP port and pass TLS through Traefik using the SNI name.
- When you switch servers, the panel immediately hides actions for the previous node. The confirmation dialog identifies the server that will run the command.
- After an update, the panel checks service status before first showing projects. After a write failure, Arivo reconciles instances with server data. Rolling an app back preserves current domains and port publication settings.
- Accepted Git webhooks are stored until deployment starts. Repeated delivery of the same event creates only one job. Deployments to a group of servers use the same commit on every server.
- Fixed missed notifications in long queues, recovery of metric history and the display of long-running deployments.
- After a service restart, Arivo waits up to three seconds if a background update blocks saving or removing a route. Fixed Compose tag conflicts and build cleanup. Proxy settings show differences from the version used for new installations.

## v0.3.0

- During installation or under Network → Proxy, choose Caddy, Traefik or no proxy. Each server stores this choice separately. Existing installations keep their mode.
- Without a proxy, apps are available on the server’s localhost. Enable direct IP access separately. You can still access the panel through an SSH tunnel and optionally allow unencrypted HTTP on one IP address.
- Caddy and Traefik automatically request website certificates. During a switch, Arivo retains valid certificates and checks route availability.
- Traefik lets websites and individual TCP services share port 443. Specify a separate SNI name for TLS passthrough without decryption.
- The Ports tab shows which app accepts connections and which UFW rules apply. Preview and confirm changes. Without confirmation, the server restores the previous settings.
- Assign domains to selected services and external containers with management permission. Revoking the permission disables the routes.
- Field help is available on hover, keyboard focus and touch. Warnings remain visible before access changes.
- Each tab uses a separate cookie path. Ordinary requests to an app API on a neighboring port no longer send the panel cookie.

## v0.2.1

- On a VPS with UFW active, the installer lists the ports needed for HTTPS and asks for permission separately. If certificate issuance fails, retry installation without removing the panel.
- When connecting domains or publishing apps, you can allow missing ports in UFW. The panel checks the domain response and lets you retry HTTPS setup.
- Confirming a domain keeps public IP sign-in enabled if it was already on. Under Settings → Addresses, turn it off independently of the domains.
- Behind managed Caddy, the event log shows the client address. Arivo checks the source of requests to the local port.
- Under Settings → Access, change your password, turn a second factor on or off and manage passkeys. The owner must confirm changes.
- At first sign-in, the panel explains how to obtain a valid code through SSH. The tunnel instructions account for a custom SSH port.
- Settings, projects, alerts and logs now include section navigation. Download server, panel, service and container logs and the last Docker build log. Docker errors now show a cause, including issues with nested OverlayFS.
- Updates hides completed jobs from older versions. On subsequent updates the interface reloads automatically or warns you if a form is open.

## v0.2.0

- Servers and Telegram now offer an infrastructure overview. In the bot, select a server to view charts, projects and events.
- Charts support one hour, six hours, one day or one week. The default is six hours.
- When creating a project, select one or more servers and track the result on each.
- Move an instance with its settings and variables. Prepare volume and database data separately. Stopping the source requires confirmation after checking the new deployment.

## v0.1.7

- After clearing the chat, use /start to reopen the Telegram menu. The bot removes the command and previous menu only after the new reply is confirmed.
- In Telegram, enable a server card and charts for CPU, memory, disk and traffic. Discord supports a server card in the connection test and a chart in the daily summary.
- Messages highlight metrics, causes of errors and source details. Emails include subject lines and an HTML alternative. The delivery log contains the full text.
- Telegram, Discord, email and webhooks have separate queues. Arivo checks acknowledgments and respects request rate limits. Retries reuse the same webhook delivery key.

## v0.1.6

- Domains lists panel and app addresses and available names. Add a list of 100 domains, search them and assign several addresses to an instance.
- Choose from multiple zones for a subdomain and set a default zone. The panel and each instance support up to 128 names.
- After replying, Telegram removes processed commands from private chats. You can turn command cleanup off. Enable the summary chart separately.

## v0.1.5

- The panel and apps support up to 16 domains. Choose a primary address and enable redirects from the other names.
- Confirming a domain preserves existing sign-in access over a private IP and localhost.
- For local .test domains, HTTPS checks use the server’s Caddy certificate. Logs and notifications show the address and the cause of the error.
- Telegram now has a menu with buttons. The bot updates one message, responds to commands faster and sends separate error explanations.
- Aligned the Open service button in the project table.
- Charts recover their history after reconnecting and show gaps in measurements.

## v0.1.4

- Choose a native installation or Docker in the installer. Apps run on the server in both modes.
- Grant start, stop and update permissions separately for external services. For Compose, choose whether to update a single service or the entire project.
- Before starting, compare the installed Git commit or Docker image with the available version.
- Save port and domain changes without rebuilding. If a port is in use, the panel identifies it and suggests a free one.
- On page refresh, a connection warning appears only if reconnection fails.
- The updates page shows release changes and the selected servers. Installation requires separate confirmation.
- Dropdown lists follow the panel theme and support keyboard navigation.

## v0.1.3

- Publish the HTTP port of a running app without restarting it. The instance list shows an address to open in your browser.
- When container IP addresses change, the panel restores website and API routes.
- Edit or remove individual variables while keeping the other values intact.
- Added manual updates from Git and automatic deployment limited to selected instances.

## v0.1.2

- Compose detection suggests a main service, ports, required variables and API paths.
- In Settings, enable HTTPS on a private IP and download the trust certificate.
- An outdated sign-in form asks you to reload the page before submitting a one-time code.

## v0.1.1

- Added a simple deployment mode, job completion notifications, the system journal and sign-in attempt details.
- Services shows current load even when history recording is off.
- The owner can choose a password, a password with two-factor authentication or a passkey.
- You can keep deployed apps when removing the panel.

## v0.1.0

- The first Linux panel release includes monitoring, projects, domains, notifications and server connections.
- The installer verifies release signatures for x86_64 and ARM64.
