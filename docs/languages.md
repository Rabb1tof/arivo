# Choose panel and message languages

<!-- arivo-languages -->
**English** · [Русский](languages.ru.md)
<!-- /arivo-languages -->

[All guides](README.md) · [Installation](installation.md) · [Alerts and delivery](operations.md#notification-delivery)

English is the default in builds with language support. Choose **English**, **Русский** or **Deutsch** by name. Each account and each configured destination keeps its own choice. For older builds, see the guides at the installed version’s tag.

## Before and after sign-in

On the setup or sign-in page, open the language list beside the Arivo logo. You can switch languages without losing what you typed. This choice lasts until sign-in. A public SSH invitation has its own temporary choice, even if you previously used the same tab for the panel.

After sign-in, select the current language near the bottom of the sidebar. In a collapsed sidebar, use the **Display language** icon. On a phone, open the menu first. Members without assigned servers can choose a language on the empty screen. Choose a language and wait for confirmation. The panel saves it for your account, including when you sign in on another device. If a change fails, check connectivity and choose **Try again**. A language change neither submits the current form nor confirms a pending operation.

On an upgraded installation with no saved choice, sign-in starts in English. Select **Русский** on that screen if needed, then select it in the sidebar after signing in. The account preference takes precedence over the temporary choice. Signing out clears the account view. Another person can use the same device without inheriting your language.

## Set a destination language

1. Under **Integrations**, choose a connected destination, open **Settings** and find **Message language**. You need permission to configure this destination. Changing your own display language grants no additional access.
2. Select the language for the people who will read the messages. The preview uses the draft selection and sends nothing. The settings form stays in your panel language.
3. Save the change. When changing only the language, leave the existing connection and secret fields alone. If someone else changed the configuration, reopen it and review the current destination before saving again.
4. To send a real test, select **Send test**, review the saved destination and language and confirm only if you intend to contact that recipient. Use a disposable destination for testing.

An example team keeps the owner’s panel in Russian and the operator’s panel in German. Both can read the same event while the destinations below use different languages.

| Destination | Example language | What stays the same |
|---|---|---|
| Telegram | Deutsch | Chat, selected server and slash commands such as `/status` |
| Discord | English | Webhook and destination thread |
| Email | Русский | SMTP connection, sender and recipient |
| HTTPS webhook | Deutsch | JSON fields `source`, `ts` and `message`, timestamp and idempotency key on retry |

If you change only email to English, new emails use English. A queued Russian email keeps its original body and `Message-ID` on retry. Under **Recent deliveries**, distinguish the message as sent from the status displayed in your language. Other destinations, subscriptions, schedules and the active incident stay unchanged.

## CLI, installer and API

Choose the language per invocation with `--language` or `ARIVO_LANGUAGE`. The flag takes precedence. An unsupported choice falls back to English. These help examples use a verified installer downloaded from the appropriate release and a local CLI with language support.

```sh
sh install.sh --language ru --help
arivo --language de --help
ARIVO_LANGUAGE=en arivo settings --help
```

This choice leaves panel accounts and notifications unchanged. Keep commands, flags, environment names and machine-readable output in their original form. For [API and MCP](automation.md#connect-an-agent), use one request header such as `X-Arivo-Language: de`. API key clients default to English.

## History and original text

**What’s new** and the [update history](release-channels.md) follow the current viewer. When the selected notes are missing or invalid, look for a language label on verified English notes for that exact version. If no verified description is available, check the version before proceeding. Switching languages never requests an update or changes your channel.

Arivo keeps original logs, names, paths, command output and legacy messages without a reliable translation key. Browser file pickers, passkey prompts, downloads, the operating system and programs in the terminal may use their own languages. Numbers and dates may look different. A job scheduled for 17:47 Europe/Moscow still runs at that instant.

Deutsch · [Handbücher auf Englisch für diese Version](README.md) · [Versionshinweise auf Deutsch](../CHANGELOG.de.md)
