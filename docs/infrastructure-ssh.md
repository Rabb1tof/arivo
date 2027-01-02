<a id="карта-инфраструктуры-и-временные-ключи-ssh"></a>

# Infrastructure map and temporary SSH keys

<!-- arivo-languages -->
**English** · [Русский](infrastructure-ssh.ru.md)
<!-- /arivo-languages -->

<a id="что-зависит-от-сервиса"></a>

## Find what depends on a service

Open **Servers → Map** or select the server name in the header and choose **Map**. **Connections** on an instance card or service menu selects the object directly.

1. Under **Select resource**, find an instance, database, domain, volume or port. Search includes server and project names.
2. Select a database. **Resources that depend on this one** lists its consumers. **Dependencies of this resource** shows its own dependencies, such as a data volume.
3. Open **Chain of confirmed links**. Follow each step to an adjacent object. To follow another branch, select a neighbor from the list. Phones show the same information in one column.
4. For an undocumented connection, open the consumer and select **Add dependency**. You can select an object on another connected server. A manual annotation leaves networking, service startup and data unchanged.

**Confirmed** means the Arivo configuration or installed Compose model records the connection. Examples include a service route, port binding, `depends_on` and a named volume mount. A recorded dependency cannot guarantee that two processes can communicate. Use **Check** on the instance card to verify health.

For [Traefik routes](proxy.md#traefik-routes-on-one-server), a delegated viewer needs both `panel.infrastructure` and `node.proxy` for the whole server in one grant. For REALITY, follow the SNI route to the Xray client port. The website appears on a separate branch through its private HTTPS port.

**Inferred** means the connection settings contain the exact name of another service on a shared Compose network. The map receives no variable values, connection strings, passwords or source YAML. Similar names alone never create a connection. Older instances without a saved inventory may lack some details.

When you select **Stop**, the panel requests current connections and shows the instance components and dependent services. If the agent is unavailable, you lack permission or the map is incomplete, Arivo warns you before confirmation. Check external clients unknown to Arivo too.

<a id="временный-доступ-к-linux"></a>

## Temporary Linux access

For named keys and OpenSSH settings, start with [SSH access](ssh.md). The temporary grants below require the `ssh` permission on the target server. A server administrator must prepare the key source first. [Changing the SSH port](ssh.md#change-the-ssh-port) and [correcting Fail2ban](ssh.md#correct-the-fail2ban-port) have separate permissions and confirmation steps.

Open **Servers → SSH access**. Find Arivo members in **Settings → Access → Arivo users and groups**. For system accounts, open [Linux users](accounts.md).

A regular user’s card shows public key fingerprints from standard files, terminal sessions reported by `who`, recent SSH sign-ins and rejections during the last day, and temporary grant history. The panel disables key issuance for system accounts and root. It may omit sessions without terminals or connections using other authentication methods. History requires accessible sshd entries in the systemd journal.

<a id="один-раз-на-выбранном-сервере"></a>

### One-time preparation on each server

Temporary keys live separately in the root-managed directory `/etc/ssh/arivo-keys`. In this mode, the panel neither edits `sshd_config` nor restarts SSH. It checks the effective on-disk configuration for the selected user. The running daemon may still use earlier settings until you apply the configuration.

1. Keep a working administrator session open. Verify independent access with a permanent key and access to a recovery console.
2. Check the OpenSSH configuration and effective [AuthorizedKeysFile](https://man.openbsd.org/sshd_config#AuthorizedKeysFile) settings. For standard files, the panel shows an example with an additional path. Preserve every existing source. If the configuration already sets `AuthorizedKeysFile`, edit the applicable directive. Appending a line at the end of the file may leave the effective value unchanged.

```text
AuthorizedKeysFile .ssh/authorized_keys .ssh/authorized_keys2 /etc/ssh/arivo-keys/%u-%U
```

3. Run `sudo sshd -t`. On error, fix or restore the settings while keeping the original session open. Check `sudo sshd -T` output. For `Match` conditions, use `sshd -T -C` with the actual user and network parameters.
4. Reload SSH configuration as usual, check permanent access in a separate window and refresh the card. Arivo checks only local file sources. It cannot verify external network rules, PAM or whether the owner has a working backup key.

Issuing a temporary key requires OpenSSH 9.1 or later with [expiry-time](https://man.openbsd.org/sshd#expiry-time) support. Arivo supports regular local accounts with a shell, UID 1000–59999 and a home directory at `/home/<login>` or `/var/lib/arivo-users/<login>`. Nonstandard sources, unconfirmed file permissions or unrelated entries in the managed file may block issuance. Existing keys stay intact.

<a id="дать-доступ-на-два-часа"></a>

### Grant two hours of access

1. Open the user’s card and select **Grant temporary access**. If an SSH change or recovery is pending, check its outcome first. Paste one line from a public `.pub` file. Never send private keys to the panel, agents or a chat.
2. Choose a duration between 15 minutes and 24 hours. The default is two hours. Specify a user with an independent permanent key without extra options. Arivo checks that such a key exists.
3. Verify the displayed fingerprint, username, server and expiry. Confirm separately that you actually signed in with the backup key. The plan lasts up to 15 minutes. Key or parameter changes before confirmation require a new check.
4. To revoke access early, select **Revoke** beside the intended entry. Other keys stay intact. The card and action log show who issued the grant and when it expires.

OpenSSH itself blocks new sign-ins after the specified UTC expiry, even without panel connectivity. Verify the server clock. Existing sessions continue and expired entries are removed at the next issuance. The limit applies only to the issued key. Users receive the system permissions of the selected account, including all its available commands and sign-in methods. For temporary access, use a separate account with minimal privileges.

<a id="api-и-mcp"></a>

## API and MCP

The [access guide](automation.md) describes schemas and approval. Server operations require permission to manage the agent. Changes requested through delegated keys go to the owner’s bell even when the key is set to immediate actions.

| Operation | Area and permission | Input |
| --- | --- | --- |
| `panel.infrastructure` | `infrastructure / read` | `node` and optionally `all=true`. To check the impact of stopping an object, include `impact=true`, `target_type=instance` or `service`, and `target`. |
| `panel.infrastructure-link` | `infrastructure / change` | `action=add` or `remove`, `node` and `other_node`, plus the `from` and `to` keys from `objects`. Requires full server scope on both servers. |
| `node.ssh-users` | `ssh / read` | User list, eligibility for key issuance and sessions. |
| `node.ssh-access` | `ssh / read` | `user` identifies the local Linux user. |
| `node.ssh-plan` | `ssh / read` | `action=grant`, `user`, `recovery`, `key` and `minutes`. For `revoke` pass the temporary grant `id` in place of the key and duration. |
| `node.ssh-apply` | `ssh / change` | The same parameters, `plan` and `prepared` from the preview, plus `confirm=true` and `verified_access=true` after independently verifying access. |

MCP replaces periods and hyphens with underscores. For writes, pass a unique `request_id`. A key restricted to an instance sees only permitted objects and connections between those objects on the map. SSH requires access covering the entire selected server. For `ssh-apply`, the same assignment must permit reading `ssh-plan` without separate approval. The owner confirms key issuance and revocation.
