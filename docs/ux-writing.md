# Writing for the Arivo interface

<!-- arivo-languages -->
**English** · [Русский](ux-writing.ru.md)
<!-- /arivo-languages -->

[Arivo project rules](../AGENTS.md) · [Issue examples](agent-workflow.md#issue-standard) · [Permissions](server-permissions.md)

## Start with the decision

Before a user acts, they should be able to tell what will happen, where, which data may change and how to recover. Put the common action first. Keep advanced options discoverable. An extra step that clarifies irreversible consequences can prevent a costly mistake.

Use familiar words, a concrete verb and the smallest unambiguous target. Keep the same name across the button, dialog, progress and outcome. Match the label to the actual operation. For example, the [instance removal dialog](../web/instance-removal.js) distinguishes removing an instance, deleting the last instance and choosing what happens to data.

| Avoid | Prefer | Why |
|---|---|---|
| Apply | Save SSH settings | Names the affected settings. |
| Execute | Restart the service | Signals an interruption. Name the service when several are visible. |
| Confirm | Delete project and data | Makes the destructive choice visible on the final button. |
| Are you sure? | Delete `weather-api` and its data on `demo-east`? | Names the project, host and data at risk. |
| Enable | Send SSH sign-in alerts for `demo-east` | Identifies the selected server and purpose. |
| Empty list | No servers yet. Add your first server. | Gives a useful first step when the user has permission. |
| Success | Backup scheduled for 17:47 Europe/Moscow | Distinguishes scheduling from completion. |
| Operation failed | We couldn't reach the server. Check its connection and refresh the status. | Offers a safe read before any repeat action. |

Use synthetic names in examples. Display real object names only to users who may see them. Preserve the exact target in confirmations and keep destructive options visually distinct from cancellation.

## Explain unavailable actions

Give the reason near the control in visible text or an accessible description. Include the affected target, who can act and the next step. Show only information the current viewer may know. Offer a path to the relevant screen when available. An unavailable button and a hover-only tooltip leave keyboard and touch users guessing.

| Cause | Example |
|---|---|
| Account role | “Your role allows viewing logs. Ask the panel owner for permission to restart this service.” |
| Local server policy | “App installation is disabled on `demo-east`. Ask its local administrator to allow app deployment.” |
| Missing prerequisite | “Add a backup destination before scheduling backups.” |
| In progress | “An update is already running on `demo-east`. View its progress.” |
| Offline or unknown | “We couldn't check permissions on this server. Reconnect and refresh its status.” |
| Partial result | “Two servers updated. One is still offline. Check its status before trying again.” |

A permission change can take effect while a form is open. Retain safe draft input, explain the new state and offer a way out. Keep recovery and cancellation available when authorized. Never suggest granting all permissions for one blocked action.

## Write for errors, translations and accessibility

- State what happened, what remains unchanged or unknown, and the safest next action. Use “Check status” for an uncertain write. Reserve “Try again” for an operation that is safe to repeat.
- Keep essential warnings and irreversible effects visible before confirmation. Explain whether data and backups survive. Describe a rollback only if the product actually provides it.
- Use complete messages with named parameters and locale-aware plurals. Keep server names, commands, ports, identifiers and original logs unchanged. Mark original text separately and redact it.
- Route actions by stable IDs and error codes. Changing a label or language must leave the target, approval, role, schedule, saved input and pending work intact.
- Use the shared [UI components](../web/components.js). Give icon buttons an accessible name, connect field errors and descriptions to controls and provide a visible keyboard focus indicator. Keep the accessible name consistent with the visible label.
- Avoid relying on color, position, icons or tooltips alone. Make status updates available to assistive technology without stealing focus. Return focus to a sensible location when a dialog closes.

## Review a real task

Give a reviewer a goal such as “Check whether sign-in alerts are enabled for the second server.” Avoid naming the intended control in the instruction. Ask them to predict the effect before they act. Record where they hesitate and whether the result matches their prediction. Identify whether the reviewer was a person or a simulation.

1. Exercise normal, empty, loading, blocked, offline, error, partial and completed states that apply. Check both the actor and a restricted role.
2. Use keyboard-only navigation, touch and accessible names. Check focus order, dismissal, error recovery and preservation of drafts. Verify the server-side result separately.
3. Check small phones, tablet and desktop in portrait and landscape, including 200% zoom. Exercise long German actions, Cyrillic, expanded strings and long synthetic target names. Inspect warnings, action reachability, wrapping and horizontal overflow.
4. Save redacted evidence with viewport, language, state and expected result. Distinguish a visual review, an accessibility-tree check and an actual screen-reader session.
