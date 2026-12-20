Taskless 0.2.1 fixes full-screen gaming, HDR captures, desktop icon layout, updater pins and settings navigation on Windows 11 x64. [Try the interactive desktop in your browser](https://raph559.github.io/Taskless/).

## Full-screen games, HDR and Alt+Tab

- **Alt+Tab focus** — The switcher now takes foreground focus so full-screen games and raw-input apps stop reacting to mouse and keyboard movement behind the overlay, and restores focus when cancelled.
- **HDR window previews** — Alt+Tab stills, dock previews, closing ghosts and genie flights capture in FP16 scaled to your display's SDR white level instead of washing out bright windows.
- **Stage auto-turn** — Moving the pointer past the centre window's left or right edge in Stage mode steps the carousel automatically toward that side.
- **Dock clicks over full-screen apps** — Pressing **Win** over a full-screen game and clicking a dock icon now opens or activates that app instead of closing the dock on mouse-down.

## Settings, Start and dock

- **Per-animation speeds** — Set separate speeds for windows, the dock, icons, Start, panels and Alt+Tab under **Animations** (or leave each on **Auto** to follow the general speed).
- **Searchable, animated Settings** — Type anywhere in Settings to filter across sections. Cards have titles, inactive options are hidden, and switching pages animates both the page content and title.
- **Start menu search field** — Caret movement, selection, **Ctrl+A**, copy/paste and mouse editing now match Taskless Search.
- **Updater pins** — Apps pinned from an updater or launcher shortcut (such as Squirrel apps) now join their running windows instead of showing a duplicate icon, and pinned versions follow updates.

## Desktop icons, taskbar and Control Center

- **Desktop icons** — Taskless records each icon's grid cell before reserving work areas and puts icons back in place after startup, exit or resolution changes.
- **Taskbar & system tray reliability** — Explorer's main taskbar is still found and hidden when raised into a shell z-order band after sign-in, and the tray host automatically reclaims icon routing once Explorer drops back from a shell band.
- **Sound & Control Center** — The main output volume slider tracks pointer motion directly, and the media card hides when nothing is playing.

## Install or upgrade

> **Note if an earlier version scrambled your desktop icons:** quit Taskless first (right-click **Start → Quit Taskless**), wait a few seconds for Windows to restore your layout (or arrange your icons where you want them), and then install and launch 0.2.1. Taskless records your layout at startup.

1. Quit Taskless from the Start button’s right-click menu if it is running.
2. Run **Taskless-Setup-0.2.1-x64.exe** from Assets. The installer is unsigned and installs for the current Windows user.
3. Launch Taskless. Existing profiles keep their settings and skip setup.

To restore the Windows taskbar, right-click **Start** and choose **Quit Taskless**. See [recovery and removal](https://github.com/raph559/Taskless/blob/v0.2.1/docs/GUIDE.md#quit-and-restore-the-windows-taskbar) if needed.
