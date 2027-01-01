<a id="шаблоны-и-обновление-приложений"></a>

# Templates and app updates

<!-- arivo-languages -->
**English** · [Русский](catalog.ru.md)
<!-- /arivo-languages -->

<a id="получить-новую-редакцию-каталога"></a>

## Get a new catalog revision

1. Select the server and open **Projects → Templates → Catalog status**.
2. Select **Check now**. If the server cannot reach GitHub, download the signed catalog from [Arivo releases](https://github.com/Rabb1tof/arivo/releases) and open **Upload without GitHub access**. Installations with Headscale and AdGuard Home from 0.16.0-rc.1 can use `arivo-catalog-network.json`. For releases starting at 0.7.0-rc.1 and older installations, use `arivo-catalog.json`.
3. Review the changed templates. Choose **Apply catalog** to use them for new installations on this server.
4. For automatic checks, choose **Schedule**. Configure external recipients in **Integrations → Alerts → Updates**. The built-in bell also works without an external channel.

Since 0.10.0, the panel retries reads up to twice on a temporary network failure or HTTP 502–504. The overall request limit is 50 seconds. Access denial, rate limiting, invalid signatures and oversized files trigger no retries. Errors preserve the active revision. Arivo downloads the release list and catalog file separately, so messages identify the check stage. If the GitHub file checksum matches the local copy, Arivo skips the download. It still verifies the saved copy’s signature and compatibility.

The catalog has a release number. Each recipe has a content hash and a template version. Each instance keeps the recipe it used, any explicit tag choice and the exact images of each release. An edit to the instructions can change the recipe hash while the images stay the same. **Applying a catalog leaves running instances untouched.**

Arivo checks the index signature and each recipe signature, format, minimum executor version, platform and Compose restrictions. The executor fixes the permissions for network templates. On error, the last verified and built-in revisions remain available. Stable panels skip prereleases.

<a id="обновить-конкретную-установку"></a>

## Update one installation

Select the server, open **Projects** and choose the running instance. Check **Current tag** and the installed image. On an older installation, choose **Check for updates** to inspect the saved images. An unknown app version means Arivo could not verify it independently. A template version, tag or digest alone cannot establish the version running inside the app.

1. Choose **Check for updates** or open the [offer in Maintenance](maintenance.md#available-updates). If two instances use `1.2.3` and the publisher adds a compatible `1.2.4`, choose **Review 1.2.4** for just one of them. A catalog change is unnecessary.
2. To choose another tag yourself, select **Change tag** even if no update was found. Enter the tag and select **Review image change**. To check for new content behind the same tag, enter the current tag. This path uses the installed recipe and checks the [whole linked group](templates.md#image-tags).
3. Compare the old and new images for each service. Review downtime and any blockers. A change to a new major version or an unknown version requires individual confirmation. If the original template revision is missing, verify the old service configuration before confirming.
4. For a replacement involving persistent volumes, Arivo requires a [verified backup](backups.md) of this installation created within the last 24 hours. If missing, use **Create and verify backup**, then review the plan again.
5. Choose **Update and verify** to install. If changing the tag keeps all image IDs, choose **Save tag without restarting**. This only records the choice and requires no new backup. Closing the review keeps both instances unchanged.

The plan lasts 15 minutes. A different target digest, active release, setting or backup requires a new review. The executor prepares the approved images for the target platform before stopping the old release. It verifies startup and runs the configured HTTP check. Check the version inside the app and complete any required in-app upgrade there.

If the connection drops, check the original task in **Operations** and the instance state before making another request. On startup failure Arivo tries to restore the previous release. **Roll back release** restores that release’s image selection and images. A database or file migration may still require restoring the backup. A manual rollback of Arivo itself to a build older than 0.20 is blocked while a current or previous app release uses an explicit tag.

<a id="сравнение-с-каталогом"></a>

### Compare with catalog

To change the recipe, open **Compare with catalog** from the tag dialog. Older agents and templates with a required image pin use **Update** on the instance. Review **Settings, ports and disk space**. Compare service permissions, volumes, domains, bindings and variable names. Supply new settings and select **Recalculate plan**. Arivo generates new secrets where required and keeps existing values hidden.

Arivo retains an explicit tag if it is compatible with the new recipe. If the repository, permissions, storage or required image versions conflict, keep the current release and plan the migration separately. A catalog comparison can also find a new digest under an existing tag. Always check the proposed images before confirming.

<a id="api-и-mcp"></a>

## API and MCP

Use the [control API](automation.md#call-the-api-directly) with `POST /api/v1/control/nodes/{node}/{action}`. For MCP, supply `node`, prefix the action with `node_` and replace hyphens with underscores. Check the target’s `template_image_tags` flag in `GET /api/v1/control/capabilities` or MCP `capabilities`. Check `template_images.enabled` on the recipe too. If support is missing, use the existing catalog flow or update the agent and executor. A request specifying a tag must reach a compatible node.

| Node operation | Area and permission | Input |
| --- | --- | --- |
| `catalog-status`, `templates` | applications · read | No parameters |
| `installed-recipe`, `project-version` | applications · read | Instance `id` |
| `catalog-check` | updates · change | No file, or `package` containing signed JSON |
| `catalog-apply` | updates · install | `hash` from `available.hash` in the latest status |
| `preview`, `deploy` | applications · install | New instance `config` with optional `config.image_tag`. For deployment, include the preview’s `hash` in `preview`. |
| `template-plan` | updates · read | Instance `id` and top-level `image_tag` for images only. For a catalog comparison omit `image_tag` and supply any new settings in `values`. |
| `template-apply` | updates · install | Same inputs as the plan, plus `approval` and `request_id`. |

For a new installation, inspect `catalog_tag`, `latest` and `services` inside `template_images` in the template listing. Send a literal tag in `config.image_tag` to opt in. Omitting it keeps the catalog default. Check each `template_pins` entry for the service, reference, platform manifest and image configuration digest. Send the unchanged configuration and the returned preview hash. The recipe’s `template_hash` alone cannot approve a tagged installation.

For an existing instance, compare `template_images.selected_tag` and `template_images.app_digest` with `tag_offers` from `project-version` or a catalog comparison. If `tag_offers.incomplete` is `true`, the registry check may have missed a version. Call `node_template_plan` with the server in `node`, the instance in `id` and the chosen tag in `image_tag`. Never substitute an empty tag, a repository URL or a digest for the tag.

If a newer recipe cannot keep the selected tag, the catalog comparison shows a blocker. Offers still refer to the installed recipe. If the comparison sets `tag_offers.moved` to `true`, request a separate plan with the same tag to review new images behind it.

Check `proposed_tag`, `services`, `selection_only` and `blocked`. Send `node_template_apply` only for an unblocked change. Copy `plan` and `expires` into `approval` and set `confirm` to `true`. When the corresponding checks require it, explicitly approve `major`, `unknown_version` or `reviewed_legacy` in that object.

Delegated tagged deployment requires `preview` and `deploy` under one grant. For every delegated `template-apply`, the same grant must allow reading `template-plan` on that server and instance. Template restrictions and local policy still apply. The owner reviews the requested images and decides whether to approve.

Use a new UUID in `request_id` for each write. If the reply is lost, check `GET /api/v1/control/operations/{id}` or pass the original UUID as `id` to MCP `operation_result`. For a pending decision keep the returned `operation_id`. Check the outcome, release and saved tag before considering another operation. Repeating identical inputs with the original UUID reads the existing receipt.

<a id="сетевые-шаблоны-через-api-и-mcp"></a>

### Network templates via API and MCP

To list templates, request `node.templates` in `applications`. Both `node.preview` and `node.deploy` require app installation permission. Template restrictions treat `headscale` and `adguard-home` independently. The following examples show `config` parameters. First get a plan with `preview`. For launch, return its `hash` in `preview` and pass a new UUID in `request_id`.

- **Headscale** requires `method: compose`, `template: headscale`, `source: templates/headscale/compose.yaml`, `service: app`, `port: 8080` and one domain in `domains`. Verify certificate and readiness with `node.verify-instance` and the active instance’s `id` and `release`. This requires app read access.
- **AdGuard Home** also requires `network` read access over the entire selected server. Call `node.dns-options` for `interfaces` and exclude addresses marked `tcp_busy` or `udp_busy`. When editing, pass the instance `id`. Specify `template: adguard-home`, `source: templates/adguard-home/compose.yaml`, `method: compose`, `service: app`, `port: 3000`, an available local `bind` of 1024 or higher and the sample `dns`. For the first installation, supply `env.ADMIN_PASSWORD` through the client’s secure storage. Use 16–72 Latin letters, digits, hyphens or underscores. Delegated binding changes require owner approval in the panel.

```json
{
  "dns": {
    "interface": "wg0",
    "address": "10.70.0.1",
    "clients": ["10.70.0.2", "10.80.0.0/24"],
    "confirm": true
  }
}
```

For MCP use `node_templates`, `node_dns_options`, `node_preview`, `node_deploy` and `node_verify_instance` with the `node` argument. Keep secrets out of the agent conversation. You can finish installation in the panel to set the initial password.

<a id="сопровождение-каталога"></a>

## Maintain the catalog

Regular and standalone catalog releases sign two indexes. `arivo-catalog.json` retains compatible recipes. The full `arivo-catalog-network.json` also contains network recipes requiring at least 0.16.0-rc.1. Its revision number is one higher so updated panels detect the full revision even after accepting the compatible one. Until a new revision is published, the compatible file remains available. A failed download verification preserves the old catalog. Network recipes pin all service images. The executor sets bindings and permissions.

The [image check](../.github/workflows/template-updates.yml) supports two modes.

1. **Report only.** Pushing changes to the catalog or its checks to `main` or `integration/roadmap` checks current image versions. To rerun unchanged code, push the working revision to a fresh branch named `catalog-check/<name>`. Review the Actions summary. If updates exist, download `arivo-catalog-proposal` with the proposed patch and report. This check creates no repository changes or PRs.
2. **Propose updates** runs on Tuesdays at 03:41 UTC or manually on the default branch. [GitHub schedules run only for workflows on the default branch](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#schedule). Scheduled operation requires both workflows there. Check repository settings for permission allowing GitHub Actions to create PRs. Manual runs on other branches produce only a report.

The image check has read-only access. A separate job accepts patches only for regular files of existing recipes. Another job, without checking out source, verifies the PR number, commit ID and bot branch. It [requests CI explicitly](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow) to avoid relying on another push event with `GITHUB_TOKEN`. Before merging, open the **Arivo CI gate** result and verify it names the current merge revision. To rerun in Actions on the bot branch, choose **Arivo CI** and pass the PR number in `catalog_pr`.

The check uses only public sources listed in the [script](../tests/catalog_updates.py). For n8n and Immich it selects common tags for related components. Image variants and existing constraints are preserved. Changed versions are pinned by digest. New major versions are flagged for a separate decision. The write-enabled job accepts only edits to existing `templates/<id>/compose.yaml` files with their file type intact. An open grouped PR is not duplicated.

Changed recipes are validated through Docker Compose. On x86_64 they run in an isolated network and are recreated with volume data checks. For ARM64 the check compares app images with published manifests. Native panel installation is tested separately on both architectures. A failed check blocks publication.

For a new template, add `compose.yaml` and register it in `RECIPES` for the test project generator and built-in version. Users with a compatible executor need only the new signed catalog. Additional privileges or a new source build require separate executor support.

After review and merge, you can publish the catalog separately by pushing a tag such as `catalog-20261227.1` on the verified commit. Choose a commit timestamp later than the published catalog’s. Panel version tags also include the catalog. Only the tag publishing job gets the `release` environment key. Standalone releases are marked prereleases and leave Latest unchanged. The internal revision is the commit timestamp in seconds. The `arivo.catalog.v1` schema lists signed `arivo.recipe.v1` documents. The Ed25519 signature covers the exact UTF-8 bytes of `payload`.
