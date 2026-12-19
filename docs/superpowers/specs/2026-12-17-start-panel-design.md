# Start panel (design, 2026-12-17)

## Why

Windows positions its Start menu relative to the native taskbar, even when
the taskbar is hidden. A launcher anchored to the dock's Start button
opens where the click occurred and matches the other Taskless menus.

## Approaches

- **A. A panel above the Start button.** A glass panel rises from the dock
  with a search field, an app grid and power actions.
- B. Launchpad, full screen: heavy for launching one app.
- C. Spotlight only: nothing to browse.

## What it does

- A click on the dock's Start button, or a lone press of the Windows key,
  opens the panel above the Start button (again: closes it). A Windows key
  pressed with another key keeps its Windows shortcut. `[start]
  own_menu = false` gives Windows's menu back (button and key).
- The panel takes the focus like a menu: typing filters the apps, arrows
  move the selection, Enter launches it (the first match while typing),
  Escape clears the search, then closes. A click elsewhere closes it.
- Its content, top to bottom: a search capsule; the apps of
  `shell:AppsFolder` (Windows's "All apps", Store apps included), in a
  grid of icons with their names, alphabetical, scrolled by the wheel;
  a row with Settings on the left and a power button on the right (a
  menu: sleep, restart, shut down, sign out).
- Search: case and accent insensitive; names starting with the text
  first, then a word starting with it, then containing it.
- The list and its icons load on a thread of their own at start and each
  time the panel opens (it shows what it has meanwhile); nothing runs
  while it is closed.

## Initial scope

- No pinned or recommended section in this first version: the grid is all
  apps. Documentation links and uninstallers in the list are left out.
- Launching from the panel runs off Taskless's thread, as dock launches
  do; the window opens as Windows shows it (no flight from the panel).
- The Windows key is read by a low-level keyboard hook on a thread of its
  own; a lone press is followed by an unassigned key (0xE8) so Windows
  does not open its menu.
