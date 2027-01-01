<a id="поддержка-история-и-доступность"></a>

# Support, history and availability

<!-- arivo-languages -->
**English** · [Русский](diagnostics.ru.md)
<!-- /arivo-languages -->

<a id="сведения-о-безопасности"></a>

## Security information

Under **Maintenance → Updates → Security**, select the server and choose **Check**. By default, Arivo uses system information, APT or DNF metadata and saved reports. Checking installs no packages and leaves configuration intact.

| Status | Meaning |
| --- | --- |
| Vendor fix | The package manager flags a security update, or a matching advisory and distribution-confirmed fixed version are available. |
| Regular update | The source offers a newer version. The reason is unknown. |
| Check manually | A CI finding, conflicting reports or insufficient build provenance require review. |
| Fix accounted for | The distribution version matches or an attached report indicates this status for the specific entry. It applies only to that finding. |
| Support ended | Standard release support has expired according to the OS or distro-info. Check any extended subscription separately. |
| No data | No matching report, source details or date are available. |

Optionally enable recent advisory retrieval. The selected server contacts [Ubuntu Security Notices](https://ubuntu.com/security/notices) or the [Debian DSA list](https://salsa.debian.org/security-tracker-team/security-tracker/-/raw/master/data/DSA/list). Arivo checks the latest 20 USNs for the selected Ubuntu release or 150 DSAs with up to 300 package details. This request needs no installation details. DNF uses repository advisory data. Matching accounts for the OS release and full distribution version, including backported fixes. Available publications limit the summary. If retrieval fails, the panel explains why and shows available local data.

Stopped instances are skipped and listed separately. For a running instance with missing details, open its card and check status. An incomplete check can miss required fixes even if it reports no findings.

Tags for the same image are grouped by image ID. Select **Defer** and supply a reason. The marker applies to a particular finding and version. Restore a warning early under **Deferred**.

<a id="зависимости-и-отчёты-сборки"></a>

## Dependencies and build reports

On the instance page, open **Dependencies**. Choose a commit or pinned Docker image ID. Each Compose service has its own build. For an image the list becomes available after report upload. If CI uses both a manifest digest and an image ID, use the identifier in Arivo’s list.

After fetching Git sources and before building, Arivo reads supported files in the selected project directory without executing repository commands. It recognizes `package-lock.json`, `npm-shrinkwrap.json`, `yarn.lock`, exact versions in `requirements.txt`, `Pipfile.lock`, `poetry.lock`, `uv.lock`, `Cargo.lock`, `packages.lock.json`, `gradle.lockfile`, requirements in `go.mod`, `sbom.cdx.json`, `bom.json`, `sbom.spdx.json` and `.arivo/dependencies.json`. This snapshot covers listed versions. Final image contents may differ. For an older installation without a snapshot, upload a prepared report.

**Upload report** accepts [CycloneDX JSON](https://cyclonedx.org/docs/1.6/json/), [SPDX 2 JSON](https://spdx.github.io/spdx-spec/v2.3/package-information/), Trivy JSON and `arivo.ci.v1` up to 640 KiB. Specify the current release and exact build IDs. If a file lacks an ID, the owner confirms the match manually. An explicit mismatch or release change blocks attachment. CI findings remain separate from signed distribution advisories.

```json
{
  "format": "arivo.ci.v1",
  "components": [
    {
      "ecosystem": "npm",
      "name": "example-library",
      "version": "1.2.0",
      "advisories": [
        {"id": "EXAMPLE-001", "severity": "medium", "fixed": "1.2.1", "state": "review"}
      ]
    }
  ]
}
```

For [GitHub](https://docs.github.com/en/rest/pulls/pulls), [GitLab](https://docs.gitlab.com/api/merge_requests/), Gitea and Forgejo, **Find pull and merge requests** checks open Dependabot and Renovate changes targeting the instance’s branch. The first page covers up to 100 proposals. Private projects require a saved HTTPS connection on the corresponding server with API read permission. One-time cloning credentials are never reused.

<a id="как-установить-подготовленное-обновление-приложения"></a>

### Install a prepared app update

1. Open **Projects → Instance → Dependencies → Update app** on a running instance. For a private project use an existing read connection. If initial installation used a one-time connection, add a permanent one under launch settings.
2. For Git, specify a prepared branch, tag or full SHA. For Docker, supply a tagged image or digest from the same repository. For Compose without Git, Arivo checks images from the saved file. For a local program without Git, replace the server file and update the instance through launch settings. For catalog apps, compare against the template.
3. Select **Check build**. Arivo reads Git in a separate directory with hooks disabled and compares recognized dependency files. Image checks use server or registry metadata. This step neither builds nor runs project code. Expand a build row to compare full identifiers. A dependency diff needs two comparable snapshots.
4. Choose **Confirm update**. Plans last up to 15 minutes. A change to the instance, commit, image tag or contents requires another review. Launch settings retain the selected version reference. Automatic deployment follows branches. A pinned SHA never tracks new commits.
5. Select **Open new report**. The dependency snapshot belongs to the new build. A manually uploaded SBOM for the old release stays there. If Arivo recognizes no files in the new build, upload its own CI report.

Installing a prepared version preserves repository files, variables, volumes, ports and publication rules. Review Compose configuration changes and local builds from the server disk separately in launch settings. Git builds may fetch external dependencies. Pin base image and library versions in the project for reproducible results.

The previous version runs until switchover. If startup fails, Arivo attempts to restore the previous release and reports the outcome. App data migrations may be irreversible. Create and verify a [backup](backups.md) before changing important data.

<a id="предложить-обновление-в-новой-ветке"></a>

### Propose an update on a new branch

1. Open **Dependencies** and choose a Git build. Private projects require an active connection on the selected server. Use HTTPS or a saved GitHub.com repository key on the standard SSH port. For GitHub.com writes, Arivo shows an HTTPS link to the same repository and offers to [create a separate token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) for one day. Verify the owner and select only this repository. For self-hosted Git use HTTPS. One-time deployment keys cannot be reused.
2. Select **Change versions** and choose up to eight packages. Selections persist across searches and pages. Enter exact versions higher than the installed ones. For a deployment pinned to a commit, specify a branch with that commit at its tip.
3. Select **Show changes**. Verify server, repository, source commit, proposed branch and each change. The panel reads Git objects in a temporary directory. It never checks out the project or runs its hooks, build or installation scripts.
4. For a write, follow the Git settings link and issue a separate short-lived token scoped to this repository. Enter the username and token. Confirm changes and select **Create branch**. The selected server receives the token. Use a secure connection to the panel. Deployment connection permissions stay intact. Revoke the token in Git after the write.
5. Verify the result in Git and check any external CI run. GitHub, GitLab, Gitea and Forgejo provide a link for opening a PR or MR. For a self-hosted server, specify provider and installation prefix in the connection. To deploy this exact result, select **Choose this commit** and complete normal app update review and confirmation. Pinning the instance to a SHA stops branch tracking.

| Source | Supported changes |
| --- | --- |
| Python | In `requirements.txt`, use individual lines such as `example==1.2.3`. The version must have two to four numeric parts. Conditions, duplicate requirements, hashes and nested files require manual review. Arivo never contacts PyPI. Check version availability in your own registry. |
| npm | Direct `dependencies` and `devDependencies` with exact versions such as `1.2.3` in a matching `package.json` and [`package-lock.json` version 2 or 3](https://docs.npmjs.com/cli/v11/configuring-npm/package-lock-json/). Use public packages without `@scope` with SHA-512 and an unchanged dependency graph. Confirm sending the selected package names and new versions to `registry.npmjs.org`. Arivo reads archive metadata from the registry. New dependencies, workspaces, packages with install scripts and libraries depending on a selected package require manual review. |
| Other sources | Other formats, external CI reports and images are read-only. Files must be regular UTF-8 files of up to 2 MiB inside the project directory. |

Before writing, Arivo rechecks the plan, file contents, installed version and source branch tip. For a new branch named `arivo-deps-` followed by 20 hexadecimal characters, Git checks [that the reference is absent](https://git-scm.com/docs/git-push). Existing branches stay intact. If the source branch moves during the write, review the outcome manually. After a disconnect, check for the new branch in Git before retrying.

Creating a branch starts no merge, deployment or test instance. Update all agents receiving webhooks from this repository. They skip reserved names even with an All branches rule. External services and CI follow their own rules.

<a id="от-метрик-к-событиям"></a>

## From metrics to events

1. Open a detailed chart for a server, service or instance. Choose a time with the pointer, touch or arrow keys.
2. Select **Events near this point**. **Log → Events** opens for an interval extending up to 15 minutes on either side of the selected point.
3. Refine the server, time, project, result, actor or source. Select **What changed** for known differences. Earlier events recorded before the upgrade retain only the values available at the time.

Arivo records detected state changes for monitored services. If the source is unknown, it attributes no user. The journal holds up to 4,096 recent events for up to 90 days and removes them in batches. Measurement gaps and history limits are marked separately. Enable HTTP request logging [separately](maintenance.md).

<a id="как-сравнить-пик-с-историей-служб"></a>

### Compare a peak with service history

Under **Overview → Monitoring → CPU**, select a point. With a keyboard, use the arrows and press Enter. Below the chart you can still see the start, end, browser time zone and average share of server capacity. Hovering displays a local tooltip. **Events near this point** opens the journal for the same node and time.

The **1 h** range contains recent individual measurements. At **6 h**, the same instant falls within a minute. A duration-weighted minute average can almost hide a short peak. The weekly view uses 10-minute intervals. The right edge may contain an incomplete interval. Always compare duration and coverage. Gaps remain unfilled.

Owners see up to 24 services and containers for the matching interval without counting their project totals again. Single-core percentages are converted to shares of the node using the logical processor count. The last 120 detailed readings stay in memory. For longer intervals, Arivo uses stored points from the same OS boot with matching minutes and duration. If the collector detects a processor count change, earlier intervals retain their original CPU count. Missing or incomparable data are marked separately. A CPU counter reset during a minute makes that minute’s CPU average unavailable. Other measurements such as memory remain. **Now** refers to current projects. For future history, open the relevant item under **Services** and enable monitoring. This cannot recover past measurements.

<a id="из-чего-складывается-расход-arivo"></a>

### What contributes to Arivo resource usage

On the CPU chart, select **Arivo resource usage**. A local server shows the panel process. A remote server shows only that node’s agent. RSS and peak memory refer to this process. A separate executor without a measurement over that interval shows **No data**. Docker, apps and the OS are separate. A dash means no reading. 0% means a measured zero. Opening the chart starts no process scan.

Expand **How this is calculated**. With 4 vCPUs, 60 seconds provides 240 CPU-seconds of capacity. Using 2 CPU-seconds consumes 3.33% of one core or 0.83% of total capacity. Using 60 CPU-seconds consumes 25% of the node. Arivo uses the actual interval. The cgroup v2 process limit detected at startup appears separately. The whole-machine percentage uses logical processors and differs from quota utilization.

<a id="проверка-с-другого-сервера"></a>

## Check from another server

Under **Overview → Availability**, select **Add check**. The selected server is the target and another connected node acts as observer. You can also add a first check from the app card. Both nodes require management permission.

- A web app domain supports HTTPS, TLS, DNS and TCP connections to 443. A directly published port supports TCP. An HTTP publication also supports HTTP. Hidden and local ports are excluded.
- HTTP checks request the site root without following redirects. The default accepted range is 200–399. You can specify an exact code. DNS checks can specify an expected public IP. Internal and reserved addresses are excluded.
- Set an interval and number of consecutive errors. Losing contact with the observer produces **No measurement**. Check the journal for the first missed sample’s reason. The observer checks up to four addresses concurrently. Reading published addresses can proceed during another project’s backup.
- An active observer continues checking a disconnected target’s verified address for up to seven days after the last confirmation. If the server withdraws publication or stops confirming it while connected, the check stops. Create a new check after changing publication.
- History includes the latest 60 measurements, response times and duration of the last outage. Select urgent message recipients for the target in **Integrations → Alerts**. Each channel has its own queue. A full queue defers failure and recovery messages in order. Additional changes to the same incident while waiting may be summarized. If the first message failed, the next one mentions it.
- A central panel outage can disable its scheduler and channels. Monitor the panel itself with an independent signal receiver.

<a id="диагностика"></a>

## Diagnostics

Select **Check** on an app card or beside a problem in Overview. Arivo shows process state, restart counts, error indicators for 15 minutes, free space and memory. For web apps it also checks the internal port, configured path, proxy and first two domains. TLS checks require a verified server address. The external observer result appears separately. A background service without a port needs no website.

Arivo checks stopped containers for restarts and out-of-memory (OOM) termination too. A partial response shows how many targets were checked. Restart totals cover only those targets. Missing information leaves the absence of restarts unconfirmed. Telegram’s `/projects` command uses the same service health checks as the project card.

Diagnostics omit raw log lines. Error counts alone cannot identify the cause. If request collection is enabled and authorized, open events from the past hour. Diagnostics perform no repairs.

<a id="права-для-автоматизации"></a>

## Automation permissions

See [OpenAPI and MCP](automation.md) for parameters. Supply the server ID in the path for node methods or pass `node` in the body for panel operations.

| Area | Methods |
| --- | --- |
| `advisories` | `node.advisories`, `node.advisory-check`, `node.advisory-defer` |
| `dependencies` | `node.dependencies`, `node.dependency-attach`, `node.dependency-requests`, `node.dependency-plan`, `node.dependency-apply` and `node.dependency-branch-plan`. PR or MR searches and Git change planning require connection permission. Deploying a prepared version requires installation and deployment permission on the selected instance. |
| `git-write` | `node.dependency-branch`. Requires read access to dependencies and connections on the server and owner approval. [Call sequence](automation.md#propose-dependency-changes). |
| `logs` | `node.timeline`. For a key restricted to an instance, supply its full `target`. |
| `availability` | `panel.probe-options`, `panel.probe-list`, `panel.probe-save`, `panel.probe-run`, `panel.probe-pause`, `panel.probe-delete`. Use an address returned by `probe-options`. Both target and observer permissions apply. |
| `diagnostics` | `panel.diagnose` with full instance `id`. External measurements and request access have separate permissions. |

To update a build, grant the key read access to `applications` and `dependencies` on one instance. Required operations are `node.project-version`, `node.dependencies` and `node.dependency-plan`. To apply, add installation permission in both areas (`node.deploy` and `node.dependency-apply`). A grant limited to selected templates excludes this operation. The owner approves changes made through a key.

Send `dependency-plan` the `id` and `release` from `dependencies` and the desired `reference`. On `changed: true`, return to `dependency-apply` the `id`, `release`, `reference`, `plan` and `expires` from the plan, plus `confirm: true` and a new UUID in `request_id`. For Compose without Git, use an empty string for `reference`. The corresponding MCP methods are `node_dependency_plan` and `node_dependency_apply` and additionally accept `node`.
