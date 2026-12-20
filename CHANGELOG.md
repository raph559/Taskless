# Changelog

## Unreleased

- Set the speed of each kind of animation under **Animations**: windows,
  the dock coming up, its icons, the Start menu, panels and Alt+Tab. Each
  follows the general speed until you move its slider.
- Type in the settings window to find a setting by its name or by what it
  does. Cards have titles, and settings that have no effect are hidden.
- Edit the Start menu's search like any text field: caret, selection,
  Ctrl+A, copy, paste and the mouse.
- Apps pinned from an updater's shortcut no longer appear twice while open.
  A pinned version follows its updates.
- Desktop icons go back to their place after Taskless starts, quits or the
  resolution changes.
- Hide the Windows taskbar, and give windows its space, when Windows keeps
  it above other windows after sign-in.
- The output volume slider follows the pointer directly, and the media
  player leaves the Control Center when nothing is playing.

## 0.2.0

- Press Alt+Space to search apps, indexed files and folders, run commands
  or calculate an answer. This shortcut replaces the Windows window menu
  by default. Choose the Windows menu during setup or disable Taskless
  Search in **Start and Alt+Tab**.
- Try the dock, top bar, Start, Search, Alt+Tab, Control Center, sound
  and animations before applying changes in the first-run window.
- Drag open and pinned apps past each other. Taskless remembers the mixed
  order. Removing a recent app closes the gap as its icon fades away.
- Choose displays independently for the dock and top bar. Move an app
  from the dock, remember its preferred display or gather windows on
  the main screen. Reconnecting a display can return windows to it.
- Keep draggable title bars clear of the top bar after display changes.
  Refresh a window’s display scaling from the dock.
- Control Center separates known Wi-Fi networks and paired Bluetooth
  devices from new ones, and retries monitor brightness discovery.

## 0.1.0

First public release of Taskless for Windows 11 x64.

### Added

- A per-user installer and a three-step setup for new profiles. Starting at
  sign-in is optional. Upgrades keep your preferences.
- A top bar on each screen with adaptive color, live hardware readings and a clock.
- A floating dock with draggable pins, icon magnification, window previews and
  app progress. It slides away when a window overlaps it.
- A system tray on the primary display with a grid for hidden icons.
- A Start panel with separate pins, recent apps and Windows Search results for
  files and folders.
- Cards, Icons and Stage layouts for Alt+Tab, with an option to use the Windows switcher.
- A Control Center with audio output selection, per-app volume, live meters,
  media controls, Wi-Fi, Bluetooth and brightness adjustment for DDC/CI monitors.
- A volume indicator for the keyboard's volume and mute keys.
- Genie and Scale animations for windows moving to and from the dock.
- English and French settings, live TOML reload and an optional administrator helper.
- Sign-in registration and a `--restore-taskbar` command to bring back the Windows taskbar.
