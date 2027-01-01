<a id="проверки-перед-установкой-arivo-0170"></a>

# Checks before installing Arivo 0.17.0

<!-- arivo-languages -->
**English** · [Русский](review-0.17.ru.md)
<!-- /arivo-languages -->

This release combines changes since 0.14.0, including milestones 0.15 and 0.16, which had no separate tags. Before upgrading, make an independent backup of the panel configuration and database and check SSH access to the server. [Upgrade steps](release-channels.md) and [server permissions](server-permissions.md).

<a id="что-проверить-владельцу"></a>

## Owner checklist

1. Verify the role, sign-in method and launch mode. Change versions in the existing mode. After upgrading, verify owner sign-in, assigned roles and paused jobs.
2. Run `sudo arivo settings --show` on the panel host and agent. To change the list, use `sudo arivo settings`. Check key permissions under **Integrations → API and MCP**.
3. Open **Servers**. Verify agent connectivity, versions and permissions. Outline and Headscale clients require agent 0.17.0 with `clients`.
4. Under **Maintenance → Backups**, check storage connectivity and the last test restoration date. Under **Jobs**, check time zone, run time and permitted delay.
5. For an interrupted operation, check the outcome on the original server. Start with the journal and instance state. [Recover from an interrupted launch or removal](deploy-recovery.md).

<a id="сценарии-приёмки"></a>

## Acceptance scenarios

Identifiers refer to two reviews of the original `e10abaa` build. The table lists test conditions. Individual run reports are in [Arivo CI](https://github.com/Rabb1tof/arivo/actions/workflows/ci.yml).

| Area | What to check |
| --- | --- |
| CL-01–04, AG-01 | Address, recipient and remaining lifetime come from one plan. Interrupted issuance blocks retries pending verification. Revocation still works at 1,024 entries. The invitation includes a suitable agent version. |
| UP-01–03 | Compatible rollback preserves current permissions and jobs. Retry is tied to plan and step. Pause and cancellation are distinct. |
| UP-04–05 | Package checks cannot extend the validity of information for removed or changed apps. Image content, compatible tag and major version have separate decisions. |
| AU-01–05 | Monitoring failure triggers no restart. Late backups are skipped outside their window. Concurrent tasks wait their turn. Lost outcomes can be reconciled. Report mode disallows automatic deletion. |
| RT-01–04 | Stop checks use actual state. Failed publication or restart leaves no stale route. Successful one-time migration is distinguishable from service failure. |
| RT-05–07, GIT-01 | Registration settings and current image persist. Owners review Compose and build changes. SSH and HTTPS can identify one authorized repository. |
| NET-01–03 | Caddy recovery, certificate timer, allowed destination addresses and network template restrictions. |
| MG-01–03 | Verify attached volumes before stopping, protect volumes after startup and show unconfirmed state separately. |
| BK-01–04 | Protect the last verified backup, retry test restore cleanup and protect its data during panel removal. Apply archive read permissions before pagination. |
| MON-01–05 | Deliver incident and recovery messages to correct channels. Keep observations independent of long backups. Check Telegram freshness, OOM status and actual host disk. |
| PF-01–02 | At 50,000 operations, the counter retains previous approvals and duplicate protection. History caching accounts for time, appended data and permission changes. |
| S01, S12, S15 | Emergency snapshot storage is separate from restic. Unverified compatibility blocks rollback even with a DNS manifest. Startup failure during reinstall restores the previous database schema and service. |
| S02, S17 | Uncertain startup protects both builds from cleanup. After interrupted deletion, the owner sees remaining resources and decides separately. |
| S03, S16 | A fresh branch move to a previously used commit differs from an event replay. After losing placement confirmation, verify the agent receipt and running version without relaunching. |
| S04–05, S08–09 | Delete only the confirmed set and save only on the reviewed server. Webhook URLs and update actions stay tied to the original object. |
| S06–07, S10–11 | A late reply preserves the new draft. The toggle waits for save. Task polling resumes after the dialog. A stale form cannot resume a paused job. |
| S13–14, S18 | Placement preview accepts a request UUID. The owner sees a disconnected agent’s rules. Client reads support only allow or deny. |

<a id="что-проверяет-сборка"></a>

## Build checks

- **CI-01.** Test signed versions 0.3.3 and 0.14.0-rc.1 on separate disposable machines for both architectures. An additional synthetic version exercises rollback between compatible builds.
- **CI-02.** For a PR, verify the merge tree and both parents. Final status `Arivo CI gate` requires every suite, including architecture matrices.
- **CI-03.** Read-only catalog checks are available before the workflow reaches the default branch. Project publication and changing the default branch require separate decisions. [How catalog checks work](catalog.md).
- **CI-04–05.** Only test sections are excluded from Rust measurements. Browser reports separate local API responses from controlled substitutes. Issuance and revocation against installed providers are checked separately.
- **CI-06.** Isolated storage tests cover S3 over HTTPS, SFTP with host key verification, index reconstruction and reading restored data.
- **CI-07.** Verify proxy archive versions and checksums for both architectures. The `proxy-review.md` report in the dependency artifact distinguishes known module matches from changes requiring a release decision. The review accounted for 18 distinct module advisories for Caddy 2.11.9. The [review rules](../tests/proxy_review.json) record the duration and limits of the prerelease decision. Module matches alone cannot establish code reachability on a particular server. **Network → Proxy** shows the installed version. Panel upgrades preserve the active proxy.
