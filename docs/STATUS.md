# Status

Last updated: 2026-12-20.

## Calendar: centred days, month slides, month and year pickers (2026-12-20)

- Day numbers were top-aligned in their 30-pixel row while their circle
  was centred: digits now sit at the circle's ink centre, week numbers on
  the same line.
- The days, week numbers and weekday row are two pages: changing month
  slides the new month in from its side while the old one slides away
  and fades (260 and 180 ms, `Motion::Panels`). Checked midway with
  `--shot calendar ... snap:`.
- Clicking the month's name zooms out to the year's months, then to the
  decade's years (one more each side); picking zooms back in. The arrows,
  the wheel and Escape follow the level shown.
- The time zone shows its localized name from Windows's ICU ("Heure
  normale d’Europe centrale (UTC+1)") instead of the registry key name.
- Control Center: the Wi-Fi and Bluetooth buttons no longer show their
  blue face for 260 ms as the panel opens.
- The month and year views use short names on a 3 by 4 grid, every name
  on one baseline, with a pill sized to its text for the one shown.
- Update checks: when GitHub's API refuses (60 anonymous requests an
  hour per address, used up here by development checks), Taskless reads
  where `releases/latest` redirects and checks that the installer of
  that tag exists. Checked live while the API answered 403.
- BeamNG.drive minimized itself about a second after each restore: its
  switch to exclusive full screen sends WM_DISPLAYCHANGE, the rebuild
  that follows recreated every dock, and a new topmost window over the
  game took it out of full screen. Docks whose screen is unchanged are
  now kept, as bars already were. The log says how many were kept. Not
  yet tried with the game.

## Clock & Calendar panel, update checker, interactive site, and adaptive bar fix (2026-12-20)

- Clicking the top-bar clock now opens a native frosted-glass Clock &
  Calendar flyout (`src/calendar.rs`, gated by `topbar.own_clock_panel`,
  default `true`, with Windows notifications as fallback). It displays a
  live tabular clock/date/timezone hero updated on `TIMER_CLOCK`, a 6×7
  monthly calendar with locale-aware week starts (Monday in French, Sunday
  in English), ISO-8601 week numbers, a cobalt today badge, conditional
  Today jump pill, mouse-wheel and keyboard navigation (`Left`/`Right`,
  `PageUp`/`PageDown`, `Home`/`T`, `Tab`, `Enter`/`Space`, `Escape`),
  optional DST-aware world clocks (`topbar.world_clocks`), and quick
  Notifications / Date & time actions. Off-screen captures are supported
  via `--shot calendar`.
- Added a native WinHTTP GitHub Releases update checker (`src/updater.rs`,
  zero extra crates, strict RFC 8259 JSON parser, origin-validated URLs,
  and 6-hour cooldown stored in `state.toml`). Automatic checks run once
  10 seconds after startup when `general.check_updates` is enabled.
  Settings -> General now includes an interactive Updates card with live
  status, Check now, Download (installer with release-page fallback), and
  Release notes actions (keyboard-navigable via `Tab` and `Enter`/`Space`,
  previewable off-screen via `--shot settings:general-update`), and an
  available update also adds an entry to the bar menu.
- Fixed adaptive top-bar streaking over wallpapered/illustrated titlebars
  and wide active tabs (`src/topbar.rs`): `keep_background` now measures
  block-level row complexity to flatten multi-color artwork and textured
  backdrops to the dominant background color, strips anti-aliased halos
  and neon side borders around interior active tabs, preserves sidebars,
  2–3 pane splits, lone dividers, and gentle gradients, and fingerprints
  the filtered row to avoid redundant cross-fades on tab switches.
- Upgraded the bilingual (English/French) interactive website tour and
  user guide (`site/**`, `docs/GUIDE.md`, `scripts/build-site.py`) with
  interactive Hardware Detail and Clock & Calendar top-bar popovers, Stage
  pointer edge auto-turn, searchable Settings with independent animation
  speed sliders and update-check demo, an 8-step guided tour, and a full
  French guide section. `python scripts/build-site.py` stages 20
  content-hashed public files in `target/pages`.
- 408 workspace tests pass (382 `taskless` + 26 `taskless-monitor`);
  debug and release Clippy (`--all-targets --locked -D warnings`) are
  clean.

## Hardware detail panels and full-screen dock drag fix (2026-12-20)

- Clicking any hardware stat pill in the top bar (CPU, GPU/VRAM, RAM,
  Network) opens a native frosted-glass detail panel (`src/hardware.rs`)
  anchored beneath the clicked pill with a compositor-gliding tab switcher,
  60-sample interactive scrub charts scaled by `topbar.stats_interval_ms`,
  logical-core micro-bars, multi-GPU switching, present-only NVML sensors,
  unified French/English formatting (`src/format.rs`), keyboard navigation
  (`Left`/`Right`, `Tab`, `Enter`/`Space`, `Escape`), and an Open Task
  Manager action.
- `crates/taskless-monitor` adds a 60-sample `History` ring buffer,
  processor name, memory commit/cache breakdown, network interface and
  since-boot totals, and on-demand top-5 CPU/RAM/GPU process sampling
  (`Monitor::set_details`), which runs only while the detail panel is open
  and stops on every close, outside click, overlay switch, full-screen
  entry, rebuild, or shutdown.
- Fixed a stuck recent-app drag over borderless full-screen windows
  (`src/dock.rs`, `src/app.rs`): when closing Start returned foreground
  focus to the full-screen window mid-drag, Win32 dropped capture above
  the dock and left the icon lifted and faded with its removal label.
  Active dock presses and drags now register bounded mouse/keyboard raw
  input on the host window (`RIDEV_INPUTSINK`), defer destroying closing
  Start windows until the drag ends, handle external release and Escape
  cancellation, clamp diagonal drag hover to the shelf, and abort cleanly
  when another overlay opens.
- 374 workspace tests pass (348 `taskless` + 26 `taskless-monitor`);
  debug and release Clippy (`--all-targets --locked -D warnings`) are
  clean. Verified off-screen with `--shot hardware[:cpu|gpu|ram|net]` in
  French and English and live with `taskless-monitor --example dump`.

## Borderless full-screen detection on startup and focus (2026-12-20)

- Windows does not replay `ABN_FULLSCREENAPP` when Taskless starts or
  rebuilds while a borderless full-screen app is already running, and
  `check_fullscreen` previously required the window to be in
  `fullscreen_known` before hiding the top bar and dock.
- `App::detect_fullscreen` now inspects the topmost visible, unminimized,
  non-click-through app window on each display during `App::start` and
  `App::rebuild` and enters full-screen mode if it is a borderless
  full-screen frame (`!IsZoomed`, no `WS_CAPTION`, raw `GetWindowRect`
  within ±1 px of `rcMonitor`).
- `App::check_fullscreen` (invoked on foreground changes and foreground
  move/resize updates) now also detects unannounced borderless
  full-screen windows, remembers them, and updates the tracked window
  when switching directly between full-screen apps.
- 328 workspace tests pass, Clippy (`--all-targets -D warnings`) and
  the release build are clean. Verified live on relaunch while a
  borderless full-screen game was already open on the primary display:
  the primary top bar and dock hid automatically while the secondary
  display stayed active.

## Settings page transitions and shell-band tray recovery (2026-12-20)

- Switching sections (or entering/leaving search results) in
  src/settings.rs now animates both the page content and section title
  with directional vertical slide and opacity fade (150 ms out, 240 ms
  in, scaled by `Motion::Panels`) while keeping the close button fixed.
  Typing subsequent search characters updates results in place without
  re-triggering the transition. Verified off-screen with `--shot`.
- Opening Windows' native Start/Search flyout raises Explorer's
  `Shell_TrayWnd` from `ZBID_DESKTOP` (band 1) into `ZBID_IMMERSIVE_MOGO`
  (band 6) on `EVENT_OBJECT_UNCLOAKED` and drops it back to band 1 on
  `EVENT_OBJECT_CLOAKED`. Previously, `trayhost::raise` broadcast
  `TaskbarCreated` even when blocked behind band 6 and never waited to
  reclaim first place. The tray host now tracks displacement, skips
  futile broadcasts while blocked, logs the blocking band, uses bounded
  one-shot startup retries (1.5 / 3.5 / 7 s) and reclaims automatically
  on `EVENT_OBJECT_CLOAKED` / `EVENT_SYSTEM_FOREGROUND`.

## Full-screen dock clicks with Start open (2026-12-20)

- Pressing the Windows key over a full-screen app raises Start and that
  screen's dock together. Previously, clicking any dock icon other than
  Start dismissed Start on mouse-down (`WH_MOUSE_LL`), which cleared
  `menu_open` and marked the full-screen dock hidden before mouse-up
  ran, so `Dock::hit` returned `None` and dropped the click.
- Mouse-down over an unobstructed dock icon now leaves Start (and Start
  submenus) open until mouse-up or drag start; `click_item` and window
  previews activate or launch the target while Start still owns the
  foreground and then dismiss Start.
- Dock hold state (`DockHold`) now tracks Start, dock context menus
  (including the handoff while opening a menu), revealed window
  previews, and active left/right/middle presses and drags per dock so
  closing one overlay never hides a full-screen dock out from under
  another. `Dock::set_menu_open` over full screen no longer overwrites
  the desktop auto-hide `hidden` state, so uncovered docks return when
  full screen ends.
- 324 workspace tests pass, Clippy (`--all-targets -D warnings`) and
  the release build are clean. Relaunched on the live desktop via
  Explorer; both taskbars hid and work areas matched.

## Alt+Tab focus and HDR window captures (2026-12-20)

- The Alt+Tab switcher now takes foreground focus when opened
  interactively (leaving debug demos non-activating) so full-screen
  games and raw-input apps stop reacting to pointer and stray key input
  behind the overlay. Cancelling with Escape, clicking outside the items
  or selecting the previous window restores focus to it; clicking
  another window closes the switcher without stealing focus back.
  Elevated foreground windows hand off through the admin helper when
  running. While an opening animation plays, the switcher stays enabled
  until the chosen window takes focus, and auto-minimizing windows do
  not trigger a genie behind the switcher.
- Window snapshots (src/snapshot.rs, used by Alt+Tab stills and copies,
  dock previews and closing ghosts) and genie captures (src/fly.rs) now
  capture in FP16 with their off-screen helper placed nearest to an HDR
  display whenever HDR is enabled, scaling linear scRGB by the display's
  SDR white level and converting scRGB to sRGB in Direct2D before
  drawing into the 8-bit composition surface. Previously, 8-bit WGC
  captures clipped HDR windows above 80 nits (1.0 scRGB): on a 480-nit
  SDR-white display, a 120/60/24-nit scRGB swapchain window captured as
  `(255, 225, 149)` in BGRA8 and now renders at `(137, 99, 63)` through
  the full off-screen Stage switcher pipeline on WARP. Display changes
  clear and refresh cached Alt+Tab stills.
- Moving the pointer past the centre window's left or right edge in
  Stage mode steps the carousel automatically toward that side
  (480 ms near the centre down to 210 ms at the screen edge, clamped
  to the row ends without wrapping), pauses when the pointer returns
  to the centre, leaves the switcher, or keyboard/wheel/click input
  takes over, and ignores the initial cursor position until moved.
- 321 workspace tests pass, Clippy (`--all-targets -D warnings`) and
  the release build are clean. Relaunched on the live desktop via
  Explorer; both taskbars hid, work areas matched, and all initial
  Alt+Tab stills and closing ghosts captured cleanly on HDR.

## Tester feedback: pins, search, icons, speeds, settings (2026-12-20)

- A pin made from an updater's shortcut holds its app's windows. Checked
  with `--diagnose` on an installed Squirrel app whose shortcut names the
  launcher, and with a pin to a version folder since removed.
- The Start menu's search has the caret, selection, clipboard and mouse
  of Taskless Search. Both, and the settings window, share
  src/search/field.rs.
- Six kinds of animation can have a speed of their own. Timed in the
  compositor with `--shot speeds`: a 300 ms animation took 631 ms at
  0.5× and 165 ms at 2×, whatever the general speed.
- The settings window finds settings by typing. Cards have titles, and
  settings without effect leave their page. Checked out of sight with
  `--shot`, in French and English.
- Desktop icons: reserving 330 pixels on a 1080-pixel screen made
  Explorer (build 26300.10251) bring back an old arrangement: 22 of 23
  icons changed place, 14 of them screens. The keeper put them back in
  their cells in two passes. With the strip gone, none differed from the
  start. Quitting and starting the installed build also kept all 23 in
  their cells. Not tried: a game changing the resolution, and
  Windows shut down with icons moved.
- After a sign-in, Explorer kept its main taskbar in z-order band 6. It
  stayed visible over the dock and its strip stayed reserved, since
  `EnumWindows` did not list it. It is now found by class. While it is in
  that band the tray host cannot come first, and other apps' tray icons
  may be missing from the top bar.
- 313 workspace tests pass, Clippy is clean. These changes are in no
  release yet.

## Sound and Control Center without a player (2026-12-19)

- With no Windows media session the panel ends at the sound controls.
  The player, its shadow and the gap above it disappear together. A
  paused track keeps its controls. Closing a player cancels an active
  seek and clears outgoing covers without interrupting a volume drag.
- All 297 workspace tests passed. Clippy passed with warnings denied.
  An off-screen Windows Composition check exercised 12 combinations of
  tiles and panel, mixer and connection views, and initial session state
  at 125% scaling. With simulated tracks, each window returned to its
  original empty height after a track change and session closure.

## Interactive Alt+Tab gallery (2026-12-19)

- The [gallery](https://raph559.github.io/Taskless/?gallery=switch#guide)
  opens on Stage. Visitors can switch between four layouts and select
  windows by click, swipe or arrow keys. The release notes still link
  to the four-panel image at its original URL.
- Checked all four views at six viewport widths from 320 to 1920 px
  in English and French. The gallery and the guided tour keep separate
  keyboard focus. Motion, reduced motion and rapid changes were checked
  in headless Chromium.
- The Pages build now versions all eight CSS and JavaScript URLs by
  content. Combining the interactive page with cached files from
  `d1569c6` reproduced the empty Alt+Tab frame. With the same old files
  available at the original URLs, the rebuilt page loaded all five
  Stage windows and switched between all four layouts.

## Main output slider (2026-12-19)

- The output slider follows pointer motion directly. Dragging no longer
  restarts the 90 ms fill animation or reads the endpoint three times per
  move. Distinct positions still set the Windows volume. Releasing the
  pointer or losing capture reconciles the fill with the output.
- Three tests cover speaker clicks, duplicate writes, mute and the final
  pointer coordinate. All 296 workspace tests passed. Clippy passed for
  all targets with warnings denied. These checks did not change live audio.
- At 125% scaling, an off-screen Windows Composition test moved a
  reference marker and the slider together, twice from 12% to 88% and
  back in 16 ms steps. The median distance from the fill edge to the
  marker fell from 11 px on v0.2.0 (113 distinct positions) to 1 px
  on the fixed build (116 positions). The largest gap fell from 17 px
  to 1 px. The test captured the sound visual alone and used a simulated
  output, so the numbers describe rendering and exclude audio driver time.

## 0.2.0 release and interactive desktop (2026-12-19)

- Published v0.2.0 on GitHub at `42eb2e6`. The downloaded setup matched
  the local package. The main output slider change above came later.
- The tour now has seven dock icons, six guided steps, a day/night
  switch, keyboard navigation and a gallery of the Windows interface.
  The mixer and Control Center share playback, volume and device state.
  The displays demo shows where a window goes on disconnect and return.
  The page uses local examples and never changes Windows settings.
- The [dock settings preview](https://raph559.github.io/Taskless/?demo=settings)
  shares the main dock's magnification curve and shows the chosen glass
  and lighting. Pointer, keyboard and reset checks passed. The sound and
  brightness sliders also retain visible tracks in forced colors.
- Headless checks covered English and French at six viewport widths
  from 320 to 1920 px, keyboard input, fast panel changes, the guided
  steps, transitions and reduced motion. The Pages workflow stages 16
  files including the gallery images used by the 0.2.0 release notes.

## Public downloads and sample data (2026-12-19)

- The site and both READMEs link to the Windows installer on GitHub.
  The site shows the file size, signature status, release notes and
  source. The download link and header layout were checked in both
  languages at eleven viewport widths from 320 to 1920 px.
- The guide, mockups and native previews now use generic examples for
  networks, audio devices and playback. The published v0.2.0 package
  remains unchanged. Its SHA-256 digest matches the local installer.

## 0.2.0 release candidate and initial website (2026-12-19)

- First run now includes a Search tab and the Alt+Space choice in the
  summary. The preview shares the editor, search model and calculator
  with Taskless Search. It uses pinned apps and sample files and never
  launches a result or changes the clipboard. Existing profiles skip setup.
- 293 workspace tests passed including 23 first-run tests. Clippy passed
  for all targets with warnings denied.
- The English and French [interactive tour](https://raph559.github.io/Taskless/)
  demonstrates the dock, Start, Search, Alt+Tab, sound and display choices
  with local examples. Headless checks covered all six dock controls, the
  language links and the guide at six viewport sizes from 320 to 1920 px.
  The initial Pages workflow staged seven files from an explicit list.
  The repository and release assets are separate from that deployment.

## Taskless Search (2026-12-19)

- Alt+Space opens a keyboard-driven search panel on the pointer's
  display. Right-clicking Start on either surface also opens it. The
  shortcut is enabled by default and independent of the Start menu.
  Windows keeps the shortcut if registration fails. Turning off Taskless
  Search in Start and Alt+Tab releases it immediately.
- Search shares Start's application catalog, recent launches, icons and
  single file worker. It asks the Windows index for up to six files and
  folders in the user profile after two characters. The worker no longer
  logs the query. A late reply cannot replace a different search or
  redirect the selected action. Ctrl+Enter selects a file in Explorer.
- Type `>` for predefined commands in either language. Calculations run
  locally and Enter copies the result. A leading `=` distinguishes an
  expression from a date. Neither mode queries the file index.
- Search uses the dock's glass style, corner radius and highlights.
  In refraction mode it captures the desktop behind the panel while
  open, with additional blur for text. The visible panel and its hit
  region stay centered as the list grows or shrinks. Checked seven
  result states on each display, including empty results, the calculator
  and a long command list. The panel stayed within one pixel of centre
  across sizes. Checked it over a white document and dark backgrounds.
- Tested on isolated debug profiles at 125% and 100% in French and
  English. Sent messages to the debug host and panel without taking
  focus. Verified display bounds, keyboard and
  clear-button input, app and file results, calculations, commands,
  Escape and reopening. On the primary, Enter opened Taskless settings.
  Toggling the configuration released and reclaimed the actual shortcut.
  Native taskbars, auto-hide, work areas, configuration and dock
  order matched their baselines after testing. No physical keystrokes or
  live clipboard changes. 289 workspace tests passed, with Clippy clean
  under `-D warnings`.

## Multiple displays, accessible titles and recent apps (2026-12-19)

- The dock and top bar each have an independent display picker. Numbered
  buttons show the monitor model. An explicit selection follows device
  paths where available and falls back to the main display while all
  selected monitors are offline. The notification area follows the first
  enabled bar if there is none on the primary. Tested both pickers in
  French on an isolated profile, including switching presets, individual
  selection, reselection and refreshing the lists after a display event.
- Right-click a running dock item to move its last active window or save
  its current display for future windows. Only the preference goes into
  state.toml. Live window positions are kept in memory. A move by the user
  cancels a pending return. Right-click Start or use Ctrl+Alt+Shift+Home
  to gather windows on the primary. The shortcut is registered only with
  multiple displays and the menu remains available if registration fails.
- A per-monitor DPI-aware test window moved between 125% and 100%
  displays. Its restored frame returned within one pixel. Saving and
  clearing a preference changed which display it reopened on. Moving
  only the maximized frame left the old restore rectangle in place.
  Updating the saved normal placement kept the restored window on the
  intended display. Tests model display loss, reconnection and manual
  cancellation.
- A window could change from maximized to restored while parked during
  launch. Normal launch targets and late changes now clear the reserved
  strip. A test window opening at y=10 landed at y=38
  with size and focus preserved. The app name can move the active window
  on its display after it leaves the bar. Empty space picks the window at
  the press.
- **Remove from recents** lifts and shrinks the icon over 310 ms, starting
  from its current opacity and lift if pulled off. The old shelf and fading
  label keep enough drawing space until the exit completes. Verified both
  gestures on both monitors, swapping which gesture removed the last item.
  The shelf lost 60 or 48 px, then 79 or 63 px with the separator. Captures
  caught a clipped removal label on release. The second pass showed the
  complete label and the clip returned to resting bounds after 359–375 ms.
- Restore animations now use the destination screen's own work-area
  offsets and discard stale geometry. Chromium window events log DPI and
  thumbnail dimensions for comparison with the flight log. The trigger
  for intermittent blur remains unknown. **Refresh display scaling** is
  available from the dock.
- The release build, 266 workspace tests, Clippy with warnings denied and
  the whitespace check passed. Both native taskbars, work areas and
  auto-hide recovered between runs. The local release was relaunched via
  Explorer with the same configuration bytes and dock order. Both
  displays reported brightness by the second attempt.

## Interactive first-run previews (2026-12-19)

- The seven customization tabs share a highlight that slides and
  resizes over 240 ms. The settings slide in from the selected side
  and the new demo fades in over the wallpaper. Windows Composition
  handles the motion. The labels, clock and footer stay in place.
- Checked all seven tabs at 100% and 125% with clicks and arrow keys.
  Reversing direction after 88 ms redirected the highlight in flight.
  At 125%, selecting the same tab again left the controls unchanged.
  Leaving for Review or Desktop mid-transition and returning restored
  the last tab. All 241 workspace tests and Clippy with warnings
  denied passed.
- The Sound and Control Center examples now use the live player's
  track transition. The old cover and text shrink and fade over 200 ms.
  The new ones grow in over 320 ms after a 70 ms delay. A dark tile
  keeps the wallpaper out of the background crossfade. The controls
  and output chooser stay above the artwork. Subsequent skips start
  from the current animation values.
- Checked previous and next in both previews at 100% and 125%. Captures
  showed intermediate frames and stable controls, including two skips
  85 ms apart. The compact output chooser stayed opaque. All 240
  workspace tests and Clippy with warnings denied passed.
- Setup has separate Control Center and Sound tabs. The speaker and
  Control Center icons in the preview bar lead to them directly. The
  Control Center offers tiles, a panel and Windows Quick Settings. Its
  provider choice also controls the mixer. Choosing Windows retains
  the last Taskless layout for switching back.
- The radio lists, two displays, audio outputs, app levels, player and
  volume indicators are local examples. The compact sound block and
  expanded mixer share playback and volume. Only the playing demo uses
  a one-second timer. Leaving the player stops it. No device or audio
  settings are written by the previews.
- Hovering pauses the four Alt+Tab demos in setup. Click, wheel and
  arrow input drive the existing composition visuals. Settings keeps
  its automatic examples. No global keyboard hook runs during setup.
- Verified the read-only preview with window messages and image
  comparisons. All 89 checks passed at 125%, including all four
  switchers and both volume indicators. At 100%, 35 checks passed
  covering the bar shortcuts, both languages, playback and switching
  between the Control Center layouts and mixer. All 239 workspace
  tests passed, as did Clippy with warnings denied.

## Control Center connections (2026-12-19)

- Hardware tests covered audio output switching, Wi-Fi and Bluetooth.
- Wi-Fi and Bluetooth show active connections first, then saved networks
  or paired devices, then nearby choices. A one-pixel divider separates
  Settings. Headers and dividers share the layout used for hit testing
  and never count as actions. A list change cancels a pending row click.
- Opening Bluetooth starts a bounded ten-second search for present,
  unpaired classic and LE devices. Closing the list cancels the search.
  Windows handles new pairings.
- Wi-Fi updates on scan completion without requesting a second scan.
  The earlier automated check used sample data for grouping, profile
  selection and clicks while the radio was off. That check left the
  current network, pairings and radio settings unchanged.

## Monitor reconnection and window scaling (2026-12-19)

- After a monitor returned, Windows reported a work area starting at y=0
  with the 38 px top strip still visible. The 3 px of blending below the
  strip stay outside the reservation. Taskless now keeps the primary
  appbar registered across changes on another screen, repairs lost space
  and refits maximized frames. One extra check runs 1.25 s after rebuild.
- On the live desktop, a simulated work-area loss with a maximized frame
  at y=0 recovered to y=38. A directed display-change notification kept
  the same appbar. A second silent loss during settling also recovered.
  A maximized window on the secondary display stayed in place.
- DDC/CI results update the open Control Center as they arrive. Partial
  reads have up to six retries over 9.45 s of delays. In one restart
  test, a second display responded after 219 ms. When both failed to
  respond initially, they appeared on attempts two and five, within
  2.60 s. The preview also exercised a change of physical device with
  the same number of rows.
- A blurred window showed a repeating five-pixel pattern at 120 DPI.
  Resizing alone left the pattern intact. Moving the
  maximized window to 96 DPI and back to 120 restored sharp text. The
  dock command **Refresh display scaling** offers that recovery for an
  eligible single window. The trigger for blurred drawing is still open.

## Top bar contrast and sound preview (2026-12-19)

- Removed the separate outline from the default Glass groups and reduced
  their tint and edge light over apps. The live bar stays clear over the
  wallpaper. Setup now draws the row over a soft fade into the sky. The
  bar preview uses the same edge light as the live bar and fits both
  light and dark examples on the primary display at 125%.
- On HDR with the glass highlight at 0.2, a composed capture over black
  showed 16 and 18 out of 255 at the top and bottom edges, down from
  49 and 54. The interior
  went from 18 to 14. The empty middle still matched the black window
  across the lower edge of the reserved strip.
- Sound in setup shows the speaker icon's expanded mixer with one
  output, three example sessions and a separate player. Selecting a
  volume indicator previews it alone for 1.5 seconds, then restores
  the selected panel. Setup reads no audio sessions and changes no
  volume levels.
- Checked both panels and both indicators in English at 125% and French
  at 100%, including repeated selection, changing tabs and keeping the
  Windows taskbar. All 199 workspace tests and Clippy with warnings
  denied passed. Both Windows taskbars, work areas and auto-hide matched
  the native baseline on exit. After the Explorer restart the local
  config, dock order and Taskless work areas matched their prior values.

## Stage titles and desktop proportions in setup (2026-12-19)

- Stage attaches a title above each window on its first selection. The
  app icon stays on the lower edge. The title turns with the window and
  fades with its scale, even if the user reverses direction mid-glide.
  Setup and Settings use the same fade. Cards and Icons keep their
  shared caption below the panel.
- Setup fits the monitor's work area into the 704 × 292 DIP desktop.
  Stage uses that scale for the windows, spacing and perspective, with
  minimum sizes for the title and badge. At one scale the top bar's
  text shrank to 3.4 DIPs. The preview now scales the whole row to
  keep the same minimum font as the Stage title
  (8.5 DIPs, or a 19.6 DIP bar). A full tray can still shrink the row
  to fit. The dedicated Top bar page zooms in for reading and clicking.
- Checked the previews in English and French at 125% and 100%, including
  a mid-glide capture, all three tray choices and the hidden icon grid.
  An offscreen run of the native switcher with synthetic entries checked
  rapid reversals, identical and empty titles, wraparound, removal and
  confirmation on both monitors. All 199 workspace tests and Clippy
  with warnings denied passed.
- Applied the build locally and checked the Stage preview after the
  Explorer relaunch. Both monitors returned to their original work
  areas on exit and restart. The configuration and dock order matched
  the pre-update copies.

## Tray and Alt+Tab previews in setup (2026-12-19)

- Setup gets tray artwork from Explorer's notification icon snapshots.
  It asks Explorer which GUIDs or window/ID pairs are still registered
  before displaying them. This works before the tray host starts and
  alongside a running Taskless. The list refreshes when setup opens and
  when the user enters Top bar. A timeout preserves the last complete
  list. Missing or unreadable icons are skipped. Dock pins stay in the dock.
- Like Windows showed promoted icons and a chevron for the rest.
  All showed the full set and None left the system controls.
  The counts agreed with and without the Taskless tray host. Clicking
  the chevron in Top bar opened the icon grid. Escape dismissed it.
- The four Alt+Tab previews in setup and Settings share illustrated
  windows, shell icons and Composition animations. The browser follows
  the HTTPS association. Previews never capture the user's windows.
  Checked both languages at 100% and 125%, including the Stage stacking
  order, and captured the four compact previews for the guide.
- The optimized build and all 195 workspace tests passed. Clippy passed
  with warnings denied. Both Explorer taskbars, work areas and auto-hide
  matched their baselines on exit. The local update preserved the dock
  order and configuration and restored both Taskless work areas.

## Dock order and shorter first run (2026-12-19)

- Settings was the last pin and could not go any farther right. Open
  and pinned apps now share a row. A horizontal drag leaves pin status
  alone. Start, recent apps and the Recycle Bin stay separate. Use
  **Keep in Dock** to pin an app. Pulling a pin or recent app up still
  removes it. The order lives in `state.toml` by app key. Only changes
  to the pins themselves write the pin list in the configuration.
- Checked with window messages to two debug docks at 125% and 100% on
  a separate profile. Moved pinned and open apps past each other
  from either screen, swapped pins with a missing shortcut between
  them and tried dragging a recent app into the row.
  Both docks agreed after every drop and after a restart. No click or
  launch fired. The Explorer taskbars, auto-hide state and work areas
  matched their baselines after quitting and relaunching through Explorer.
- Choosing **Close window** or **Close all windows** from a dock menu
  now gives the dock the same 1.5 seconds as removing a pin or recent
  app. The pointer can return to the dock during that time. The same
  deadline applies if the window underneath changes. Dismissing a menu
  without choosing a command still follows the usual visibility rules.
  The first trial stopped before clicking because the primary dock
  was already expanded. With auto-hide on the second screen, a posted
  click closed the test window within 31 ms. The dock's hit region
  stayed 75 px high through 1.75 s and returned to 2 px at 1.875 s,
  including the slide and clipping delay.
- First launch goes from Desktop straight to Review. Customize opens
  independent tabs with live previews. Back returns to the last
  tab. Setup follows the Windows display language with English as
  fallback. The review explains the changes to Windows and how to quit.
  Release builds accept `--welcome-preview` alongside a running shell
  without writing a configuration. The shell ignores that window so
  it stays out of the dock and recent apps.
- Checked both routes in French and English at 100% and 125% using
  preview windows, keyboard and mouse messages, and captures of the
  windows. Confirmed a new profile, checked the saved options and
  reopened it. Cancel left no file. A double-click on Review did not
  confirm setup. The release preview closed without writing a profile.
  The existing desktop configuration was byte-for-byte unchanged.
  Posted mouse moves alone did not hold the hover long enough to show
  the hidden dock in a capture. A separate offscreen Composition check
  verified that pointing at the hint reveals the dock, a redraw keeps
  it visible and leaving hides it again, at both scales.
- Release build, 190 workspace tests and Clippy with warnings denied
  passed on the Windows GNU toolchain.

## 2026-12-18

### Window rendering and process recovery

- A dock restore could interrupt a native DWM transition, leaving the
  window drawn at its restored size while Windows reported it maximized.
  Taskless now disables transitions before restoring the window at landing.
  `fly::set_transitions` logs each change with its call site.
- A separate blur investigation found an exact pixel match between
  `PrintWindow` and the composed frame. The source image itself showed a
  five-pixel pattern in horizontal and vertical second differences,
  consistent with enlarging a 100% rendering by 1.25. No extra overlay
  or compositor scaling was visible in that sample.
- Moving the window between displays and back restored sharpness.
  Neither 25 minimize and restore cycles nor three Taskless restarts
  reproduced the effect. Those trials omitted the dock opening animation.
  The trigger remains unknown. Compare the source and composed pixels
  at onset and correlate with transition logs before assigning a cause.
- The main process, tray host and setup preview exited together without
  a panic, shutdown counters or a Windows error report. The elevated
  helper survived. The exit occurred around the time the launching
  session ended. The cause remains unconfirmed. Launching through
  Explorer keeps Taskless independent of a temporary session.
- A normal quit logs counters before the message loop exits. A separate
  log records `WM_QUIT`. An abrupt termination can leave the taskbar
  hidden until Taskless restarts or `taskless --restore-taskbar` runs.

### Setup, search and packaging

- New profiles enter setup before the shell starts. Back navigation
  preserves selections, cancellation leaves no file, and confirmation
  persists the choices. Existing profiles skip setup. Diagnostic reads
  no longer create profiles. Both English and French flows were checked.
- The setup dock follows the pointer. The animation preview shares the
  live minimize and restore keyframes through `fly::play_round`.
- Start queries the Windows Search index through OLE DB after a 120 ms
  pause and at least two characters. One worker returns up to six file
  and folder results. Indexed name queries took 12–100 ms. Use
  `taskless --find-files <query>` to inspect results and query time.
- Explorer supplies context actions through `IContextMenu` and
  `QueryContextMenu`. The shell runs the selected verb via `InvokeCommand`.
  `taskless --context-report <target>` lists actions without invoking them.
- The 0.1.0 packaging checks covered silent installation, shortcuts,
  upgrades, locked binaries, binary hashes and removal. The per-user x64
  installer includes the license and third-party notices. Release builds
  remap source paths. Windows CI runs workspace tests and Clippy.

### Control Center and resource use

- Core Audio callbacks track changes to the default output and volume.
  `IAudioMeterInformation` supplies endpoint and per-session peaks every
  33 ms while the panel is open. Each app shows its loudest session.
  `taskless --sound-report` samples the meters.
- System Media Transport Controls supply track and timeline events.
  The compositor advances playback progress in real time. Time labels
  refresh once a second during playback while the panel is open.
  Seeking uses `TryChangePlaybackPositionAsync`.
- A worker owns the DDC/CI monitor handles and coalesces brightness
  writes per display. Calls took about 60 ms. Reads allow up to
  six attempts at 150 ms intervals. Hardware brightness adjustment was
  confirmed. `taskless --brightness-report` reads settings without writes.
- `Windows.Devices.Radios`, WLAN notifications and a Bluetooth watcher
  drive connection updates. Saved Wi-Fi profiles use `WlanConnect`.
  Windows handles new credentials. Bluetooth audio reconnects through
  `KSPROPSETID_BtAudio`. `taskless --bluetooth-report` lists endpoints.
- Startup diagnostics record private memory by phase and identify
  allocations of surfaces and bitmaps of at least 1 MB. A release build
  measured 31 MB after creating the bars and docks. Refraction added
  92 MB with hardware rendering or 54 MB with WARP in that run.
- Alt+Tab captures stills at the size needed for the selected layout.
  Stage reserves 46% of work area width and 60% of its height for the
  selected window. Icons mode skips captures.

## 2026-12-17

### Window management and settings

- The Alt+Tab hook keeps focus with the active app. A release within
  120 ms switches to the previous window. Longer sessions open on the
  pointer's display. Cards, Icons, Stage and the native Windows switcher
  are selectable. A missed Alt release is detected on the next key.
- Dock previews capture stills during a 250 ms hover delay for apps with
  multiple windows. A triangular hit region lets the pointer cross
  neighbouring icons on the way to a preview. An 8-DIP drag threshold
  separates reordering from clicks. Pin order persists in `dock.pinned`.
- Shortcut launches run on a worker thread so window events can arrive
  during shell calls. The close animation uses a cached still because a
  live DWM thumbnail loses its content when the source hides. Showing
  the still before the hide event prevents a frame of background flash.
- `taskless --settings` edits individual keys through `toml_edit` and
  preserves comments. Parsing checks run before and after each edit.
  Resetting all exposed settings first creates `config.toml.bak`.
- `Dock::restyle` and `TopBar::restyle` update existing windows. A dock
  change took 1–16 ms in a debug build versus about 600 ms to rebuild.
  Sliders preview changes during a drag and write on release.
- The optional elevated helper checks protocol versions, limits actions
  to elevated top-level windows and exits after a minute without a client.
  Requests time out after 400 ms. Startup never requests elevation.

## 2026-12-16

### Shell integration and drawing

- Each top bar reserves its own work area. Normal shutdown restored both
  taskbars, the previous auto-hide state and the original work areas.
  Recovery after forced termination was verified with `--restore-taskbar`.
- A separate `--tray-host` process forwards `WM_COPYDATA` to Explorer
  and sends changed icons over a pipe. Isolating the host preserves
  app bar query results. The host exits when the pipe breaks.
- Dock auto-hide responds to overlap on each display. Full-screen
  tracking checks window bounds and location events per monitor.
  Notifications during minimize animations are rechecked after landing.
- The adaptive bar samples eight rows beneath its edge. Two smoothing
  passes preserve thin dividers. HDR calibration compares GDI samples
  with FP16 desktop duplication and caches per-app gains by color.
  `screen_probe --grab` captures the composed result for comparison.
- A minimized window's DWM thumbnail supplies one frame through
  `Windows.Graphics.Capture` in 12–24 ms, including on WARP. The
  compositor animates up to 64 perspective-transformed strips. Across
  30 debug flights, private memory stayed between 135 and 140 MB and
  fell to 70 MB after the capture device was released.
- Refracting glass uses a per-session exclusion list through
  `IDisplayGraphicsCaptureSession::SetWindowExclusionList`. Other screen
  captures still include the dock. Dirty-region filtering suppressed
  feedback from the glass itself, reducing idle redraws from about 290
  to one or two over five seconds. Capture stops when the dock hides.
  The device is released after 60 seconds out of view.

### Rendering measurements

CPU percentages below refer to one logical core. Each comparison uses
the same build and workload within its pair.

| Workload | Renderer | CPU | Private memory |
| --- | --- | ---: | ---: |
| Initial release build, idle for 30 s | GPU | 0.52% | 92.9 MB |
| Initial release build, idle for 30 s | Software | 0.16–0.31% | 41.8 MB |
| Debug build, visible refraction for 20 s | GPU | 0.7% | 140.3 MB |
| Debug build, visible refraction for 20 s | WARP | 7.9% | 96.7 MB |

- `TASKLESS_REFRACTION_WARP=1` shifts blur work to the CPU and keeps
  capture buffers in system memory. A standalone D3D11 device measured
  50.6–52.2 MB private on hardware and 1 MB on WARP.
- A separate 24-second release sample with WARP surfaces measured 0.41%
  CPU, 56.5 MB private memory and a 93 MB working set. Process GPU engines
  registered 0.01%. DWM handled composition and backdrop blur.
