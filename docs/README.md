<a id="документация-arivo"></a>

# Arivo documentation

<!-- arivo-languages -->
**English** · [Русский](README.ru.md)
<!-- /arivo-languages -->

[Home](../README.md) · [What’s new](../CHANGELOG.md) · [Roadmap](roadmap.md) · [Releases](https://github.com/Rabb1tof/arivo/releases)

These guides cover **prerelease 0.20.0-rc.2**. [Check the upgrade steps and rollback limits](release-channels.md#upgrade-to-0200-rc2). To read the guides for your installed build, select the matching tag on GitHub. You can find the build number in **About**.

[Panel, notification and command languages](languages.md) · [Add a language](add-language.md)

<a id="с-чего-начать"></a>

## Get started

1. [Install the panel and create the owner](installation.md). Set up a sign-in address and keep the SSH command.
2. [Choose server capabilities](server-permissions.md). The local administrator can grant additional permissions.
3. [Deploy an app](deploy.md) or [choose a template](templates.md). You can run a prebuilt image without a repository.
4. [Configure backups and test a restore](backups.md). Store the destination details separately from the server.

<a id="где-найти-действие"></a>

## Find an action

| Task | Where to go in the panel |
| --- | --- |
| Choose a machine | Open the list at the top of the sidebar. On a phone, open the menu |
| Add a server or check agent connections | [Servers](servers.md) |
| Create a local group or user | [Servers → Linux groups or Linux users](accounts.md#linux-users) |
| Grant a colleague access to Arivo | [Settings → Access → Arivo users and groups](accounts.md) |
| Issue a key, change a password or investigate denied access | [Servers → SSH access](ssh.md) |
| Invite an Outline or Headscale client | [Projects → Instance → Clients](clients.md) |
| Link a running Compose project | [Services → Containers → Group by project](operations.md#link-external-compose) |
| Install an Arivo update | [About → Updates · Panel and agents](release-channels.md) |
| Connect an automation agent | [Settings → Access → API and MCP keys](automation.md) |
| Inspect incoming HTTP requests | [Log → Requests](maintenance.md#request-log) |
| Check disks or install SMART | [Maintenance → Disks and cleanup](services-storage.md) |
| Select logs and files to clean up | [Disks and cleanup → Configure cleanup](services-storage.md#selective-cleanup) |
| Limit container log size | [Services → Containers → Log retention](deploy.md#docker-and-compose-log-rotation) |
| Open a terminal | [Servers → SSH access → Web terminal](ssh.md#terminal) |
| Update the OS or an app library | [Maintenance → Updates](system-updates.md) · [App dependencies](diagnostics.md) |

<a id="приложения-и-сеть"></a>

## Apps and networking

- [GitHub, GitLab, Gitea, Forgejo and private images](deploy.md#private-repositories-and-images) · [Deploy without Git](deploy.md#deploy-without-git)
- [App templates](templates.md) · [Custom templates and launch profiles](project-templates.md) · [Catalog updates](catalog.md)
- [Proxies by server](proxy.md) · [Domains and HTTPS](domains.md) · [Ports and UFW](ports.md)
- [Dependency map and temporary SSH](infrastructure-ssh.md) · [Transfer an app to another server](migration.md)

<a id="обслуживание-и-восстановление"></a>

## Maintenance and recovery

- [Server health and alerts](operations.md) · [Tasks and request logs](maintenance.md)
- [Manage services and disks](services-storage.md) · [Profiles, rules and automation](workflows.md)
- [Instance checks and diagnostics](diagnostics.md) · [Interrupted deployments and removal](deploy-recovery.md)
- [Update or roll back the panel](release-channels.md) · [Recovery commands](operations.md#update-and-recovery) · [Remove Arivo and keep your apps](operations.md#removal)

<a id="для-разработчиков"></a>

## For developers

[Build](development.md) · [Test map](../tests/README.md) · [Proxy lab](proxy-testing.md) · [ACME test certificates](proxy-acme.md) · [Upgrade to 0.20.0-rc.2](release-channels.md#upgrade-to-0200-rc2) · [Upgrade to 0.19.0-rc.1](review-0.19-rc1.md) · [Upgrade to 0.18.1-rc.2](review-0.18.1-rc2.md) · [Upgrade to 0.18.1-rc.1](review-0.18.1.md) · [Upgrade to 0.18.0-rc.2](review-0.18-rc2.md) · [Checks for 0.18.0-rc.1](review-0.18.md) · [0.17 review](review-0.17.md) · [Roadmap by version](roadmap.md)

[Contribute](../CONTRIBUTING.md) · [Private security reporting](../SECURITY.md) · [Issues and reviews](agent-workflow.md) · [Interface writing](ux-writing.md) · [Safe operations](safe-operations.md) · [Testing and CI](testing-ci.md)

[Language inventory and terminology](localization-inventory.md) · [Acceptance for #182–187](acceptance-182-187.md) · [Localization acceptance](acceptance-188.md)
