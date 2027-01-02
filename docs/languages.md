# Choose panel and message languages

<!-- arivo-languages -->
**English** · [Русский](languages.ru.md)
<!-- /arivo-languages -->

[All guides](README.md) · [Installation](installation.md) · [Alerts and delivery](operations.md#notification-delivery)

English is the default in builds with language support. Choose **English**, **Русский** or **Deutsch** by name. Each account and each configured destination keeps its own choice. For older builds, see the guides at the installed version’s tag.

## Before and after sign-in

On the setup or sign-in page, open the language list beside the Arivo logo. The browser remembers the selected language for this panel address, including after signing out, reloading or restarting the browser. Other open tabs at the same address switch without submitting forms or losing drafts. A public SSH invitation has its own temporary language and leaves your saved choice unchanged.

If you explicitly choose a language on the sign-in page, Arivo saves it to your account after you successfully sign in **in that tab**. Reloading the sign-in page preserves the choice. If you sign in without making a new choice, your account preference takes priority. Another tab can update the visible language without writing to your account. When several people share a browser, the sign-in screen can show the last language used there.

After sign-in, select the current language near the bottom of the sidebar. In a collapsed sidebar, use the **Display language** icon. On a phone, open the menu first. Members without assigned servers can choose a language on the empty screen. Choose a language and wait for confirmation. The panel saves it for your account, including when you sign in on another device. If a change fails, check connectivity and choose **Try again**. A language change neither submits the current form nor confirms a pending operation.

A browser with no supported saved language starts in English. Arivo keeps only language tags for these preferences in browser storage. If browser storage is blocked, the current page still works and the account can retain its choice. If saving the language after sign-in fails, you stay signed in. Open **Display language** and select **Try again**.

<a id="set-a-destination-language"></a>

## Set a destination language and time zone

1. Open **Integrations**, choose a connected destination and select **Settings**. You need permission to configure this destination.
2. Select **Message language** and **Message time zone** independently. The preview shows the draft in the recipient’s language and sends nothing. The form stays in your panel language.
3. Save the settings. Leave connection and secret fields unchanged when editing these preferences. If another person saved changes first, reopen the settings and verify the current recipient.
4. To check delivery, choose a test destination you control. Select **Send test**, review the saved recipient, language and time zone, then confirm to send a real message.

As of 0.20.0-rc.3, the selected zone applies to new messages and charts. **Original times (UTC or MSK)** preserves the previous behavior, including UTC for SSH alerts and Moscow time for daily summaries. Changing the display zone leaves send times and job schedules unchanged.

| Destination | Example language | Example time zone | What stays the same |
|---|---|---|---|
| Telegram | Deutsch | `Europe/Berlin` | Chat, selected server and commands such as `/status` |
| Discord | English | `UTC` | Webhook and destination thread |
| Email | Русский | `Europe/Moscow` | SMTP connection, sender and recipient |
| HTTPS webhook | Deutsch | Original times (UTC or MSK) | JSON fields `source`, `ts` and `message`, timestamp and idempotency key on retry |

Changing only email to English affects future emails. A queued Russian email keeps its original text, time and `Message-ID` on retry. **Recent deliveries** shows the stored text alongside the status in your panel language. Other recipients, subscriptions and the active incident stay unchanged.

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
