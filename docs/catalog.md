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

The catalog has a release number. Each template has a separate content revision ID. The app has its own version and exact images for each service. Editing instructions can change the revision while keeping the app version. Accepting a catalog leaves running instances untouched.

Arivo checks the index signature and each recipe signature, format, minimum executor version, platform and Compose restrictions. The executor fixes the permissions for network templates. On error, the last verified and built-in revisions remain available. The installation configuration retains its signed variant. Update older agents first. Stable panels skip prereleases.

<a id="обновить-конкретную-установку"></a>

## Update one installation

Open **Projects → Instance → Update**. The list under **Maintenance → Updates** also links to that instance.

- Compare services individually. For n8n this means the app, task runner and PostgreSQL. The card shows the tag, image content changes, volumes, variable names and system permissions. Secret values stay hidden.
- Expand **Settings, ports and disk space**. Local bindings and domains are preserved. Supply new parameter values and recalculate the plan. Arivo generates random values for new secrets.
- Apps with volumes require a [restored and verified backup](backups.md) of this installation from the last 24 hours. If missing, create one and return to the comparison.
- If the original revision is unavailable, review the previous installation’s contents. Stop on mismatched settings, changed system privileges, moved volumes or a database major version change. Prepare migration on a separate instance.
- Select **Update and verify**. A new major app version requires explicit consent. The plan lasts 15 minutes. Changes to inputs, images, backup or active release require another review.

The executor fetches the exact images and builds the entire group before stopping the old release. It verifies startup and runs the configured HTTP check. On failure it tries to start the previous version. **Rolling back images cannot restore pre-migration data.** For Plainstats, changes to the pinned build ship with Arivo updates.

<a id="api-и-mcp"></a>

## API and MCP

The [panel specification](automation.md) describes all parameters. For node methods, identify the server in the API path or the MCP tool’s `node` argument. Form tool names by prefixing `node_` and replacing hyphens with underscores. For writes, use a new UUID in `request_id`. Reuse the original UUID when repeating the same operation.

| Node operation | Area and permission | Input |
| --- | --- | --- |
| `catalog-status`, `templates` | applications · read | No parameters |
| `installed-recipe` | applications · read | Instance `id` |
| `catalog-check` | updates · change | No file, or `package` containing signed JSON |
| `catalog-apply` | updates · install | `hash` from `available.hash` in the latest status |
| `template-plan` | updates · read | `id`, optionally `values` with new settings |
| `template-apply` | updates · install | Same `id` and `values`, `approval` object containing `plan` and `expires` from review, `confirm`, optionally `major` and `reviewed_legacy` |

Delegated application requires an owner decision. Access to the full schema grants no permissions.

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
