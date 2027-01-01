<a id="пользователи-и-группы-arivo-и-linux"></a>

# Arivo and Linux users and groups

<!-- arivo-languages -->
**English** · [Русский](accounts.ru.md)
<!-- /arivo-languages -->

| Task | Where to go |
|---|---|
| Invite a colleague to the panel | Settings → Access → Arivo users and groups |
| Create a system account or add it to a local group | Servers → Linux users or Linux groups |
| Grant key access, check sign-in methods or revoke access | [Servers → SSH access](ssh.md) |

Arivo members and Linux users have independent accounts. Even if their usernames match, changing one account leaves the other intact.

<a id="команда-arivo"></a>

## Your Arivo team

1. For colleagues who need the same permissions, select **Create group**. Choose servers and, if needed, a project and instance. Observers have read-only access in the selected areas. For operators, you can configure actions, exceptions, templates and approval requirements. Assign the owner role individually.
2. Select **Invite user**. For shared access, choose **Group access only** and select the groups. You can also use an individual assignment alone or together with groups. To postpone access, choose **Create without invitation**. Select **Issue code** later.
3. Send the panel address, username and one-time code over a secure channel. The code lasts 24 hours. Members set their own passwords. Requesting a new code cancels the previous one.
4. Expand **Effective permissions → Review action**. Select a server and, for an app, a project and instance. Arivo shows which individual and group assignments allow the action immediately or with approval. The check neither performs the action nor verifies that the app exists on the server.

Arivo evaluates each assignment as a whole. If a colleague can view `shop:prod` through an individual assignment and restart `blog:dev` through a group, they still cannot restart `shop:prod`. A denial or exclusion applies to that assignment only. To revoke access completely, check every source. One assignment must cover the server, operation and any nested actions.

Panel upgrades preserve roles and individual assignments. Editing a name or group membership alone grants no new individual actions. Only the installation owner can edit other owners or grant full control. You cannot delete the installation owner’s account. Members cannot change their own authority.

Members can find profiles, rules and maintenance in **Overview → Automation**. [Check the permissions needed and find the owner’s decision](workflows.md#as-a-team-member).

<a id="изменить-или-отозвать-доступ"></a>

### Change or revoke access

Select **Edit** on the member card and adjust the username, individual permissions or group selections. Before saving, review the affected users, sessions and number of pending requests. Changes end affected users’ sessions, mark outstanding requests `cancelled` and invalidate existing invitation codes. Reissue a code for members who have yet to sign in.

**Delete group** removes only that group’s assignments. Individual permissions and other groups remain. A member without assignments sees no servers. **Remove member** removes the Arivo account. The Linux account and files remain. Operations already running may finish. The event log records these changes.

Team and invitation management requires a human session. Delegated API keys and MCP cannot perform these operations, even with the full specification.

<a id="пользователи-linux"></a>

## Linux users

1. Open **Servers → Linux users**. For a remote machine, update the agent and allow management. Select **Create user**.
2. Enter a username and primary group. To add a missing group, select **Create group** in the form, check the name and confirm. Return to the user form. Shell access is disabled by default. Enable Bash if the user needs a command line. Arivo assigns a UID and creates the home directory `/var/lib/arivo-users/<login>`. It leaves the password unset.
3. Select **Review changes**. Before applying, verify the server, username, numeric ID, group and consequences. Arivo reads the system records again after the operation. If the result is unconfirmed, refresh the list and check the server before retrying.
4. On the user card, edit the description and shell or add or remove a supplementary group. Group membership can change file access on the next login. The username, primary group, UID and home directory stay the same. Only empty groups can be renamed or deleted.
5. For SSH access, enable Bash and select **Add an SSH key after creation**. For an existing user, select **Add SSH key** beside the user or on their card. [Follow the key issuance steps](ssh.md#issue-a-key). Configure the Linux password and permission for password sign-in in OpenSSH separately.

The session list uses `who` and may omit background processes. Before a change, the server checks running processes separately. End them and revoke keys issued through Arivo first. For expired keys, select **Remove entry**.

<a id="какие-записи-защищены"></a>

### Protected records

Changes target Debian and Ubuntu with local accounts and standard system tools. You can modify only records Arivo created that match its root-owned registry. Other existing users, system accounts, administrators, Arivo service accounts and the sudo and Docker groups are read-only. An external directory, custom sudo rules or a mismatch in UID, GID, directory ownership or membership can block operations. Also check local ACLs and application rules that grant access by name or numeric ID.

**Deleting a user keeps their home directory and files on the server.** Enter the exact username to confirm. Arivo runs [userdel without removing files](https://man7.org/linux/man-pages/man8/userdel.8.html). Review file ownership afterward and decide who should receive the files. Never reuse the old UID or GID for another account. Arivo selects IDs from 20000–59999 subject to `/etc/login.defs` and reserves names and IDs in `/var/lib/arivo-users/.accounts.json`. Other Linux tools ignore this registry. Back it up with home directories. An interrupted operation may leave a name and ID reserved.

**To recreate a deleted group**, enter the old name in **Create group**. If the executor confirmed deletion of an empty managed group, the plan shows both the previous and proposed GID. Review application rules that grant access by group name and repeat the name to confirm. The new group starts empty. It does not inherit file permissions tied to the previous GID.

Usernames and the old names of renamed groups stay reserved. A server with records from older versions, including 0.18.0-rc.1, may lack evidence that the deleted record was a group. In that case select the suggested available name or enter another one. Keep the registry intact.

<a id="linux-через-api-и-mcp"></a>

## Linux through API and MCP

Choose **Linux users and groups** (`linux-accounts`) and an entire server. Assign SSH separately. The same assignment must include plan review. Changes always need a decision from the owner under the bell, even in Immediate mode. See the [API and MCP guide](automation.md) for requests and retries.

| API operation | Permission | Fields |
|---|---|---|
| `node.linux-accounts` | `read` | Users, groups, sessions and recent changes |
| `node.linux-account-plan` | `read` | `action`, `name` and the fields for the selected action |
| `node.linux-account-apply` | `change` | Original fields, `plan`, `prepared`, `confirm=true` and a new `request_id` |
| `node.linux-account-delete` | `delete` | The same fields plus the exact name in `confirm_name` |

The corresponding MCP tools are `node_linux_accounts`, `node_linux_account_plan`, `node_linux_account_apply` and `node_linux_account_delete`. Supply the server ID in `node`. A plan lasts up to 15 minutes. Arivo checks that the account and its permissions are still current before applying it. Omit passwords, private keys, commands, custom paths and numeric UIDs and GIDs.

| `action` | `name` | Additional fields |
|---|---|---|
| `group-create` | New group | If the plan returned `previous_gid`, review access rules and provide the exact group name in `confirm_name` |
| `group-rename` | Empty group | `next_name` |
| `user-create` | New username | `group`, `login` (Bash or nologin) and optional `label` |
| `user-edit` | Username | `login` and optional `label` |
| `join`, `leave` | Username | `group` for the supplementary group |
| `user-delete`, `group-delete` | Username or empty group | Deletion uses a separate operation |
