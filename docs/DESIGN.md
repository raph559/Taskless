# Taskless design

## Intent

Taskless replaces the Windows 11 taskbar with a glass top bar, a floating
dock and live hardware monitoring. It must stay fully native, event-driven
and cheap at idle.

Non-negotiables from the brief:
- Rust (edition 2024), windows-rs, Win32, Direct2D, DirectWrite,
  Direct3D 11 / DXGI, Windows.UI.Composition, Taffy, Serde + TOML, and PDH
  and NVML for monitoring.
- No Electron, Tauri, WebView2 or embedded web engine.

## Visual direction

- **Layout**: macOS-like, with a thin top bar and a floating dock
  ([mockup](mockups/hybrid-control-center.jpg)).
- **Material**: the "hybrid" glass is the default for V1. It is frosted like
  macOS Sequoia, with some Liquid Glass light on the dock and panels.
  Sequoia-style and Liquid-Glass-style looks must be reachable later through
  settings alone.
- **Dock sections**, separated by thin translucent lines when not empty:
  1. Start button.
  2. Pinned and running apps in one reorderable row. The configuration
     keeps the relative order of pins. State remembers the mixed order
     by app key. Dragging along the row leaves pin status alone.
  3. Recent apps: the last N unpinned apps that were closed, kept across
     restarts.
  4. Utilities (Recycle Bin).

  An app never appears twice.
- **Dock behaviour**:
  - magnification wave on hover;
  - launch bounce;
  - running dot, and a wider mark for the active app;
  - dynamic width that stays centred.

  The grouped-windows preview is
  [the "hybrid" option](mockups/dock-previews-notification.jpg): one icon
  per app, and a glass panel of live thumbnails on hover with a close button
  on each.
- **Panels** share one visual language:

  | Panel | Inspired by |
  |---|---|
  | Control Center | macOS Control Center |
  | Search | Spotlight ([mockup](mockups/spotlight-search.jpg)) |
  | App launcher | Launchpad |
  | Hardware panels | iStat Menus ([network mockup](mockups/network-panel.jpg)) |
  | Clock panel | Calendar |
  | Media | Now Playing |

  **Taskless Search** stays centered on the display under the pointer.
  The panel expands equally above and below the midpoint as results
  arrive, within the usable work area. It shares the dock's glass,
  corner radius and highlights. A neutral shade behind the text and
  extra diffusion in refraction mode keep results legible over documents.
  A translucent selection follows the keyboard or a moving pointer.
  Late results from the Windows index preserve the selected target.
  The parent folder sits beside each filename to help distinguish copies.
  The shortcut can be disabled independently of Start.

  **First run** offers the same shortcut choice with interactive examples.
  The public tour uses the first-run coast wallpaper and Segoe UI. The
  glass dock works as navigation. A single wave introduces magnification.
  Moving the pointer takes over from the wave. Panels open from their
  icons and return to them on close. The guided steps reuse these same
  panels. Reduced motion keeps the controls and skips the choreography.
  The guide below the demo uses a plain background for reading and shows
  the native UI alongside links back into the interactive examples.

- **Customization**: the settings window (src/settings.rs) edits one key
  in the TOML configuration at a time, preserving comments and any
  settings entered by hand.

## Architecture

One process, one UI thread, two helper threads.

- **UI thread**: a Win32 message loop with a `DispatcherQueue` for
  Windows.UI.Composition. Each surface is a borderless, non-activating,
  topmost window created with `WS_EX_NOREDIRECTIONBITMAP`. Its pixels come
  only from a composition visual tree.
  - **Glass**: a host-backdrop brush (`DWMWA_USE_HOSTBACKDROPBRUSH`), which
    gives DWM's blur of what is behind the window. It is topped with a tint
    and a vector rim (`ShapeVisual`) and clipped by a rounded-rectangle
    geometry. Its size is bound by expression animations, so resizing the
    frame resizes everything on the compositor.
  - **Content**: Direct2D/DirectWrite draw into `CompositionDrawingSurface`s,
    only when content changes. The top bar is one surface, redrawn on the
    stats tick, the minute and focus changes. Each dock icon is drawn once.
  - **Motion**: magnification is a warp anchored at the pointer
    (`src/dock_layout.rs`), so the icon under the cursor never slides
    away. Every item's offset and size is an expression of two values in
    a property set: `PointerX` and `Amount`.
    - A mouse move writes one number; the compositor re-evaluates the
      layout every frame.
    - `Amount` fades in and out with a keyframe animation on enter and
      leave.
    - In the default snap mode, `PointerX` tracks the hovered icon's
      centre. When the pointer crosses to another icon, the highlight
      moves over 300 ms (`magnification_snap_ms`) with a slight overshoot.
    - The window's hit region changes only on enter and after the leave
      animation, never per move.

    The first version retargeted about twenty implicit animations and
    reset the hit region on every move. Each region change sent an app-bar
    message to Explorer.
  - **Icons** are read at 256 px. The shell's bitmaps turned out to have
    straight (non-premultiplied) alpha, which had produced light fringes.
    It is detected and converted. Each icon is drawn twice at exact sizes,
    rest and fully magnified, and the larger fades in as the icon grows.
    Mipmapped surfaces would have been simpler, but
    `CompositionSurfaceBrush` rejects them in Win32 apps (E_INVALIDARG).
  - **Renderer**: surfaces are drawn by WARP by default
    (`general.renderer = "software"`); DWM still composes on the GPU.
    In a benchmark, creating a hardware D3D device added about 50 MB of
    private memory and about 45 driver threads for a few small surfaces (see
    STATUS for the numbers). `renderer = "gpu"` switches back.
- **Monitor thread** (`crates/taskless-monitor`) samples at a configurable
  interval (1 s by default) and posts to the UI thread.
  - **CPU**: PDH `% Processor Utility`, overall and per thread, plus the
    effective frequency.
  - **GPU**: PDH `GPU Engine` and `GPU Adapter Memory` cover every vendor,
    with Task Manager's busiest-engine method. NVML is loaded at run time for
    temperature, power, fan and clock.
  - **Network**: `GetIfTable2`, on physical, non-filter interfaces only.
- **Config watcher thread**: a change notification on `%APPDATA%\Taskless`
  posts to the UI thread. The UI debounces it and rebuilds.
- **Window tracking** is event-driven, through `SetWinEventHook` (foreground,
  minimize, show/hide, create/destroy, name, cloak), never polling. It uses
  the taskbar's eligibility rules: visible, not cloaked, not owned, not a
  tool window unless it has `WS_EX_APPWINDOW`.
- **App identity** is the AppUserModelID when there is one (from the window
  property store, the packaged process or the shortcut), or the program path
  otherwise. File Explorer windows are mapped to `Microsoft.Windows.Explorer`
  so they join the pinned File Explorer.
- **Work area**: each top bar is an app bar (`SHAppBarMessage`) that
  reserves its strip, so title bars stay reachable. Windows can extend
  beneath the dock. A full-screen app hides the surfaces on its screen.
  `ABN_POSCHANGED` re-reserves the bars with a debounce.
- **Dock auto-hide** (`dock.auto_hide`, default `"dodge"`):
  - A dock slides out (its stage visual animates down past the window's
    bottom edge) while any shown app window on its screen intersects its
    shelf.
  - While hidden, its hit region is a 2–3 px strip along the screen's
    bottom edge under the shelf, plus a hint bar (72×4 DIP, translucent
    white with a faint dark outline, 5 DIP above the edge). The hint fades
    with the dock. Moving the pointer over it brings the dock back.
    If still covered, it slides out 450 ms after the pointer leaves.
  - Re-checks are debounced (60 ms) after window events. Maximize, snap
    and drag fire only location-change events, so Taskless hooks those
    for the foreground window's process alone (re-hooked on each
    foreground change) and ignores everything but that window's own
    moves.
  - "Any window", not only the active one: with two screens, a
    maximized window on the other screen would otherwise stay covered.
- **Screens** can host the top bar and dock independently, each at the
  screen's DPI. Every dock shows every app. Each surface follows all
  displays, the Windows primary display or a set of display device paths.
  If none of the chosen displays are present it uses the primary for now.
  Window events maintain placement history for each live window. Only
  explicit per-app display preferences persist across restarts. A manual
  drag cancels a pending return. Restoring a minimized window defers the
  move until its animation has finished.
- **Native taskbar**: hidden by default, both `Shell_TrayWnd` and every
  `Shell_SecondaryTrayWnd`. Switching auto-hide on makes Explorer re-show
  its taskbars about 17 times in the next 0.15 s; a window-event hook hides
  them each time, and a timer re-hides them once more. After that, Explorer
  leaves them alone. Its taskbars are found by class: `EnumWindows` leaves
  out the main one while Explorer keeps it in a z-order band of the shell.
- **Desktop icons**: Explorer saves one arrangement per grid (each
  screen's columns and rows) and brings back the last one saved for a
  grid, however old. Reserving a strip or changing the resolution can
  therefore scatter the icons. A thread (src/shell/desktop.rs) remembers
  each icon's cell before Taskless reserves anything, and puts back those
  that left it once the work areas have settled, as well as on quit. It
  reads the icons again as the desktop loses the focus. If Windows shuts
  down first, the next start makes up for it, unless the icons have been
  arranged since. Auto-arranged desktops are left alone.
- **Animation speeds**: the compositor plays everything at
  `general.animation_speed`. A kind with its own speed (`[animations]`,
  src/motion.rs) has its animations written longer or shorter to match.
  Write new animations with `Motion::<kind>.span` and wait for them with
  `Motion::<kind>.wait`.
- **Safety**: the native taskbar's hidden state is persisted. A panic hook,
  the next start, and `--restore-taskbar` all restore it.

## Known platform limits

- **Tray icons** of other apps (Discord, Steam…) only reach the window of
  class `Shell_TrayWnd`. Showing them means hosting that class and
  forwarding to Explorer, as ManagedShell does for RetroBar and Cairo. This
  is the riskiest piece and the most likely to break on Windows updates.
- **Notifications**: the official listener API needs package identity
  (MSIX, possibly self-signed). It cannot trigger a notification's actions or
  open its exact content, and native banners still show unless they are
  disabled.
- **Global app menus** ("File", "Edit" in the top bar, as in the mockups)
  have no general Windows API. They are not planned.
- **CPU temperature and package power** need a kernel driver (WinRing0 is
  flagged by Defender, LibreHardwareMonitor moved to PawnIO). They are not
  shown.
- **Win-key hook**: a low-level keyboard hook does not see keys while an
  elevated window has focus. In that case Start opens natively unless
  Taskless runs elevated.
