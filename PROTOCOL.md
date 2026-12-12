# COSMIC Extras applet protocol v1

An applet installs a small JSON registration file. When a user opens its page, COSMIC Extras runs the registered executable to read and update settings. Your applet owns persistence and applies changes to any running instances. You can use a separate helper executable in any language.

## Try a working settings provider

The [example clock](examples/extras-example-clock) implements a toggle and a reset action. It has no panel process, so it also demonstrates configuration of an inactive applet. These commands assume you have installed COSMIC Extras and that `~/.local/bin` is on your desktop session’s PATH.

```sh
cosmic-applet-settings --check-registration examples/example.json
registry="${XDG_DATA_HOME:-$HOME/.local/share}/cosmic-applet-settings/applets"
install -Dm755 examples/extras-example-clock "$HOME/.local/bin/extras-example-clock"
install -Dm644 examples/example.json "$registry/org.example.Clock.json"
cosmic-applet-settings org.example.Clock
```

Toggle **Show seconds**, leave the page and reopen it. Choose **Reset** and confirm to restore the default. To remove the example, delete the two installed files and its preference, then refresh the overview.

```sh
rm -f "$registry/org.example.Clock.json" "$HOME/.local/bin/extras-example-clock"
rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/extras-example-clock/seconds.json"
```

## Register an applet

Install one uniquely named `.json` file per applet under `$XDG_DATA_HOME/cosmic-applet-settings/applets/`. The default directory is `~/.local/share/cosmic-applet-settings/applets/`. Remove that file on uninstall. Only register executables you trust.

```json
{
    "name": "My Weather",
    "icon": "weather-clear-symbolic",
    "applet_id": "org.example.Weather",
    "settings_cmd": "my-weather --settings-standalone",
    "protocol_version": 1,
    "version": "1.0.0",
    "developer": "Example developer",
    "repository": "https://example.org/weather"
}
```

The first four fields are required non-empty strings. Use the exact COSMIC panel identifier for `applet_id` and an installed icon name for `icon`. The optional integer `protocol_version` defaults to 1. Update the optional `version` string with each release. The optional project link must be an HTTPS URL without credentials.

The first word of `settings_cmd` is the executable for inline protocol calls. The complete command is split on whitespace and used for the standalone fallback if the describe call fails. Shell quoting, variable expansion and paths with spaces are unsupported. Choose a fallback that opens your own window directly to avoid a launch loop.

Check a descriptor with `cosmic-applet-settings --check-registration FILE`. This validates the file without installing it or running the executable. Select **Refresh** on the overview after copying the descriptor. To open your page from a panel menu, launch `cosmic-applet-settings org.example.Weather`.

## Command line

Write exactly one JSON object to standard output. Send diagnostics to standard error. Exit with status zero on success. Handle the flags before starting an applet UI.

| Arguments | Response |
|---|---|
| `--settings-describe` | Return the current settings schema, including current values. |
| `--settings-set KEY JSON_VALUE` | Parse the value as one JSON argument, validate it and save the change. |
| `--settings-action ACTION_ID [ITEM_ID]` | Run a page, section or list-item action. Implement this when you offer actions. |

For set and action, return both `ok` and `message`, including on failure. For example, return `{"ok":true,"message":"Saved"}` or `{"ok":false,"message":"Unknown setting"}`. The hub requests the schema again after a change.

```sh
my-weather --settings-describe
my-weather --settings-set enabled true
my-weather --settings-set mode '"auto"'
my-weather --settings-action delete item-1
```

## Settings schema

The `--settings-describe` response defines the settings page.

```json
{
  "title": "My Applet",
  "description": "Optional description text.",
  "refresh_interval": 10,
  "sections": [
    {
      "title": "Section Name",
      "actions": [
        {"id": "fetch", "label": "Fetch Now", "style": "suggested"}
      ],
      "items": [
        {"type": "image", "key": "preview", "label": "", "value": "/path/to/image.jpg", "height": 280.0},
        {"type": "info", "key": "status", "label": "Status", "value": "Active"},
        {"type": "toggle", "key": "enabled", "label": "Enable Feature", "value": true},
        {"type": "select", "key": "mode", "label": "Mode", "value": "auto",
         "options": [{"value": "auto", "label": "Automatic"}, {"value": "manual", "label": "Manual"}]},
        {"type": "slider", "key": "hour", "label": "Hour", "value": 8, "min": 0, "max": 23, "step": 1, "unit": ":00",
         "visible_when": {"key": "enabled", "equals": true}},
        {"type": "text", "key": "name", "label": "Name", "value": "default", "placeholder": "Enter name"},
        {"type": "list", "key": "history", "label": "", "value": null,
         "list_items": [
           {
             "id": "item-1", "image": "/path/to/thumb.jpg",
             "title": "Item Title", "subtitle": "Details",
             "actions": [
               {"id": "apply", "label": "Apply", "style": "suggested"},
               {"id": "delete", "label": "Delete", "style": "destructive", "confirm": "Delete this item?"}
             ]
           }
         ]}
      ]
    }
  ],
  "actions": [
    {"id": "global_action", "label": "Do Something", "style": "standard"}
  ]
}
```

## Widget types

| Type | Description |
|------|-------------|
| `toggle` | Boolean on/off switch |
| `select` | Dropdown with predefined options |
| `slider` | Numeric range with step and unit; the value can be dragged or typed |
| `number` | Whole number with `min` and `max`; shown like a slider and sent as an integer |
| `text` | String input. Enter or losing focus saves edits. Ordinary fields also save after a pause. Set `"secure": true` to mask the field and disable timed saves. |
| `info` | Read-only label/value display |
| `image` | Image preview with configurable height, card-styled container |
| `list` | Scrollable list of items with thumbnails and per-item action buttons |

Use unique setting keys across the page. The required fields are `title` and `sections` on the page, `title` and `items` in each section, and `type`, `key` and `value` on each item. Use `null` for list values. Action IDs and labels are strings. A `confirm` prompt asks the user to approve an action before dispatch.

A positive `refresh_interval` requests an update every N seconds while the page is open. Omit it for a static page. The optional `visible_when` condition compares another setting’s current value with `equals`.

Masking a text input affects display only. Pending edits can also be sent before actions. Values travel in process arguments, so avoid returning stored secrets in a schema or writing them to logs.
