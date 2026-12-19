# Alt+Tab switcher (design, 2026-12-17)

## Why

The Alt+Tab switcher should match the dock's glass and respond immediately
to keyboard input. It should open before window previews finish loading,
animate the selection and bring the selected window forward when Alt is
released. The keyboard hook must keep typing responsive. With the updated
admin helper, the same switcher should work over elevated windows.

## Approaches

The [animated mockups](../../mockups/alt-tab-styles.html) show Cards,
Icons and Stage. Settings offers all three styles.

- **One switcher, three layouts.** A shared core handles keys, enumerates
  windows, tracks the selection and activates the chosen window. Each
  layout places the windows and their decorations. The compositor animates
  between placements. A style change applies at the next opening.
- Three separate modules: three copies of the keyboard and window logic,
  three times the bugs.
- Reusing the dock's preview cards (src/peek.rs): they are tied to an
  icon's place above the dock and its hover rules.

## What it does

- **Keys.** Alt+Tab opens the switcher with the previous window selected
  (the one used before the current one). Tab and Shift+Tab, the arrow
  keys move the selection (it wraps at the ends). Releasing Alt activates
  the selection. Escape closes without switching. The mouse: hovering an
  item selects it, a click activates it.
- **Quick Alt+Tab.** Alt+Tab pressed and released quickly (Alt released
  before the panel shows, about 120 ms) switches to the previous window
  without showing the switcher, as Windows does.
- **Windows listed**: the same as the dock's tracker counts as app windows
  (visible or minimized top-level windows, not tool windows, not cloaked
  on another virtual desktop), in most-recently-used order. Minimized
  windows included. Taskless's own windows left out (the settings window
  included like any app window, as it shows in the dock).
- **Monitor**: the switcher opens on the monitor of the window in front
  (the cursor's if none).
- **Activating** the choice restores it if minimized (through the genie
  out of the dock, as a dock click does) and brings it forward; elevated
  windows through the admin helper, as the dock does.

## The three styles

The `[alt_tab] style` key uses English values in the config file.
Settings translates the labels according to `general.locale`.

- `"cards"` (default): a glass panel in the middle of the screen, each
  window a card (its still with rounded corners and shadow, the app's
  icon overlapping its bottom edge). A light ring glides to the selected
  card with a little overshoot; the selected card lifts slightly. The
  selected window's title in a glass capsule under the panel. Many
  windows wrap to more rows (the panel stays within ~80 % of the screen).
- `"icons"`: a compact glass capsule of app icons, one per app, small dots
  under an app with several windows (Tab goes through each window of an
  app in turn: the dots show which). A frosted square glides behind the
  selected icon; the window's title in a capsule below.
- `"stage"`: the desktop dims and blurs; the selected window's still is
  large in the middle, its neighbours smaller on each side, turned in
  perspective and darker, the farther ones fading out. Each Tab slides the
  whole row. The title capsule under the middle one.
- `"windows"`: Windows's own Alt+Tab, untouched (no hook action).

The settings window gets the choice in General ("Alt+Tab" / "Alt+Tab",
choices "Cartes / Cards", "Icônes / Icons", "Scène / Stage", "Windows /
Windows").

## Motion

All motion is composition animations (no render loop): the panel opens
growing from 94 % and fading in (about 200 ms, ending on a spring), the
selection's ring, square or row moves on a spring (about 300 ms, slight
overshoot), and a quick run of Tabs retargets the running animation
rather than queueing. Closing: the panel fades and shrinks a little
(about 150 ms) while the chosen window comes forward. Times follow
`general.animation_speed` like the other animations.

## Taking over the keys

- Taskless's low-level keyboard hook (src/shell/winkey.rs) swallows Tab
  while Alt is down (and Escape, the arrows while the switcher is open)
  and posts the events to Taskless's thread, as it does for the Windows
  key. Windows never sees Alt+Tab, so its switcher does not open. The
  hook only posts; all the work is on Taskless's thread. Registering
  Alt+Tab as a hotkey was tried: Windows refuses it (already registered).
- The switcher leaves focus on the active window. The hook drives it
  from the first Tab to Alt's release, swallowing Tab, the arrows,
  Escape and Enter while it is open, and the window in front keeps the
  focus until the choice is activated (no deactivation flicker). At the
  first Tab, the hook sends the unassigned key (as for the Windows key) so
  the app in front does not take Alt's release for a lone Alt (its menu
  bar). Mouse clicks reach the switcher's window without activating it.
- **Admin window in front**: Windows does not pass keys to a
  non-elevated hook then (UIPI). The admin helper (src/shell/elevated.rs),
  when it runs, sets the same hook on Taskless's request (a new operation
  carrying the window to post to) and posts the Alt+Tab keys to Taskless
  (an elevated process may post to a lower one), swallowing them as
  Taskless's hook does. Taskless cannot take the foreground from an
  elevated window by itself: with an elevated window in front, the
  helper brings the choice forward (a new operation; the helper's limit
  to elevated windows is widened to "bring forward" for any app window,
  the one thing it does for a normal window).
  - The protocol version stays the same. Older helpers respond to the
    new operation with "not done" and continue to support the existing
    operations. Windows handles Alt+Tab over elevated windows until the
    helper is reinstalled by switching the setting off and on and
    confirming the Windows prompt.
  - Test this integration separately. Use the debug helper for automated
    checks. Leave reinstallation, elevation and the live Alt+Tab check
    to the person at the keyboard. The switcher also works without the
    helper for standard windows.
- **Game in full screen**: the hook sees the keys; the switcher opens over
  the game, and a game in exclusive full screen minimizes as it does with
  Windows's switcher (most games run borderless now). Nothing special.

## Stills

- Live DWM thumbnails cannot follow the compositor's movement and corner
  clipping. Use stills captured through `src/snapshot.rs`.
- So the opening is instant, Taskless keeps a cache of one still per
  window (about 640 px wide at most, enough for the stage's middle item),
  taken when a window leaves the foreground or is minimized (its content
  is then fresh), dropped when it closes. While the switcher is open, the
  selected window's still is taken again and swapped in when it arrives.
  A window with no still yet shows its icon on a glass card until one
  arrives.
- Capturing a closing Store app frame (`ApplicationFrameWindow`) can
  crash DWM. Skip closing and cloaking windows, cancel pending captures
  when their windows disappear, and capture Store frames only while they
  are visible.
- The cache costs memory (about 1.5 MB a window at 640×400): capped (the
  40 most recent windows), and not kept while `style = "windows"`.

## Initial scope

- Default style: cards.
- Hover selects, click activates; no close button on items in this first
  version.
- Opens on the monitor of the window in front, not on every monitor.
- No Alt+` (windows of the current app) in this version.
- The helper's Alt+Tab hook comes without raising its protocol version,
  so existing installations keep working until the helper is reinstalled.
- Exclusive-full-screen games are not handed back to Windows's switcher.
- Implement Cards first, then Icons and Stage, followed by the settings
  control and the admin helper hook. Check elevation manually.

## Implementation details

- Tune sizes, spacing and spring parameters against the mockups. Review
  captures of the composed image on an HDR display.
- How the cache refreshes are scheduled so no still is taken while a
  genie or a closing still is running.
- Demo hooks to show each style without the keyboard
  (`TASKLESS_DEMO_ALTTAB=<style>[,<steps>]`, debug only), as for the
  other panels.
