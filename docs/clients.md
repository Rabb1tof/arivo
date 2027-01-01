<a id="клиенты-vpn-и-прокси"></a>

# VPN and proxy clients

<!-- arivo-languages -->
**English** · [Русский](clients.ru.md)
<!-- /arivo-languages -->

Open **Projects → instance → Clients**. Verify the selected server and instance. Supported templates require a running service and the `clients` permission. The card explains why a button is unavailable. You can use the built-in controls without exposing the app’s API.

Keep the dialog open until issuance returns. If it closes early, return to that instance and check the list. You cannot display a one-time secret again. Revoke unused access before issuing a replacement.

<a id="что-поддерживают-сервисы"></a>

## Service support

| Service | Access and permissions | Where to manage it |
|---|---|---|
| [Outline Server](https://github.com/OutlineFoundation/outline-server/blob/master/src/shadowbox/server/api.yml) | One key can serve multiple devices. The server administrator creates and revokes keys through the Management API. | Arivo displays key names and numbers and supports issuance and revocation. Use Outline Manager for advanced settings. |
| [Headscale](https://headscale.net/0.29.7/ref/registration/) | Users, registration invitations and registered nodes are separate. Network policies govern resource access. | Arivo uses the standard local CLI to create a user, invite one device, revoke an invitation or require a node to sign in again. |
| [WireGuard via wg-easy](https://wg-easy.github.io/wg-easy/latest/guides/clients/) | Members need client profiles. Administrators control clients, status and expiry. | In wg-easy. |
| [AmneziaWG via AWG Easy](https://github.com/YokiToki/awg-easy) | This template uses the third-party AWG Easy panel. Administrators can create, disable and remove client profiles. | In AWG Easy. |
| [3x-ui](https://github.com/MHSanaei/3x-ui/wiki) | Clients are associated with connection settings. Administrators manage expiry and traffic limits. | In the 3x-ui panel. |

You can install all five templates independently. The last three manage their own profiles. Arivo never requests their administrator password.

<a id="выдать-и-отозвать-ключ-outline"></a>

## Issue or revoke an Outline key

Reopen the list after changing the address or exposure method. Final confirmation shows the server, instance, verified address and recipient. The approval window starts at verification, which can precede the request reaching the owner.

At 1,024 entries Arivo blocks new additions. Reading and revocation continue for all entries, including older ones beyond this limit. In API and MCP, use `next_offset` from `client-list` as the `offset` of the next page. If the provider cannot return the list within the response size limit, shorten it in Outline Manager or the standard Headscale CLI.

1. Select **Issue key**. Enter a recognizable public label such as “Ivan’s laptop”. Keep passwords and tokens out of names.
2. Check the service address and recipient. Arivo warns if client ports bind to localhost. Issuing a key leaves ports unchanged.
3. Confirm. Copy the key from the result dialog and send it to the recipient over a secure channel. They must add it to the Outline app.
4. To end access, select **Revoke key** beside the intended entry. Check its name and number. Confirm that you understand the consequences for **all devices using this key**. Arivo requests the list again and checks that the entry is gone.

Management uses local HTTPS on the app server. Arivo verifies the management port binds only to `127.0.0.1`, the certificate belongs to this deployment and the container is trusted. If Outline’s persistent volume still specifies a different address or port for new keys, verify it in Outline Manager before issuing any.

<a id="подключить-устройство-к-headscale"></a>

## Connect a device to Headscale

1. If needed, select **Create user**. This creates a local Headscale account without granting Arivo or Linux access.
2. In the user row, select **Issue invitation**. From confirmation you have **10 minutes to register one device** on the specified Headscale server.
3. Send the server address and invitation to the device owner over a secure channel. Follow the [client instructions](https://headscale.net/stable/usage/getting-started/). Keep the secret out of command arguments and messages to agents.
4. After registration, refresh the list and find the device under **Nodes**. The invitation timer has no effect on a registered device’s lifetime.

**Revoke invitation** blocks further registration with that invitation. Connected devices retain access. The list may include reusable invitations created outside the panel. Revoking those also blocks future registrations.

**Disconnect node** expires its registration and requires a new sign-in. Headscale retains the device record. Other nodes and invitations stay intact. Before confirming, make sure the device is not your only route to the server. Arivo checks registration expiry with the service. Existing network connections may take time to close.

Verification covered CLI version 0.29.9 for [users](https://github.com/juanfont/headscale/blob/v0.29.9/cmd/headscale/cli/users.go), [invitations](https://github.com/juanfont/headscale/blob/v0.29.9/cmd/headscale/cli/preauthkeys.go) and [nodes](https://github.com/juanfont/headscale/blob/v0.29.9/cmd/headscale/cli/nodes.go). The executor calls the CLI inside a verified container. No external administrator key is required.

<a id="права-api-и-mcp"></a>

## Permissions, API and MCP

The node requires agent 0.17.0 or later with local `clients` permission. After an upgrade the owner can run `sudo arivo settings --enable clients` on that server. Installing with the `all` or `manual` profile includes this permission.

For `client-list` and `client-plan`, choose **Immediately** or **Disabled**. A legacy With approval rule blocks access pending review. Changes still need owner approval. Read the full directory in pages using `offset`. Use `next_offset` from the response for the next page.

Assign **VPN and proxy clients** (`clients`) only to the required server, project and instance. Opening the project card in the interface also requires read access to Apps. A remote agent must support this capability and permit management. Template restrictions and individual action exceptions still apply.

| API operation | MCP tool | Permission | Result |
|---|---|---|---|
| `node.client-list` | `node_client_list` | `read` | Lists public names, statuses, numbers and available actions. |
| `node.client-plan` | `node_client_plan` | `read` | Previews the recipient, consequences and approval deadline. |
| `node.client-user` | `node_client_user` | `change` | `add-user` creates a Headscale user. |
| `node.client-issue` | `node_client_issue` | `change` | `issue-key` issues an Outline key. `invite` creates a Headscale invitation. |
| `node.client-revoke` | `node_client_revoke` | `delete` | `revoke-key` revokes an Outline key. `expire-invite` revokes a Headscale invitation. `disconnect` expires a node’s registration. |

Writes require read access to the list and plan within the same assignment. The owner always approves API, MCP and operator requests, even in Immediate mode. **Only the approving owner sees the new value and only in the first response.** The requesting client receives status. The journal and subsequent responses omit the secret.

1. Pass `id` as `project:instance`. In MCP also pass `node`. For HTTP, use the [standard Arivo path for node operations](automation.md).
2. Send `client-plan` the `id` and `action`. For `issue-key` and `add-user` add `name`. For other actions supply `target` from the corresponding `client-list` entry. Select a `user` entry to invite or a `node` entry to disconnect.
3. For a change, call the operation specified in the plan. To the same fields add `prepared` and `plan` from the response, `confirm=true` and a new `request_id`. Plans last up to 15 minutes. Instance or client list changes require a new check.

<a id="если-действие-не-подтверждено"></a>

## If the result is unconfirmed

- After a connection failure, treat the list as unavailable. Check instance status and agent version, then repeat the read.
- Arivo refuses management if the active release, template source, container labels or image differ. Check the deployment on the project card. Unrelated containers with similar names are unsupported.
- If the response to issuance goes missing, refresh the list first. Revoke the new entry before issuing another. Avoid repeating creation under a new request ID until you know the original outcome.
