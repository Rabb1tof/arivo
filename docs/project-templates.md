<a id="личные-шаблоны-и-запуск-своего-кода"></a>

# Personal templates and running your own code

<!-- arivo-languages -->
**English** · [Русский](project-templates.ru.md)
<!-- /arivo-languages -->

<a id="повторная-установка"></a>

## Install another instance

1. On the source server, open **Projects → Instance → Save as template**. Name the template. Check the launch method, source, variables, volumes and resource limits. For uploaded Compose files, expand **View Compose file**.
2. Select **Save template**. The panel rechecks the release and transferable settings. If the project changed, open a fresh preview.
3. Choose the destination server and open **Projects → Templates → Mine**. Select **Deploy**. The wizard suggests an available name for a separate instance.
4. Supply new variable values. For private projects, select an authorized Git or registry connection on the destination. For external access, specify a new domain or configure port publication separately.
5. Review the settings. Compose follows the normal preview with service and variable checks on the server. Confirm launch. Arivo creates separate containers, directories and volumes. Transfer the source volume contents by [restoring a backup](backups.md).

**Contents and deletion** shows saved settings and lets you delete just the template. Existing instances keep running.

<a id="какие-данные-сохраняются"></a>

### What gets saved

- Launch method, image or Git URL, branch, relative paths, primary service and internal port. This includes CPU and memory limits, restart behavior, standard HTTP check paths and safe preset commands.
- Variable names and purpose. Supply fresh values. Connections retain hints about Git and registry addresses. Secrets, keys and authorization IDs stay behind. Keep secrets out of variable and template names.
- For Git and server files, the template stores a source reference. Upload files at the same relative path under `/srv/arivo/sources/` on every target machine. Verify the current file or repository contains no embedded secrets.
- Pasted Compose becomes a regular document with named volumes and blank variable fields. Embedded environment values and defaults become required inputs. If a custom command, compound string or extension could expose a secret, move the command into the image, use a single variable for the complex value or use Compose from Git.
- For a field name already in use, the wizard adds a number, for example `TOKEN_2`. Different values get separate fields. Multiple references to the same variable share one field even across services.
- Reenter custom app commands that could contain secrets in **Advanced** mode. Host publishing rules, privileges, old domains and volume contents stay with the original instance. For apps with special kernel, access or build requirements, use the official catalog.

The panel stores personal templates separately from the [signed catalog](catalog.md). Catalog updates and changes to the original project leave saved templates intact. To refresh one, save a new version under another name.

<a id="выбор-запуска-по-файлам-git"></a>

## Choose a launch method from Git files

Open **Projects → Deploy → From Git** and enter the repository, branch and project directory. Select **Detect from files**. Arivo reads names and limited sections of recognized files at this stage. Project commands and dependency installation run only after you submit a deployment.

Select a profile under **Launch settings**. Check the commands. **Commands and variables** opens **Advanced** mode, where you can edit commands, enter secrets and set limits. The wizard shows the results of checking required tools. For Python, Arivo checks the interpreter and, for virtual environment builds, venv. Node.js requires node and npm. .NET requires the SDK.

If a component is missing, select **Check installation**. Verify the server, versions and dependencies, then confirm. For installed components, open **Check for updates**. Only packages from configured sources appear. Compare Python, Node.js and .NET versions with project requirements. A successful tool check cannot guarantee a successful build.

| Profile | Wizard assumptions |
| --- | --- |
| Telegram or Discord bot | A bot file or corresponding library dependency. Defaults to API polling without an incoming address. |
| Background worker | A Python or Node.js script or a .NET project. Arivo sets up no public port, domain or HTTP check. |
| Python · FastAPI | The selected module contains `app`. Running requires FastAPI and Uvicorn. Check dependencies in `requirements.txt` or `pyproject.toml`. |
| Node.js | With a lockfile the wizard uses [npm ci](https://docs.npmjs.com/cli/v11/commands/npm-ci/). Check `scripts.start` or the main module path. |
| .NET | Uses the selected `.csproj` and a Release build. If the assembly and project names differ, correct the DLL path in the launch command. |
| Static site | Finds `index.html` under `public`, `dist` or the root. Copies site files to a separate directory, excluding hidden files and links. With standard deployment commands, the panel downloads [Caddy file-server](https://caddyserver.com/docs/command-line#caddy-file-server) if needed and checks its checksum. Existing proxy mode stays unchanged. Check the public file list before publishing. |

<a id="бот-без-открытого-порта"></a>

### Run a bot without an open port

Keep **API polling** selected if the bot fetches events. Add the token to environment variables under the name the app expects. Verify that the code itself listens for no incoming connections. For **Webhook** mode specify the local app port and HTTPS domain. Without a built-in proxy, confirm that you configured your own HTTPS proxy. Specify the actual event path in both the code and the bot provider. Changing the panel mode neither edits code nor registers a webhook with the provider.

<a id="api-и-mcp"></a>

## API and MCP

Presets require read access to `applications`. List examples with `node.code-profiles`. To check a specific Git source, use `node.detect` with installation permission and access to an authorized connection if needed. The `profiles` response contains commands, method, recommended port and mode. Pass selected settings in `config` for the usual `node.preview` and `node.deploy` calls. For bots or workers, set `delivery` to `polling`, `webhook` or `worker`. Use `external_https` to confirm your own HTTPS proxy.

To check required tools in advance, call `node.package-requirements` with `method=systemd` and set `runtime` to one of `python`, `python-venv`, `node` or `dotnet`. Listing and installing require separate permissions. [Install from trusted sources](system-updates.md).

For personal templates, grant read access in `applications` and `personal` for the entire source node with no official template filter. Writes and deletions require the corresponding `personal` permissions and owner confirmation. Automation receives templates only from the specified source server. Deployment on another machine requires installation permission there.

The list shows the name, original instance and variable names. To see an entry, one individual or group assignment must permit reading the source project, template list and template contents. Instance exclusions still apply after deletion. Project read permission in another group alone gives no template access.

| Operation | Parameters |
| --- | --- |
| `node.personal-preview` | Instance `id` and `release` from `runtime.release` on its card |
| `panel.personal-save` | `node`, `id`, `release`, `plan` from review, `name`, `confirm: true`, `request_id` |
| `panel.personal-templates` | Source server `node` |
| `panel.personal-template` | `node` and template `id` from the list |
| `panel.personal-delete` | `node`, template `id`, its `plan`, `confirm: true`, `request_id` |

To install, use `recipe.config` from `personal-template`. Fill in `recipe.fields` variables, required commands and connections again. For derived fields in `recipe.derived`, specify the new primary domain in `ARIVO_DOMAIN` and indicate the absence of a domain in `ARIVO_LOCAL_HTTP`. Review contents with `node.preview`. For Compose, return its `hash` in `preview` on `node.deploy`. Use a new project name and the regular creation mode without `edit` or an official template ID. Form MCP tool names by replacing periods and hyphens with underscores. See the [access guide](automation.md).
