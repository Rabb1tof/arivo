<a id="доступ-ssh"></a>

# SSH access

<!-- arivo-languages -->
**English** · [Русский](ssh.ru.md)
<!-- /arivo-languages -->

**Servers → SSH access** shows sign-in methods for the selected machine. From the user card, issue a key, check sign-in rules, change a password or inspect sessions. For access to the panel itself, use [the Arivo team settings](accounts.md). Private repositories require a [separate Git connection](deploy.md#private-repositories-and-images).

![Configuration check and SSH users on a demo server](ssh.png)

*Russian interface from an earlier build.*

[Preparation](#prepare-the-server) · [Keys](#issue-a-key) · [Invitations](#invite-a-colleague) · [Password](#password-sign-in) · [Second factor](#second-factor) · [Terminal](#terminal) · [Diagnostics](#if-you-cannot-sign-in)

<a id="подготовка-сервера"></a>

## Prepare the server

1. Update the panel and selected agent to version 0.19 or later. Remote servers must allow management. Check [local permissions](server-permissions.md) with `sudo arivo settings --show`. To change settings from the panel, you need owner rights, HTTPS and `ssh-admin` on the selected node. The local administrator can enable it with `sudo arivo settings --enable ssh-admin`. General settings support standard OpenSSH 8.9 or later on Debian and Ubuntu. Issuing temporary keys with UTC expiry requires [OpenSSH 9.1](https://www.openssh.org/txt/release-9.1) or later. On 9.0, you can still revoke previously issued keys.
2. Make sure you have an independent recovery console. Sign in with a permanent key for an administrator with sudo or root privileges. Keep this session open throughout verification.
3. Open **Servers → SSH access → Check configuration**. If the Arivo key source is missing, select **Set up SSH**. Verify the server, proposed changes and administrator username. Manually installed keys stay in place.
4. After selecting **Apply for 3 minutes**, sign in from a new window with that administrator’s key. Copy the command from the panel and verify the IP and port. Reusing an existing SSH connection cannot verify a new sign-in. Select **Check sign-in**, then **Save settings**.

Other server changes may be temporarily unavailable during verification. **Restore previous settings** cancels the attempt. Without confirmation, the server rolls back automatically after 180 seconds, even if it loses contact with the panel. Check the result after reconnecting. If the status is unclear, leave the backup session open and use the recovery console.

If `ssh.service` stopped during verification, the timer restores the SSH and PAM files and leaves the service stopped. Check the service status from the server console after a failure.

**If root is the only account**, select **Configure SSH**. You can fill out the form before connecting. By verification time, keep a root session open using an unrestricted permanent key from the user’s primary key file. The journal and session must confirm this sign-in. Saving requires a second connection. You cannot lock out the account performing verification. Before disabling root access, verify a separate sudo administrator login and select it for confirmation. Connecting the Arivo key source through root and setting up a second factor are separate operations. The second factor requires an independent non-root administrator.

With custom key sources, external user directories or custom PAM or SSH rules, the panel may allow viewing only. [Manual preparation and temporary keys](infrastructure-ssh.md#temporary-linux-access) remain a separate workflow.

<a id="выдать-ключ"></a>

## Issue a key

1. Select the server at the top of the menu. Open **Servers → Linux users** and select **Add SSH key** beside the intended user. For a new user, enable Bash and choose **Add an SSH key after creation**. Check the permissions of their [primary and supplementary groups](accounts.md#linux-users).
2. Before adding the first key, the panel may ask you to [prepare SSH](#prepare-the-server). The key form opens once you verify independent access. Enter a name such as “My laptop”. Paste a single line from `~/.ssh/id_ed25519.pub` or upload your `.pub` file. You can also select a key from a profile or invitation. Keep the file without the `.pub` extension on your device.
3. On your own device, you can select **Create on this device**. Download the private key and store it securely. It has no passphrase, and you cannot download it again. For a colleague, send an invitation so they can generate a key pair on their own device. Only the public part reaches the server.
4. Choose an expiry. Leaving the address field blank allows connections from any address. To restrict access, enter comma-separated addresses or subnets, such as `192.0.2.34, 2001:db8:1::/64`. Account for the external address of a VPN or NAT.
5. Check the recipient, Linux username, fingerprint, addresses, expiry and independent sign-in method. Confirm separately if the key will never expire. Test access in a second window.

![Public key for a Linux user, expiry and backup sign-in](ssh-key.png)

<a id="какую-команду-скопировать"></a>

### Which command to copy

**Server sign-in** shows the IP address of a network interface on the selected node. The server list may use any display name. If the server is behind NAT or has multiple addresses, expand **Change IP address or port** and enter an address and port reachable from your device. This changes only the command text. Fill in any missing address or port before copying. Arivo uses no external IP lookup services.

On Linux and macOS, set permissions on the downloaded file and specify its path. This example assumes SSH listens on the standard port 22. Replace the sample values with your own.

```sh
chmod 600 ~/.ssh/maria-arivo-ed25519
ssh -i ~/.ssh/maria-arivo-ed25519 maria@192.0.2.10
```

On Windows you can use OpenSSH in PowerShell. Store the private file in a directory accessible only to your account. For a custom port, add `-p` followed by the number on the server card.

**Replace** adds a new key. After verifying sign-in with it, select **Revoke** on the old key. Revocation and expiry block new connections with that key. Close existing sessions separately. You can identify manually added key files by fingerprint.

For backup access, choose an administrator with an independent permanent key. Before applying the change, Arivo rechecks the port, user and group permissions, available algorithms and sign-in method. If backup access requires an extra factor or the server cannot confirm the rules unambiguously, choose another administrator. Verify access from your own device with a separate connection.

<a id="пригласить-коллегу"></a>

## Invite a colleague

On the account card, select **Invite by link**. The link accepts one public key within 15 minutes. Share it directly with the recipient. They can generate a key locally or submit an existing public key. Opening the link alone grants no access.

After receiving the key, open the invitation, verify the fingerprint with your colleague through an independent channel and confirm issuance for the selected server. To reuse a key, a member can open **Settings → Access → My SSH keys**. The owner approves each assignment separately.

When replacing a profile key, choose another key belonging to the same person. Issue access separately for a different recipient. The old key’s assignment history remains until revocation.

<a id="отозвать-доступ-на-нескольких-серверах"></a>

### Revoke access on multiple servers

Open **SSH access → Issued keys**. Select a person, then choose keys and a backup sign-in on each machine. The panel checks the assignments and shows which it can confirm. Review the final list before applying. If disconnected, check the status on each affected node before considering whether to repeat issuance or revocation.

After confirmation, you can close the dialog or navigate elsewhere. Keep the tab open. In **Issued keys**, you can stop further commands and see the result for each key. If a response goes missing, the panel checks the state without repeating the revocation. Dispatch stops if it cannot confirm the result. The summary distinguishes revoked keys, pending checks and unsent commands.

If connectivity drops after issuing, replacing or revoking a key, select **Check against server** under **Verification required**. The panel only reads keys for the selected username. For an ambiguous result, verify the server, username and fingerprint manually. **I checked manually…** dismisses the reminder and leaves server keys unchanged.

The list covers keys associated with profiles and invitations. Check manually pasted keys, other sign-in methods, existing connections, the Linux account and Arivo membership separately. Removing a team member or a key from a profile **does not revoke previously issued SSH access**.

<a id="вход-по-паролю"></a>

## Password sign-in

A regular user created through Arivo has two separate actions.

| Control | Result |
| --- | --- |
| **Linux password → Set or change** | Changes the system password. Other services may use it too. You cannot restore the old value. |
| **Password sign-in → Edit** | Allows or denies SSH password sign-in for the selected username, or restores the general rule. The password stays the same. |

For the general rule, select **Configure SSH** on the server card. Enabling it server-wide may affect other accounts with passwords. Use the individual card for a single person. You can restrict root to keys or disable root sign-in. Verification never opens root password access.

The same dialog lets you list users and groups. A nonempty allowlist excludes everyone else.

<a id="выбрать-способы-входа"></a>

### Choose sign-in methods

In **SSH access → Configure SSH**, select **Password sign-in by default** or **Sign in with a key**. Make each change to key sign-in separately. Keep the current session open and verify recovery console access. Enter your password only in your own SSH client.

- With `AuthenticationMethods publickey`, setting `PasswordAuthentication yes` alone is insufficient. To allow passwords for regular users, explicitly confirm replacing the key requirement. The general rule will allow a key or password. Other methods, including keyboard-interactive, GSSAPI and host-based access, stay off. Keep root restricted to keys or disable its access.
- Before disabling keys, allow password sign-in for a separate sudo administrator and test it. Leave that connection open, select **Sign in with a key → Deny** and specify the same administrator. Once applied, sign in again with the password. When reenabling keys, first verify that password sign-in still works. Verify a fresh connection using a permanent key before disabling passwords.
- Disabling keys affects the entire server. Key files stay in place. Users without permission for password sign-in lose access. If the sole option is a root key, you cannot disable all keys. An active Arivo second factor requires keys.
- In PuTTY, start a new independent connection. For a password test, avoid saved keys and Pageant for that sign-in. In OpenSSH, use the command on the card. A reused session, different account or different method cannot confirm the trial change.

Complex `AuthenticationMethods` chains and third-party `Match` blocks need manual configuration. Select the user and check the rules. Update an older agent and its executor to the panel version.

<a id="сменить-порт-ssh"></a>

## Change the SSH port

1. Open the provider’s recovery console. Separately sign in over SSH on the current port and leave the session open. Check the rules for the new TCP port on both the server and the provider network. Keep the old port allowed through confirmation.
2. In **SSH access → Configure SSH**, specify the new **SSH TCP port** and the administrator who will verify access. Select **Review changes**. Check the server, file and both port numbers. With UFW on, you need an explicit allow rule for the address of your active connection. With UFW off or absent, check the network rules manually. The panel cannot confirm external access.
3. Confirm that you checked the network and have console access. Select **Apply for 3 minutes**. For standard `ssh.socket` with the OpenSSH generator, the panel reloads systemd settings, checks the port and addresses, then restarts the socket and service. New connections may briefly be unavailable. A regular `ssh.service` needs only a configuration reload.
4. In a separate PuTTY window, enter the new port and sign in again as the same administrator. Keep both connections open. Select **Check sign-in → Save settings**. If the new port is unreachable, select **Restore previous settings** or await automatic rollback. If another process changed the files, inspect them from the console.
5. Check the port in **SSH protection**. Review the old port’s allow rule only after successful sign-in. Adjust UFW, provider firewall and Fail2ban rules separately.

If `sshd_config` or an included `sshd_config.d/*.conf` file specifies a single numeric `Port`, Arivo changes only its value. For the default port without an explicit directive, Arivo adds a block to the main file. Multiple ports, a custom `ListenAddress`, nonstandard sockets or unconfirmed service state require manual review. The panel explains why. Editing the address or port in the SSH client instructions changes only the suggested connection command.

<a id="второй-фактор"></a>

## Second factor

Prepare separate backup access for an administrator. On the user card, open **Second factor → Set up**. For an authenticator app, the user must sign in with their own permanent key and set up codes in their account. If the module is missing, open the installation of `libpam-google-authenticator` in the panel and review the package plan.

Follow the card’s instructions. The user runs the secret generation command themselves without sudo. Never send the secret, QR code or recovery codes through chat, APIs or logs. A new sign-in requires a key, Linux password and one-time code. The alternative for a compatible hardware key requires user verification on the device. Arivo leaves existing third-party arrangements intact.

After applying, start two new sessions, one as the protected user and one as the independent administrator. Keep both open until confirmation. Disabling a factor configured through Arivo also requires verification and includes a rollback window.

<a id="терминал"></a>

## Terminal

Open **Servers → SSH access → Web terminal** or select **Web terminal** beside the intended user. Sign-in requires HTTPS, `ssh-terminal` and a regular Arivo-created Linux account with Bash enabled. Root cannot use the web terminal.

**Set Linux password** indicates the user has no password set through the panel. SSH may separately disable password sign-in. Check the rules for this user. Enabling password access may also affect external connections. Use your own SSH client on servers that require a key or second factor.

The SSH client connects to the selected server’s local sshd. Arivo verifies the host key. Enter the password at the OpenSSH prompt. Input and output pass through the panel and agent. Arivo logs when the client opens and closes. Linux audit policies and command history still apply.

Sessions last up to 20 minutes and close after five minutes without input. Signing out of Arivo closes that session’s terminal. If the panel and terminal exchange no data for more than 30 seconds, the connection closes. Use regular tasks for long operations. The web terminal cannot connect to arbitrary addresses or send private keys to the server.

<a id="если-войти-не-удаётся"></a>

## If you cannot sign in

On the card, select **Check SSH rules**. This diagnoses settings without a password or authentication attempt. OpenSSH can apply different rules depending on the connecting address.

- **From my address** uses the IP the panel sees. A VPN, proxy or tunnel can cause SSH to see a different address.
- **From the Arivo web terminal** checks a local connection from `127.0.0.1` on the selected machine.
- **From another IP address** helps you check a colleague’s connection. Enter their network’s outgoing IP and the server’s SSH port.

Expand the destination address only for `Match LocalAddress` rules. The result shows settings and recent events. Verify external reachability with a real connection from the intended device.

| Observation | What to check |
| --- | --- |
| No matching user | System account, permitted shell and [primary Linux group](accounts.md) |
| Password set but sign-in denied | General SSH rule, user exception, PAM and second factor |
| Server cannot see the new sign-in | Same username, independent connection without session reuse, current boot journal and permanent key |
| No journal entry | Network rules, NAT, journal availability, selected server and time |
| Key source changed | Review SSH configuration and manual entries. Preserve unfamiliar keys. |

<a id="защита-и-уведомления"></a>

### Protection and notifications

Open the bell and expand **SSH notifications**. The count shows how many servers have at least one check active. Each node shows selected events, delivery destination and the latest check result. Select **Configure** beside the intended server. The main panel keeps the current server selected. The same settings appear in **SSH access → SSH notifications**, even without Fail2ban.

Checks are off initially. For each node, the owner decides whether Arivo may read the journal and show sign-in details in the panel. Enabling checks on the panel host leaves agent settings unchanged. Configuration requires HTTPS, management mode and `ssh-protection` on the target server. External delivery has a separate switch. A monitoring-only agent never reads the sign-in journal. If a node is temporarily offline, you can still disable active notifications under the bell.

To see every new sign-in, enable **Check events on this server** and **Every successful sign-in with the username**. Select **Save selection**. Without the second switch, Arivo groups repeated root sign-ins from one IP for 10 minutes. Selecting only key expiry produces no successful sign-in alerts.

**SSH access → Open SSH protection** contains Fail2ban and notification settings. Installing a missing package requires OS package permissions. Check the selected rule, addresses and ban duration. Several people may share a public IP. Custom configurations allow viewing only.

In **SSH protection**, compare the port where the SSH service or `ssh.socket` accepts connections, the port reported by `sshd -T` and the TCP port used by the Fail2ban action. A service name of `ssh` in the rule means the value returned by `getent services ssh/tcp`. Many systems return 22. Package installation may retain that name in the system rule and miss an earlier port change. Matching ports alone cannot prove that a particular ban worked.

If SSH has one verified port, such as 2205, and the rule specifies another, check `[sshd]`. For a standard single-port action, the administrator can set an override in `/etc/fail2ban/jail.d/sshd.local` without overwriting other settings. [File processing order](https://manpages.debian.org/bookworm/fail2ban/jail.conf.5.en.html) affects the result.

```ini
[sshd]
port = 2205
```

Keep backup console access. Check configuration with `sudo fail2ban-client -t`. After applying it on the server, select **Refresh** and verify the actual action. For custom actions, multiple ports, discrepancies between the socket and configuration, or an unclear cause, stop and inspect the settings manually. For the older `iptables-multiport` variant in Fail2ban 0.11.2, Arivo shows the port if it recognizes the action template. If the action checks only for the chain’s existence without verifying the port, manage bans directly on the server. Opening the dialog leaves files and network rules untouched. Until the port is confirmed, the panel disables new bans and stricter rules. For a supported rule you can still lift an existing ban.

A verified empty list means the `sshd` rule currently blocks no addresses. If the list is unreadable, the panel omits the count. Changing the rule requires a verifiable standard `nftables` or `iptables` configuration with one SSH TCP port, known exclusions and fixed duration. The server administrator manages all-port actions, multiple actions and custom scripts. Check with `fail2ban-client status sshd` and `fail2ban-client get sshd actions` on the selected machine.

In notification settings, select sign-ins from a new IP or as root, five failures from one IP within 10 minutes, and Arivo key expiry independently. Enabling checks accounts for known addresses without sending old events. For external delivery, review urgent message recipients and enable sending separately. They see the time, IP, server and, when configured, username. Failed attempts never disclose attempted usernames.

The five-failure threshold includes individual OpenSSH rejections and completed attempts with an unknown user. If a connection closes before sign-in with no separate rejection, the panel counts one attempt when the journal identifies an unknown user. A closure alone does not count. For a remote server, update the agent too.

For each IP, Arivo records the threshold at most once per 10 minutes of event time. If the journal shows two such series 20 minutes apart after a gap, the summary includes both. A new recipient sees only series that began after their addition.

The panel requests sign-in events roughly every 10 seconds. An open owner tab with sign-in notifications enabled checks for new events every 5 seconds. The bell uses the device’s time zone. Expiry-only checks run once a minute. External delivery and server outages can add delays. After read failures, Arivo tracks the last successful journal and key checks separately. Saving again preserves unread events in categories already enabled. Each request can retrieve up to 1,024 latest journal entries within a day. If part of the interval cannot be recovered, the panel warns of a possible gap.

The general journal, user history and SSH diagnostics show recent events within their separate limits. Under heavy load, these lists may cover less than a day. The `partial` flag applies to an individual notification poll of up to 1,024 lines.

[← All guides](README.md) · [Server permissions](server-permissions.md) · [Temporary access via API and MCP](infrastructure-ssh.md#api-and-mcp)
