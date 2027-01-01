<a id="компоненты-проверки-версий-и-входящие-обращения"></a>

# Components, version checks and incoming requests

<!-- arivo-languages -->
**English** · [Русский](maintenance.ru.md)
<!-- /arivo-languages -->

<a id="разбор-ответа-502"></a>

## Investigate a 502 response

Open **Incoming requests**, choose a specific record and select **Nearby logs**. The panel shows the time, response source and logged destination when the proxy recorded an address uniquely associated with a container already running at that time. For a confirmed ID it opens the interval from one minute before to one minute after the request. Compare the current route. Similar entries in neighboring logs alone cannot establish the cause.

If a replica was replaced, only current routing details remain or multiple targets match, select an available source manually. **Back to requests** restores filters. The log page URL omits HTTP request parameters and app log text.

<a id="что-установлено"></a>

## Installed components

Select a server and open **Services → Components → Refresh list**. Each component card shows version, architecture, source, last observation time and known links to services or projects. Without an installed executor, details are limited. Remote servers need an agent with inventory support and management permission.

Supported machines report the OS, running kernel, dpkg/APT or RPM/DNF, systemd, Docker Engine, Compose, Buildx, containers and managed proxies. Matching service and package names indicate an inferred relationship. You can assign an external service the version of a known package, component or app. For offline nodes, the panel retains the previous snapshot and shows its date.

<a id="что-обновить"></a>

## Available updates

Under **Maintenance → Updates**, choose a server or keep all selected, then select **Check versions**. **Update Arivo** opens the panel and agent update plan. **Versions** on an instance card opens the same summary with filters.

- Arivo compares packages with local APT or DNF metadata. Check its date. An outdated or unavailable index cannot establish that a package is current.
- Git checks compare revisions. Image checks report content changes under the current tag separately from new tags. A recipe revision can change independently of either.
- **Remind me tomorrow** restores an alert on the next check after 24 hours. **Skip 1.2.4** skips just that offer. To restore notifications, choose the **Deferred** filter and **Resume notifications**.

Summaries appear under the bell. For external delivery, enable **Updates** under **Integrations → Alerts** for the selected server. Configured Telegram, Discord, SMTP and HTTPS webhooks are supported. Checks neither apply changes nor install packages.

<a id="обновления-образов-шаблона"></a>

### Template image updates

Choose **Schedule → Check for updates** and set **Versions to check** to **Apps and images** or **All**. Manual and scheduled checks look for new versions even when you chose the installed tag yourself. **System packages** alone does not refresh app versions.

Open the `app` image row for the server and instance. If you see **Review 1.2.4**, you can open the same offer from the instance card. Review the [proposed images](catalog.md#update-one-installation) before installing. A change to a linked image appears on the primary row so you can review the services together. After a tag change or deployment, run **Check versions** to refresh the affected instance.

Arivo compares stable two- or three-part numeric tags within the same format, including the `v` prefix and variant suffix. For example, `17.12-alpine` can lead to `17.13-alpine`. Compatible major upgrades appear separately. For linked services the tag must exist in each repository. For `latest`, `nightly` and other unordered tags, check for changes to the digest. The [template rules](templates.md#image-tags) explain which choices are available.

**A schedule never authorizes installation.** A group update or maintenance plan can apply only the changes reviewed for those instances. A new offer requires a new decision. Review tag changes, major upgrades, unknown version changes and installations without a recorded recipe revision individually.

For HTTP use `POST /api/v1/control/panel/scan-updates` with `node`, `source` set to `apps` and a new `request_id`. Read the result with `POST /api/v1/control/panel/update-center` for the same `node`. The MCP tools are `panel_scan_updates` and `panel_update_center`. These operations require `updates` change and read permissions respectively.

On a current primary image row with `template_image_tags`, use the version from a `tag` or `major` offer to request an image review. For a `direct` digest offer, review the currently selected tag. Verify the proposed digest for `image_offer_service` when present, otherwise for `app`.

<a id="если-список-тегов-неполный"></a>

### If the tag list is incomplete

An incomplete result can miss a newer version. Check registry access and rate limits on the selected server. You can still enter a tag using **Change tag**. Arivo must verify every required image for that platform before replacing anything.

Each server scan allows up to 32 additional tag lookups. Matching template instances share their results for that scan. Each linked repository counts separately. A template lookup reads up to eight pages per repository within eight seconds and 2 MiB of tag data. A page can include up to 100 tags on Docker Hub or 1,000 on other registries. The separate lookup for other images checks the first 100 tags.

For a registry using a private certificate authority, ask the server administrator to install the public CA certificate for that exact host and port, for example `/etc/docker/certs.d/registry.test:5443/ca.crt`. The tag lookup accepts a regular PEM file up to 64 KiB. The file and directories from `/etc/docker` down must belong to root, with no symlinks or group or other write access. Arivo verifies HTTPS and does not follow registry redirects. Trusting the certificate grants no repository access.

<a id="расписания"></a>

## Schedules

When software inventory and update checks are due in the same minute, each server runs them sequentially. The wait limit is five minutes, including time spent waiting for background SSH checks. The panel rechecks job settings after waiting. History records the reason for skipping a job if it times out, changes or pauses. Manual checks report busy servers immediately. Update the remote agent to support waiting on remote servers.

In **Maintenance → Jobs**, choose an action and servers. Specify days and time or enter five cron fields. For example, `15 9 * * 1-5` and “Weekdays at 09:15” are equivalent. Choose a time zone such as `Europe/Moscow` in either mode. Review the next three dates before saving.

When local clocks go back and a time occurs twice, Arivo selects the first occurrence. It skips nonexistent times when clocks advance. The panel reserves the interval before dispatch. If the previous run is incomplete, history records a skip. After a long outage, missed checks are combined. [Backups](backups.md) have a separate start window. Overdue backups are skipped.

After a gap, Arivo checks the most recent due window for a [backup](backups.md) and retains the count of earlier missed intervals. For manual starts, the window begins on confirmation. Verify the server, instance, path and downtime shown.

Schedules follow updates to the same installation. Deleting the instance pauses the job. Before backing up a recreated app or changing storage or mode, open **Edit** and confirm the conditions again. Older schedules missing these details show **Verification required**.

The job card has **Pause** and **Resume**. Editing the name or schedule preserves a paused state. If another tab has already saved changes, reopen the current card and review settings. Closing details refreshes the execution status if a check became due while you were reading.

To edit a job via API or MCP, read `panel.jobs` for `id` and `revision`. Supply both inside `job` to `panel.job-save`. Older jobs start at revision zero. Use `panel.job-pause` with `id`, `revision` and `paused` to change status. Manual starts and deletion can also include the current `revision`. A revision mismatch rejects the command.

For measurements, open **Disks and cleanup → Measurement schedule**. To regularly find old files, select **Configure cleanup → Report only**. [Choose sources, retention and automatic deletion](services-storage.md#selective-cleanup). System crontab stays intact.

For reusable server configuration, open **Servers → Profiles**. **Jobs** also includes event rules and step-by-step maintenance. [Profiles, rules, approvals and plans](workflows.md).

<a id="журнал-обращений"></a>

## Request log

With Traefik, Arivo associates a request with the actual entry point and route. On a dedicated port the Host header cannot change the project or include that request in a domain search. If route ownership changed during processing, only the owner can see the record, marked **Unknown project**, in the general log with no project or domain restrictions on collection.

For an outdated format warning, schedule a short Traefik restart. Disable proxy request collection, save and enable it again. The new fields identify the route. Arivo skips old Traefik entries without reliable timestamps or route information.

Until you replace the old format, the executor frees space in Traefik’s file and reports a gap. During regular collection, it releases read sections and at 1 MiB requests a file reopen without restarting the proxy. This threshold leaves request volume between polls unrestricted. If the reopen is unconfirmed, check service status and executor access to the log. Never manually delete open files.

When an app stops, the last error may still be in the Traefik log. If the original route and address are confirmed, the record stays with its project. After a route or destination change, only the owner may see the record as **Unknown project**. If unread lines disappeared with the temporary directory on proxy stop, the panel reports a gap.

> [!WARNING]
> Disabling full IP retention, user identification, network type or client recognition deletes all existing history on this node. The form lists changed settings and asks you to confirm deletion. To stop collecting and keep existing records, turn off only the main switch. Stored User-Agent strings will still be deleted after confirmation. Manual clearing affects every app regardless of filters.

Enable the desired sources for each server in **Log → Requests**. Additional collection is off by default. From a project, domain or TCP port, open this view with a predefined filter.

For panel requests, Arivo records the path category, method, time, source and response. With identification enabled, usernames and API key names appear only after access verification. Network type is available separately. The service never sends IP addresses to third parties.

Loading Arivo makes the browser request scripts, stylesheets and other files. Many such requests look identical in older records, for example `GET /…`. The panel now names the embedded file. Arbitrary paths and query parameters remain hidden.

Each page groups requests with similar visible attributes into expandable rows. Sources, destinations, methods and HTTP statuses remain distinct. Select a group, then find the request by timestamp and duration. Partial IPs and hidden paths may coincide for different clients. Each record is stored separately.

Managed Caddy and Traefik support collecting app HTTP requests. Toggling the source may restart Traefik. The proxy writes selected metadata to a temporary service directory under `/run`. The executor reads batches and clears consumed data. The temporary stream contains the connection address before masking. IPs in the database are partially hidden by default. Request contents, cookies and URL parameters are omitted. App paths are hidden. Full addresses through the API require both Incoming requests and Full request IPs, permission for the entire selected server and full IP storage enabled.

Enable **Identify User-Agent** separately. Where possible, Arivo identifies software, browser or bot name, version, platform and device type from client-supplied data. Clients can falsify these details. Older records contain only the name. During recognition, Traefik temporarily writes the header to a private file under `/run` until read.

The owner can enable **Store the User-Agent string** when recognition is active on agent `0.18.0-rc.2` or later. It defaults to off. Expand **User-Agent header** on the request card to see what the server received. It may contain additional device details. History accepts only recognized formats up to 512 ASCII characters. Arivo skips long strings, links, arbitrary comments and suspicious values. For proxies, storage begins at the first full second after enabling.

When disabling only string retention, confirm deletion of User-Agent strings across all apps on that server. Request records and short descriptions remain. Revoking local collection permission also removes headers. Restricted users and API or MCP keys may see the short description within their scope. Full IP permission alone grants no access to the header string.

Open a record to see the source, destination and which component returned the status. The panel shows known reasons for its own denials. For external apps it shows HTTP code and processing stage when reported by the proxy. HTTP 403 alone cannot identify the app rule that denied access.

The default retention limit is seven days or 100 MiB, whichever comes first. Clearing this history preserves Arivo sign-in events. Disabling storage of previously collected full addresses or source information deletes accumulated records.

Before confirming, check what each source will collect. Project and domain filters apply together only to proxied requests. **All projects** and **All domains** remove their respective restrictions. For long lists, choose **Show list**.

Increasing retention time or volume can include panel requests already underway. New proxy collection filters apply from the next full second. The executor reads up to 1 MiB per pass and forwards up to 400 matching records. Remaining lines wait until the next poll. Gap warnings apply to the entire server. They can occur when an unread file rotates or a read limit is exceeded.

Settings changes and history deletion share a transaction. If deletion fails, existing settings and data remain. If the proxy fails to confirm restoration of the previous mode, check its state manually. Proxy event precision is one second. Clearing excludes the entire second of deletion to prevent late entries from reappearing.

Before an API or MCP change, get `settings` and `revision` from `node_access_log_settings`. Send `node_access_log_save` the complete updated settings, the previous `revision`, `confirm: true` and a new `request_id`. Disabling full IP storage, identification, network detection or client recognition **deletes the selected server’s entire request history**. This also requires `clear_history: true` and deletion permission for `node_access_log_clear`. On conflict, read settings again and review consequences. While User-Agent string storage is active, only the owner can edit collection settings through the panel.

With NAT or VPN, the original address may be unknown. TLS passthrough, direct TCP and UDP have no HTTP status. External service status appears only if the corresponding log field exists. The panel shows gaps and unavailable sources above the list.
