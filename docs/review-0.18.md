<a id="переход-на-arivo-0180-rc1"></a>

# Upgrade to Arivo 0.18.0-rc.1

<!-- arivo-languages -->
**English** · [Русский](review-0.18.ru.md)
<!-- /arivo-languages -->

> The [rc.2 guide](review-0.18-rc2.md) covers subsequent operator permission checks, backup changes and new cleanup rules.

This cumulative prerelease includes [servers and SSH](roadmap.md), fixes after the 0.17.0-rc.1 review and updated guides. Track release contents and stable channel restrictions separately in the [0.18 milestone](https://github.com/Rabb1tof/arivo/milestone/18) and [Caddy issue](https://github.com/Rabb1tof/arivo/issues/116).

<a id="перед-обновлением"></a>

## Before upgrading

1. Make an independent backup of the panel configuration and database. Verify server access through a separate console. Resolve any pending SSH or network settings with an active confirmation timer before proceeding.
2. In **About → Updates · Panel and agents**, select the [prerelease channel](release-channels.md). Update the panel first and verify owner sign-in. Then update agents and check connectivity.
3. Open **Servers**. Check the executor and member permissions. New SSH capabilities stay disabled after upgrading. The target server’s administrator selects them locally through `sudo arivo settings`. [Permissions and profiles](server-permissions.md).
4. Review the [latest backup](backups.md) and schedule destinations. If previous verification left data completeness uncertain, run a test restore. The archive is preserved. Review the schedule again if the destination or approved downtime changed.
5. For [SSH configuration](ssh.md), open the panel over HTTPS. Prepare independent key-based sign-in with sudo access. Keep the original session open until the new sign-in is confirmed. Check external port access from another device.

<a id="сценарии-повторной-проверки"></a>

## Regression scenarios

R01–R18 refer to findings from the 0.17.0-rc.1 review. The table links each issue to an expected result. See [Arivo CI](https://github.com/Rabb1tof/arivo/actions/workflows/ci.yml) for build-specific reports.

| Check | Expected result |
| --- | --- |
| [R01](https://github.com/Rabb1tof/arivo/issues/98) · Editor | A stale tab cannot restore a port or domain removed in another window. |
| [R02](https://github.com/Rabb1tof/arivo/issues/99) · Backup completeness | Restoring a supported volume recovers test data. If the archive would omit data, verification blocks backup before downtime. |
| [R03](https://github.com/Rabb1tof/arivo/issues/100) · Backup consent | A change to storage, release or app status requires another check. |
| [R04](https://github.com/Rabb1tof/arivo/issues/101) · First launch | Remaining processes are visible. Reconcile the instance or safely repeat stop. |
| [R05](https://github.com/Rabb1tof/arivo/issues/102) · Git Compose | Variable edits preserve selected images even when a local tag points to another build. |
| [R06](https://github.com/Rabb1tof/arivo/issues/103) · Maintenance | After an error saving a step result, the plan records the outcome or requires reconciliation. It never repeats the command. |
| [R07](https://github.com/Rabb1tof/arivo/issues/104) · Switchover | Check release and destination addresses before stopping the source. An external proxy requires owner confirmation. |
| [R08](https://github.com/Rabb1tof/arivo/issues/105) · Stop | After a failed stop, publication returns only to a verified address of a ready process. |
| [R09](https://github.com/Rabb1tof/arivo/issues/106) · Cleanup | Incomplete transfers protect data during space estimates and immediately before deletion. |
| [R10](https://github.com/Rabb1tof/arivo/issues/107) · Reinstallation | Manual rollback requires a matching previous binary and database snapshot. Installation failure supports emergency recovery. |
| [R11](https://github.com/Rabb1tof/arivo/issues/108) · Skip version | Skipping one image update leaves the same version from a different repository visible. |
| [R12](https://github.com/Rabb1tof/arivo/issues/109) · Inventory | A container absent from an incomplete Docker list has unknown status. |
| [R13](https://github.com/Rabb1tof/arivo/issues/110) · State | The summary and operator view agree on stopped, running, unknown and publication recovery states. |
| [R14](https://github.com/Rabb1tof/arivo/issues/111) · Large index | Individual snapshots beyond the first page remain accessible. Incomplete data blocks deletion. |
| [R15](https://github.com/Rabb1tof/arivo/issues/112) · Node revocation | Checks involving a disconnected server or observer pause. Open and delete them without navigating to an unrelated server. |
| [R16](https://github.com/Rabb1tof/arivo/issues/113) · Readiness | Production startup and test restoration share one HTTP criterion. |
| [R17](https://github.com/Rabb1tof/arivo/issues/114) · Client issuance | Closing the dialog leaves an access verification reminder. The secret is never retained for redisplay. |
| [R18](https://github.com/Rabb1tof/arivo/issues/115) · Client permissions | The card explains the required permission, mode or agent version for client management. |

<a id="дополнительные-проверки-и-границы"></a>

## Additional checks and limits

- **Interface.** Chromium scenarios cover navigation, keyboard, themes, phones and wide screens. Record local API interactions separately from controlled browser responses. [Reproducible screenshots](../tests/docs_screens.cjs).
- **Permissions.** Check API and MCP restrictions on request logs, Git, backups and invitations. History deletion requires a separate permission. After a lost SSH issuance response, the panel reads server key state without repeating the command.
- **Node version and status.** Connected servers retain project access when metrics are stale. The first check after a direct port change rereads service state. Before transferring data, both agents must support 0.18 checks, including after reconnecting between review and launch.
- **SSH.** A disposable Ubuntu guest tests real OpenSSH sessions, keys limited by expiry and address, password changes, TOTP, session termination and independent restoration of SSH and PAM configuration with the panel stopped. Physical FIDO key testing needs a compatible device. The Fail2ban lab uses isolated rules and excludes the provider firewall.
- **Installation.** Separate jobs check built files for x86_64 and ARM64, compatible rollback and upgrades from previous signed versions. After publication, installation from public release files is tested. [Checks and limits](../tests/README.md).

[← All guides](README.md) · [Review decisions](https://github.com/Rabb1tof/arivo/issues/117) · [Release history](../CHANGELOG.md)
