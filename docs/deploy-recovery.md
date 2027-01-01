<a id="проверка-запуска-и-восстановление-приложений"></a>

# Verify launches and recover apps

<!-- arivo-languages -->
**English** · [Русский](deploy-recovery.ru.md)
<!-- /arivo-languages -->

<a id="перед-обновлением"></a>

## Before an update

Select **Check for updates** on the instance card. If commands, the Dockerfile, volumes or Compose services changed, open **Compare settings**. In the editor, select **Preview launch** and check which data and addresses the new release will receive. Confirm launch only after this review. For example, replacing `data:/data` with `fresh:/data` leaves existing files on volume `data`. The app sees the contents of `fresh`.

- Editing variables with the same prebuilt image source preserves installed image IDs and verified registry manifests. To replace the image, check versions.
- For Git apps, quick launch is tied to the displayed commit. Recheck if the branch moves. Automatic deployment checks the branch tip and verifies the same commit after cloning. Changed Compose files and Dockerfiles require manual review. For an older release without a recorded Dockerfile approval, perform one reviewed launch from the editor.
- Arivo matches SSH and HTTPS pushes using the URL pair in the verified event. For self-hosted Git, check `ssh_url` or `git_ssh_url`, the port and the path including subgroups. If installation prefixes differ, check `full_name` or `path_with_namespace`. The webhook URL always belongs to the server where the rule was saved. If you changed screens during secret rotation, return to the original server and project, select **Issue new secret**, save the rule and update the secret in Git.
- Automatic checks cover launch configuration. App source changes within an approved branch still require normal Git review.
- For an API or MCP request, the owner sees changes to commands, services, volumes and addresses. Arbitrary command arguments and variable values are hidden. If the description is insufficient to evaluate a command, reject the request and inspect the project source.
- For local Compose builds, the preview pins the Compose file, each Dockerfile and its ignore rules. The built-in editor and panel send those details at confirmation. Changing even a hidden command argument requires a new review. Inspect project code inside the build directory separately.
- A Compose dependency on `service_completed_successfully` blocks startup until the one-time task succeeds. Verify the backup and migrate data separately. Removing this dependency before checking the migration risks data loss.

<a id="если-запуск-или-остановка-прервались"></a>

## Interrupted start or stop

| What the panel shows | What to do |
| --- | --- |
| Unknown status | Check Docker or systemd connectivity. Refresh the list. After reconnecting, you can retry **Stop** even if earlier state already showed the instance as stopped. |
| First launch interrupted | Open **Projects → Reconcile instance**. Check the launch result and address. Stop any unwanted remaining processes separately. Reconcile before starting another copy. |
| Publishing failed but the process is running | Open the log. Choose **Stop** or verify addresses and relaunch. Automatic reconciliation leaves routes disabled until publication is confirmed. |
| Systemd service switch interrupted | Arivo checks the service file, loaded command, process and autostart mode during reconciliation. Cleanup protects both releases until verification. On mismatch, inspect the unit, its overrides and systemd state on the server. Reconcile again before a new launch. |
| New release failed verification | Check the project list and journal for the result of restoring the previous release. After a restart failure, routes stay inactive until the app confirms readiness and its current address. |

Application rollback preserves current bindings and access settings for network templates. Vaultwarden keeps its current `SIGNUPS_ALLOWED` value. Vaultwarden’s own settings can also affect registration. Rolling back code cannot reverse database schema or volume content changes.

If disconnected during a stop, check both app status and published addresses. If the process still serves requests, Arivo checks previous routes before restoring them. For an unconfirmed status, inspect the journal and server state before retrying.

<a id="как-завершить-прерванное-удаление"></a>

## Finish an interrupted removal

On the panel host, open **Projects → Unfinished deletions**. This section appears when the instance has already been disconnected but resource cleanup is incomplete. Only the owner can finish removal. API keys, MCP and delegated member permissions do not grant this ability.

1. Select **Review remaining resources**. Verify the instance, stage and previous data decision. Some resources may already be gone.
2. If the original choice was deletion, **remaining files and volumes will be permanently deleted**. A choice to keep data preserves persistent data. To continue, enter the full instance name and select the corresponding button.
3. If the response goes missing, refresh the list. Reopen the check before retrying. Previous checks expire as the operation advances. After cleanup finishes you can redeploy with the same name subject to the data retention rules.

On a separate agent, the administrator checks locally from that server’s console. Run `sudo arivo removals` to list records. Select an entry from `items` and verify `id`, `stage`, `available` and `delete_data`. Supply `--expected` with the `expected` value from that exact entry on this server.

For `delete_data=false`, use the following command.

```sh
sudo arivo removals --finish shop:prod --expected 'VALUE_FROM_EXPECTED' --keep-data
```

Only if you previously selected `delete_data=true` and explicitly consent to permanent data deletion, use `--delete-data` in place of `--keep-data`. Continuing requires the server permission `apps`. Check it with `sudo arivo settings --show`.

Older records without a saved decision never run automatically. The only option is to keep surviving data after unambiguous owner confirmation. Arivo blocks the operation for `available=false`, an unrelated process, a new volume, a replaced file or a different owner. Inspect resources on the server itself. Retain the removal details until verification is complete.
