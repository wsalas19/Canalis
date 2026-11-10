# Canalis Settings Reference

All settings are stored in `settings.json` in the app config directory (`%APPDATA%/io.github.wsalas19.canalis/`, derived from the Tauri app identifier). The file is a flat JSON object with `nectar-` prefixed keys. Canalis watches this file for external changes and applies them in real-time.

## Quick Start

Edit `settings.json` with any text editor while Canalis is running. Changes are applied immediately — no restart required.

```json
{
  "nectar-dock-enabled": "true",
  "nectar-dock-mode": "smart",
  "nectar-theme-mode": "dark",
  "nectar-scale": "1.0"
}
```

## Settings Keys

### Dock

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-dock-enabled` | `"true"` / `"false"` | `"true"` | Show or hide the Canalis Dock (taskbar replacement). |
| `nectar-dock-mode` | `"fixed"` / `"smart"` / `"peek"` | `"smart"` | Dock visibility behavior. **fixed** = always visible as AppBar. **smart** = auto-hide when overlapped by another window or a fullscreen app. **peek** = hidden until cursor approaches bottom edge. Smart/peek still reveal on hover and are clickable even over a fullscreen app — only a thin pre-emptive strip right at the screen edge stays click-through, so other apps' own edge-hugging UI (e.g. a Snipping Tool selection) is never intercepted. |
| `nectar-dock-preview-enabled` | `"true"` / `"false"` | `"true"` | Show window thumbnail previews when hovering dock icons. |
| `nectar-dock-search-enabled` | `"true"` / `"false"` | `"true"` | Show a search icon next to Start that opens Windows Search (Win+S). |
| `nectar-dock-calendar-enabled` | `"true"` / `"false"` | `"true"` | Show a calendar icon next to the search icon that opens the Calendar window. The Calendar window is also in the dock's Canalis Options menu, the tray menu, and the notch calendar's open button. |
| `nectar-dock-tray-enabled` | `"true"` / `"false"` | `"true"` | Show a ^ button in the dock that opens the hidden tray icons popup. Hidden in Legacy Mode. |
| `nectar-dock-taskview-enabled` | `"true"` / `"false"` | `"false"` | Show a Task View button next to the calendar icon (Win+Tab). Hidden in Legacy Mode. |
| `nectar-dock-show-desktop-corner` | `"true"` / `"false"` | `"false"` | Show a thin bar at the right end of the dock that shows the desktop (Win+D) when clicked, and do the same for a click in the very bottom-right corner of the screen (a 6 px square on the dock's monitor, not while a fullscreen app is in front). |
| `nectar-dock-recycle-enabled` | `"true"` / `"false"` | `"false"` | Show the Recycle Bin in the dock. Hidden in Legacy Mode. |
| `nectar-dock-drives` | JSON array, e.g. `["C","D"]` | `[]` | Drive letters to show as dock buttons that open the drive in Explorer. Hidden in Legacy Mode. |
| `nectar-dock-icon-only` | `"true"` / `"false"` | `"true"` | Minimal icon-only style (no background/padding around icons). |
| `nectar-start-icon` | `"default"` / `"windows"` / `custom:<data URI>` | `"windows"` | Start button icon in the dock: the Canalis logo, the Windows logo, or an uploaded image (`custom:` followed by its data URI). |
| `nectar-dock-adaptive` | `"true"` / `"false"` | `"false"` | Fixed dock only. Stretch the dock to full width like a traditional taskbar while a window is maximized, and contract back when it's restored. |
| `nectar-dock-win-number-enabled` | `"true"` / `"false"` | `"true"` | When the taskbar is replaced, Win+1 through Win+9 activate the matching pinned dock app (focus/minimize if running, launch otherwise) instead of the native taskbar slots. |
| `nectar-dock-mixed-reorder` | `"true"` / `"false"` | `"false"` | `"false"` = pinned and running icons stay in two separate groups with a divider between them. `"true"` = a single group — any icon, pinned or not, can be dragged anywhere. |

### Notch

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-notch-edge-delay` | number string (ms) | `"200"` | Smart and peek notch only. How long the cursor has to rest on the top edge before the notch peeks, so sweeping across a maximized window's tabs doesn't trigger it. `0` peeks instantly. Maximum `2000`. |
| `nectar-notch-mode` | `"fixed"` / `"smart"` / `"peek"` | `"fixed"` | Notch (top bar) visibility behavior. **fixed** = always visible, never auto-hides (including over fullscreen apps — matches a real hardware notch, which doesn't disappear either). **smart** = hides when overlapped by another window/fullscreen app, reveals on hover. **peek** = hidden until cursor approaches the top edge, a media event, or a notification. Smart/peek reveal and are fully clickable on hover even over a fullscreen app (only a thin strip right at the screen edge stays click-through, so it never steals input meant for another app). Unlike the Dock, the notch never reserves desktop work-area space, so it never leaves a gap above maximized windows' content. |
| `nectar-notch-timer-progress` | `"true"` / `"false"` | `"true"` | Show an edge progress bar along the bottom of the notch while a timer or Pomodoro session is active. |
| `nectar-notch-scroll-volume` | `"true"` / `"false"` | `"false"` | Scroll with mouse wheel over the volume, brightness and mixer sliders to adjust them. |
| `nectar-shelf-persist` | `"true"` / `"false"` | `"false"` | Keep the notch shelf's items after Canalis restarts. The shelf holds files (as links, not copies) and text dropped on the notch; at most 10, newest first. Off clears them when Canalis closes. Files that no longer exist are dropped on start. |
| `nectar-notch-remember-mode` | `"true"` / `"false"` | `"false"` | When the cursor leaves the notch and comes back, reopen the Control Center or Calendar panel you were on instead of resetting to the default (status or music). |
| `nectar-panel-control-center-enabled` | `"true"` / `"false"` | `"true"` | Include the Control Center when scrolling through the notch panels. |
| `nectar-panel-shelf-enabled` | `"true"` / `"false"` | `"true"` | Include the Shelf panel and accept files and text dropped on the notch. |
| `nectar-panel-order` | JSON string, e.g. `"[\"status\",\"music\"]"` | unset | Order of the notch panels when scrolling: `command-center`, `status`, `music`, `calendar`, `shelf`. Missing panels are added at the end. Unset keeps the default order, where Music moves in front of Status while something plays. Set in Settings > Notch > Panel Order. |
| `nectar-cc-layout` | JSON string | unset | Which Control Center items show, and their order: `{"tiles":[...],"buttons":[...],"sliders":[...]}`. Tiles: `network`, `dock-mode`, `bluetooth`, `notch-mode`. Buttons: `dnd`, `battery-saver`, `tray`, `notifications`, `settings`, `restart`. Sliders: `volume`, `brightness`. An item that is not listed is hidden. A missing list shows all its items in the default order. Set in Settings > Notch > Control Center layout, by dragging items in, out and around like the status widgets. |

### Monitors

The dock and the notch each choose their monitors separately. In Settings this is the **Show On** dropdown on the Dock and Notch tabs.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-dock-monitor-mode` | `"primary"` / `"all"` / `"specific"` | `"primary"` | Where the dock appears. **primary** = your primary display only. **all** = every connected display gets its own dock. **specific** = the single display named in `nectar-dock-monitor-id`. |
| `nectar-dock-monitor-id` | string | `""` | Windows display name of the monitor to use when the dock mode is `"specific"` (for example `\\.\DISPLAY2`). Set automatically when you pick a monitor in Settings. |
| `nectar-notch-monitor-mode` | `"primary"` / `"all"` / `"specific"` | `"primary"` | Where the notch appears. Same values as the dock. |
| `nectar-notch-monitor-id` | string | `""` | Windows display name of the monitor to use when the notch mode is `"specific"`. Set automatically when you pick a monitor in Settings. |

If the chosen monitor is unplugged, Canalis falls back to the primary display.

With **All Monitors** and more than one display, the **Per-Monitor Behavior** toggle on the Dock and Notch tabs gives each monitor its own Fixed / Smart / Peek. Turning it off goes back to one behavior for all of them.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-dock-mode-by-monitor` | JSON string | `"{}"` | Per-monitor dock behavior: a JSON object mapping each Windows display name (as in `nectar-dock-monitor-id`) to `"fixed"`, `"smart"` or `"peek"`. A monitor without an entry uses `nectar-dock-mode`. |
| `nectar-notch-mode-by-monitor` | JSON string | `"{}"` | Same as above for the notch, falling back to `nectar-notch-mode`. |

### Weather

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-weather-enabled` | `"true"` / `"false"` | `"true"` | Show weather widget in the notch status bar. |
| `nectar-weather-city` | string | `""` | Manually set city name for weather. Empty string = auto-detect via IP geolocation (HTTPS only). If detection fails and no city is set, no weather is shown. |
| `nectar-weather-lat` | number string | (auto) | Latitude coordinate for weather. Set automatically when a city is selected. |
| `nectar-weather-lon` | number string | (auto) | Longitude coordinate for weather. Set automatically when a city is selected. |
| `nectar-weather-cached-temp` | number string | (none) | Cached temperature value shown before next API fetch. |
| `nectar-weather-cached-condition` | string | (none) | Cached weather condition text (e.g. "Partly Cloudy"). |
| `nectar-weather-block-enabled` | `"true"` / `"false"` | `"false"` | Show the weather dashboard panel in the notch (hourly + 3-day detail). |
| `nectar-temp-unit` | `"celsius"` / `"fahrenheit"` | `"celsius"` | Temperature display unit. |

### Assistant

Opt-in AI chat. The notch shows a satellite panel (latest reply + recent sessions); full conversations live in the chat window. Turn it on in Settings › Notch › Assistant.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-assistant-enabled` | `"true"` / `"false"` | `"false"` | Show the assistant satellite panel in the notch and include it in the panel scroll order. Opt-in: the AI integration stays off until this is `"true"`. |
| `nectar-ai-provider` | string | `"google-gemini"` | Which registered AI provider the assistant uses. Falls back to `"custom"` when the key is missing (pre-registry setup); legacy installs are migrated once on load and the existing base URL/model are kept. Selecting a registered provider in Settings syncs `nectar-ai-base-url` and `nectar-ai-model` from the backend `ai_providers` registry. |
| `nectar-ai-base-url` | string | `"https://generativelanguage.googleapis.com/v1beta/openai/"` | OpenAI-compatible API endpoint used by the chat window. Still the **override for the `custom` provider** (and kept in sync automatically for registered providers). Empty string falls back to the default. |
| `nectar-ai-tools-enabled` | `"true"` / `"false"` | `"false"` | Allow the assistant to run tools during a chat (`calendar_summary`, `clipboard_text`, `system_info`, `web_fetch`, `open_application`, `set_volume`, `set_brightness`, `open_wifi_panel`, `open_bluetooth_panel`). Sent with each request as `enableTools`. Opt-in: stays off unless `"true"`. Read-only tools run immediately; action tools are surfaced to the UI first as `chat-confirm { sessionId: string, calls: { id: string, name: string, displayName: string, arguments: string }[] }` and only run after `chat_tool_confirm(sessionId, acceptedIds)` accepts each call's id. Declined, cancelled or unanswered action calls return "User declined." to the model. |
| `nectar-ai-render-markdown` | `"true"` / `"false"` | `"true"` | Completed assistant messages render as Markdown (headings, lists, blockquotes, code blocks with per-block copy buttons). Raw inline HTML from the model is dropped. Streaming text stays plain until the message finishes. On by default; set `"false"` to disable. |
| `nectar-ai-model` | string | `"gemini-3.5-flash"` | Model id sent with every chat request (`DEFAULT_AI_MODEL` in `src/settings/useSettings.ts`). Synced automatically when a registered provider/model is chosen; for `custom` it is edited manually. Empty string falls back to the default. |
| `nectar-ai-system-prompt` | string | `""` | Optional system prompt composed (in Rust) as the system message of every assistant request while the assistant is enabled. Empty string means no system message is injected. Not persisted with the chat sessions. |
| `nectar-ai-inject-context` | `"true"` / `"false"` | `"false"` | When `"true"`, every assistant request also gets a context block (appended to the system message) holding the active window title and the current clipboard text, trimmed to 1000 characters. Opt-in: stays off unless `"true"`. |
| `nectar-ai-context-limit` | string (numeric, "0"–"999999") | `"0"` | Approximate token budget for assistant context truncation. Tokens are estimated as `content.chars().count() / 4` per message. Before a request is sent, oldest user/assistant messages are dropped (in pairs) while the estimated total exceeds the limit; leading system message(s) and the most recent user message are always kept, even when they alone exceed the limit. `"0"` means unlimited (no truncation). |

API keys are **not** settings. They live in Windows Credential Manager under the service name `Canalis AI`, one credential per connected provider with account `provider:<provider-id>` (for example `provider:openrouter`, `provider:google-gemini`).

Pre-registry installs used the single account `api-key`; it is still read as a fallback for `google-gemini` and `custom`, so existing installs keep working. On first run after upgrading, at startup (before any window can change the configuration), a legacy `api-key` entry is migrated once into the `provider:<id>` credential of the provider matching the stored `nectar-ai-base-url`, and then removed; this keeps disconnecting one provider from affecting another.

Settings → Assistant is the connection UI. Connecting writes `ai_set_provider_key`; disconnecting calls `ai_clear_provider_key`; `ai_connected_providers` reports the connected ids. The legacy `ai_set_key` / `ai_clear_key` commands still write/clear the old `api-key` entry.

Keys are never written to `settings.json` and are never shown again after saving.

### Modules

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-calendar-enabled` | `"true"` / `"false"` | `"true"` | Show the calendar in the notch's calendar panel. |
| `nectar-timer-enabled` | `"true"` / `"false"` | follows `nectar-calendar-enabled` | Show the countdown timer (presets and a custom time) in the notch's calendar panel. |
| `nectar-timer-sound-enabled` | `"true"` / `"false"` | `"true"` | Play a short chime when the countdown timer finishes. |
| `nectar-stopwatch-enabled` | `"true"` / `"false"` | follows `nectar-calendar-enabled` | Show the stopwatch (with laps) next to the timer. |
| `nectar-dual-clock-enabled` | `"true"` / `"false"` | `"false"` | Show a second clock for another time zone next to the time in the notch. Follows `nectar-time-format-24h`, and shows `+1` / `−1` when that zone is on a different day. |
| `nectar-dual-clock-zone` | IANA time zone string | `"UTC"` | Time zone of the second clock, for example `"Asia/Tokyo"`. Set by searching a city or time zone in Settings › Notch › Dual Clock. |
| `nectar-dual-clock-label` | string | `"UTC"` | Name shown beside the second clock, for example `"Tokyo"`. |
| `nectar-calendar-view` | `"day"` / `"week"` / `"month"` / `"agenda"` | `"month"` | Which view the notch calendar shows once a calendar source is connected. Set by the Day / Week / Month / Agenda switcher in the notch. |
| `nectar-music-mode-enabled` | `"true"` / `"false"` | `"true"` | Enable interactive music media widget. |
| `nectar-music-compact-notch` | `"true"` / `"false"` | `"true"` | Show compact music display (visualizer + artwork) in collapsed notch. |

### Calendar Sync (links and CalDAV)

Read-only sync of your calendars into the notch calendar. Open Settings › Notch › Calendar Sync (shown while Calendar is on). There are two ways to connect, and you can use both at once. Canalis never writes to a server.

- **Calendar links** need no password: paste a Google, iCloud, Outlook, Proton, Nextcloud or any other `.ics` / `webcal://` link. Repeating events, exceptions and time zones are expanded locally.
- **CalDAV account** (Nextcloud, iCloud, or any CalDAV server) also reads private calendars, using an app password.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-caldav-enabled` | `"true"` / `"false"` | `"false"` | Whether calendar sync is active. Set to `"true"` when you connect and `"false"` when you disconnect. |
| `nectar-caldav-url` | string | `""` | Server address, for example `cloud.example.com`. A bare host is expanded to `/remote.php/dav/`; you can also give a full CalDAV URL. iCloud uses `https://caldav.icloud.com` (filled in for you) with an app-specific password. |
| `nectar-caldav-username` | string | `""` | Account username. |
| `nectar-caldav-interval` | number string | `"15"` | Minutes between background syncs. Minimum `5`. |

`nectar-caldav-interval` applies to every source, links included. After Canalis restarts or crashes it syncs right away instead of waiting out the interval, and retries a few times if the network isn't back yet.

Secrets are **not** in `settings.json`. The CalDAV app password lives in Windows Credential Manager as `Canalis CalDAV`, and each calendar link (which acts like a password, since anyone holding it can read the calendar) lives there as `Canalis Calendar Link`. Everything else is local to the app config directory:

| File | Contents |
|------|----------|
| `calendar_links.json` | The names and provider of your calendar links (not the links themselves). |
| `calendar_cache.json` | Synced events, so the calendar works offline. Nothing is sent to any third-party service. |

Removing a link or disconnecting the account deletes its stored secret and cached events. If a CalDAV server rejects the login, automatic syncing of that account pauses until you reconnect, so a wrong password can't trigger a lockout. Events from 35 days back to 95 days ahead are synced.

### Music Appearance

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-media-layout` | `"classic"` / `"compact"` | `"classic"` | Expanded player style. **classic** = large album art. **compact** = small thumbnail + controls. |
| `nectar-media-ambience-enabled` | `"true"` / `"false"` | `"true"` | Colored ambient glow behind expanded album art. |
| `nectar-media-compact-glow-enabled` | `"true"` / `"false"` | `"true"` | Glow effect around the collapsed compact thumbnail. |
| `nectar-media-visualizer-enabled` | `"true"` / `"false"` | `"true"` | Audio visualizer bars in music mode. Also accepts `nectar-visualizer-enabled` (legacy alias). |
| `nectar-media-album-art-enabled` | `"true"` / `"false"` | `"true"` | Show album artwork in the notch music display. |
| `nectar-media-artwork-theme` | `"true"` / `"false"` | `"false"` | Tint the notch music panel with colors extracted from the album art. |

### Overlays

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-volume-overlay-enabled` | `"true"` / `"false"` | `"true"` | Show Canalis volume HUD when volume changes (replaces native Windows OSD). |
| `nectar-volume-edge-enabled` | `"true"` / `"false"` | `"true"` | Trigger volume HUD by hovering the left screen edge. |
| `nectar-brightness-overlay-enabled` | `"true"` / `"false"` | `"true"` | Show Canalis brightness HUD when brightness changes. |
| `nectar-brightness-edge-enabled` | `"true"` / `"false"` | `"true"` | Trigger brightness HUD by hovering the right screen edge. |

### Appearance

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-theme-mode` | `"dark"` / `"light"` / `"custom"` / `"adaptive"` | `"dark"` | Theme mode. **dark** = dark translucent. **light** = light translucent. **custom** = user-picked color. **adaptive** = follows Windows system accent color. |
| `nectar-theme-color` | hex string | `"#007aff"` | Custom theme color (used in `custom` and `adaptive` modes). |
| `nectar-theme-opacity` | float string | `"0.80"` | Background opacity (0.1 to 1.0). |
| `nectar-theme-saturation` | float string | `"0.50"` | Color saturation for custom/adaptive themes (0.0 to 1.0). |
| `nectar-theme-brightness` | float string | `"0.15"` | Background brightness for custom/adaptive themes (0.0 to 1.0). |
| `nectar-corners-enabled` | `"true"` / `"false"` | `"false"` | Render rounded screen corner overlays on top edges. |
| `nectar-font-family` | string | `""` | Font family to use across the notch, dock and windows. Empty = system default stack. Accepts any family installed on the machine, or a full CSS font list. |

### Status Widgets

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-status-widgets` | JSON string | `{"left":["weather"],"right":["battery"]}` | Widget layout in collapsed notch. Available: `"weather"`, `"battery"`, `"cpu"`, `"ram"`, `"disk"`, `"net"`. The `"battery"` widget (and its low-battery/charging pulses) is automatically suppressed on desktops with no physical battery — detected via Windows' `PowerManager.BatteryStatus`, not the browser's Battery API (which fakes a permanent "100%, charging" reading on desktops). It's also silently dropped from a placed config on such machines, even if set manually or imported from a laptop's settings file. |

Example:
```json
{
  "nectar-status-widgets": "{\"left\":[\"cpu\",\"ram\"],\"right\":[\"battery\",\"net\"]}"
}
```

### System

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `nectar-scale` | float string | `"1.0"` | UI scale factor (0.8 to 1.3). Changing this re-registers AppBars to resize the reserved screen area. |
| `nectar-low-battery-threshold` | integer string | `"20"` | Battery percentage that triggers the low-battery alert pulse (5 to 50, step 5). |
| `nectar-auto-update` | `"true"` / `"false"` | `"false"` | Check for and download updates automatically on startup. |
| `nectar-update-channel` | `"stable"` / `"prerelease"` | `"stable"` | Which releases the updater offers. `"prerelease"` also offers releases published with the pre-release flag, the newest release wins. Never offers a version lower than the running one. Settings > About > Get pre-releases. |
| `nectar-show-update-indicator` | `"true"` / `"false"` | `"true"` | Show a green dot on the notch when an update is available. |
| `nectar-time-format-24h` | `"true"` / `"false"` | `"false"` | Use 24-hour clock format in the notch. When `"false"`, displays 12-hour format with AM/PM. |
| `nectar-language` | `"system"` / language code, e.g. `"en"` | `"system"` | UI language. `"system"` follows the Windows display language and falls back to English when that language has no translation. Missing keys in a translation fall back to English. Translations live in `src/locales/<code>.json` and are registered in `src/i18n.ts` and `src-tauri/src/i18n.rs` (tray menu). Calendar dates and times follow this language too. |
| `nectar-tour-seen` | `"1"` | unset | Set once the first-run tour has been finished or skipped. Delete it to see the tour again, or use Settings > About > Replay Tour. |
| `nectar-legacy-mode` | `"true"` / `"false"` | `"false"` | Keep the classic notch and dock. Turns off features added after 1.4 (dock Task View, Recycle Bin and drive buttons, and later additions). Settings > General > Legacy Mode. |

### Internal (Do Not Edit Manually)

| Key | Type | Description |
|-----|------|-------------|
| `nectar-first-run` | sentinel | Set to `"done"` after first launch. Triggers splash screen if absent. |
| `nectar-app-version` | string | Last known app version. If it differs from current, splash screen is shown on update. |

## Event System

Canalis uses two Tauri events for settings synchronization:

### `settings-changed`
- **Emitted by:** `save_setting` command (frontend or backend)
- **Payload:** `{ "key": "nectar-...", "value": ... }`
- **Purpose:** Broadcasts changes made through the Canalis UI to all windows
- **Key format:** Canalis-prefixed keys as-is (e.g. `"nectar-dock-mode"`)

### `settings-external-changed`
- **Emitted by:** File watcher (detects external edits to `settings.json`)
- **Payload:** `{ "key": "nectar-...", "value": ... }` or `{ "key": "nectar-...", "value": null }` for removed keys
- **Purpose:** Broadcasts changes made by external editors (VS Code, notepad, scripts)
- **Key format:** Canalis-prefixed keys as-is
- **Behavior:** Also syncs values to `localStorage` for instant frontend reads

### Flow
```
External editor saves settings.json
    ↓
File watcher detects change (ReadDirectoryChangesW)
    ↓
Diffs against SETTINGS_CACHE
    ↓
Emits settings-external-changed for each changed/removed key
    ↓
useSettingsSync hook updates React state + localStorage
    ↓
UI re-renders with new values
```

## Example: Changing Dock Mode via Script

```powershell
# PowerShell: switch dock to smart mode
$json = Get-Content "$env:APPDATA\io.github.wsalas19.canalis\settings.json" | ConvertFrom-Json
$json.'nectar-dock-mode' = 'smart'
$json | ConvertTo-Json | Set-Content "$env:APPDATA\io.github.wsalas19.canalis\settings.json"
```

```python
# Python: disable dock
import json, os
path = os.path.join(os.environ['APPDATA'], 'io.github.wsalas19.canalis', 'settings.json')
with open(path) as f: settings = json.load(f)
settings['nectar-dock-enabled'] = 'false'
with open(path, 'w') as f: json.dump(settings, f)
```

## Notes

- All boolean values are strings (`"true"` / `"false"`) for consistency with `localStorage`.
- The `useSettingsSync` hook auto-converts `"true"` / `"false"` strings to booleans.
- `auto-hide` mode values in `nectar-dock-mode` and `nectar-notch-mode` are legacy aliases for `smart` — they are mapped automatically.
- Changing `nectar-scale` triggers AppBar re-registration to adjust reserved screen space.
- Theme changes (`nectar-theme-*`) are applied by reading all theme values from `localStorage` and calling `applyTheme()` — the theme system depends on all five theme keys being in sync.
