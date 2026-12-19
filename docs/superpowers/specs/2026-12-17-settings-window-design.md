# Settings window

## Intent

The settings window provides direct access to common options in
`config.toml`. In particular, Dock visibility should make the
always-visible mode (`dock.auto_hide = "never"`) easy to find.

Goals:
- Change the everyday settings with the mouse, applied at once.
- Same look as the rest of Taskless: dark glass, like the dock and menus,
  laid out like macOS System Settings.

Non-goals (stay in the file, behind an "open the file" button):
- Pinned apps (managed from the dock).
- Settings typed as text: fonts, date and time formats, hex colors,
  locales other than the three offered.

Anti-goals:
- A web engine (DESIGN.md rules out Electron, Tauri, WebView2).
- A window that looks like the old Control Panel.
- Writing a file that no longer parses (one bad value makes Taskless
  start on all defaults).
- Idle cost while the window is closed.

## Approaches

- **A. Drawn by Taskless** (chosen): composition visuals and Direct2D,
  like the menus. Same glass, own controls (toggle, segmented choice,
  slider). More work, consistent look.
- **B. Native Win32 controls**: quick, but an old-style dialog that clashes
  with the dock and bar. Rejected.
- Web UI: ruled out by DESIGN.md.

## Design

```
┌──────────────┬─────────────────────────────────────────────┐
│ ⚙ Général    │ Dock                                     ✕  │
│ ▭ Dock       │ ┌─────────────────────────────────────────┐ │
│ ▔ Barre      │ │ Visibilité   [S'écarte|Caché|Visible]   │ │
│ ✦ Animations │ │ Taille des icônes   ──●──────  40       │ │
│ ◐ Apparence  │ │ Corbeille                     [ ●]      │ │
│              │ └─────────────────────────────────────────┘ │
│ Ouvrir le    │                                             │
│ fichier…     │                                             │
└──────────────┴─────────────────────────────────────────────┘
```

### Window
- A new module, `src/settings.rs`.
- One instance only: opening it again brings the existing window to the
  front.
- Opened from the bar menu (the "Configuration" entry becomes
  "Réglages…") and by `taskless --settings`, which asks the running
  instance and lets it take the focus.
- A normal top-level window that takes the focus, is not topmost, and
  shows in Alt+Tab. It stays out of the dock: the tracker skips
  Taskless's own process.
- Client area is the whole window (`WM_NCCALCSIZE`), so DWM gives the
  Windows 11 rounded corners and shadow.
- Dragged by its header and the top of the sidebar (`WM_NCHITTEST`).
- Closed by the ✕ button, Escape or Ctrl+W.
- Fixed size of about 720×540 DIP, centred on the screen under the
  pointer.
- Re-laid out on `WM_DPICHANGED` when dragged to a screen with another
  scale.
- Not rebuilt with the bars and docks, and destroyed on quit.

### Look
- Background: the dock's glass, darker for reading, with a lighter
  sidebar.
- Rows grouped in rounded cards. Each row has a label, an optional grey
  sub-line, and its control on the right.
- Section text is drawn once per section, scale and language.
- Moving parts are composition visuals with implicit animations:
  - the toggle knob and track colour;
  - the segmented control's selected pill, which glides;
  - the slider thumb and fill;
  - the sidebar highlight;
  - the scroll position (mouse wheel, when a section is taller than the
    pane).

### Controls
Toggle, segmented choice, slider (with its value), chips (several
choices at once, for the bar's stats) and a button.

### One table drives everything
- Each entry gives: section, TOML table and key, French and English label
  and sub-line, and control (choices with their TOML values; slider min,
  max, step, integer or float, unit).
- Values are read generically from the running config, serialized to
  TOML (`Config` gains `Serialize`).
- Unit tests check that every entry's key exists, that its kind matches,
  and that every choice value passes `sanitize`.

### Writing and applying
- `config::set_value(table, key, value)` uses `toml_edit` to preserve
  existing comments. Write the key even when its value matches the
  default. Removing the key would also delete the comments above it.
- The edited text goes through `config::parse` before it is written; on
  error nothing is written. If the existing file does not parse, the
  window says so and only offers to open it.
- Floats are rounded to the slider's step before writing. Integer
  settings are written as integers.
- Sliders write on release, toggles and choices on click.
- After writing, Taskless reloads at once instead of waiting for the file
  watcher; the watcher's echo then finds nothing changed.
- Rebuild bars and docks only for changes that require it. Apply the
  following settings in place.
  - animation speed and effect;
  - window flights;
  - click to minimize;
  - start at login;
  - hide the Windows taskbar;
  - stats interval;
  - dock visibility (re-checked through the dodge logic).

### Sections
| Section | Settings |
|---|---|
| **Général** | Hide the Windows taskbar; start at login; language (Windows / Français / English); drawing (software / GPU, "needs a restart"). |
| **Dock** | Show the dock; visibility (moves away / hidden / always visible); keep maximized windows above it; screens; hint when hidden; icon size; magnification; its reach; snap from icon to icon; glass (frosted / smoked / liquid / refraction); Start button; recent apps and how many; Recycle Bin; click minimizes. |
| **Barre** | Show the bar; screens; keep windows below it; adapt its colour; style (glass / islands / flat); tray icons (like Windows / all / none); active app; drag the window; height; text size; stats shown (chips); stats interval. |
| **Animations** | Speed (off / 0.5× / 1× / 1.5× / 2×); windows fly into the dock; effect (genie / simple); jump time between icons. |
| **Apparence** | Light on glass edges (slider). |

At the bottom of the sidebar: "Ouvrir le fichier…".

## Testing without disrupting the desktop
- Debug builds only:
  - `TASKLESS_CONFIG=<path>` uses a scratch config, watched in its own
    folder;
  - `TASKLESS_DEMO_SETTINGS=<section>` opens the window without taking
    the focus.
- Screenshots with `screen_probe --grab`. Clicks are posted messages from
  a DPI-aware helper, never the real mouse.
- Unit tests for row layout, hit testing, slider-to-value mapping and the
  TOML write (comments and default-valued keys preserved, invalid
  values rejected).
- Check the Dock section end to end before implementing the remaining
  sections.

## Alongside
- Log progress-state changes per app to distinguish the red Windows
  error indicator from normal progress.
- Update `docs/DESIGN.md` and `docs/STATUS.md` to reflect the new window.
