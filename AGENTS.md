# Working on Taskless

Read [docs/STATUS.md](docs/STATUS.md) and [docs/DESIGN.md](docs/DESIGN.md)
before substantive changes. Update STATUS when a milestone moves or a
measurement changes.

## Build and check

```sh
cargo build --release
cargo test --workspace
cargo clippy --workspace --all-targets
cargo run -p taskless-monitor --example dump   # real hardware readings
```

Use `stable-x86_64-pc-windows-gnu`. If `cargo` is not on PATH in a fresh
shell, it is in `%USERPROFILE%\.cargo\bin`.

windows-rs is pinned to 0.61.3, taffy to 0.5 and toml to 0.8. These are the
API versions the code was written against; newer releases (windows 0.101
was current on 2026-12-16) rename and reshape many bindings. Upgrade them
as a dedicated change with a full build and live check, not as a side effect.

## Releasing

Build the installer from a clean checkout of the exact release commit.
The script remaps rustc's paths, builds in `target/dist`, verifies a
pinned NSIS compiler locally and checks both executables for profile paths.

```powershell
.\scripts\build-installer.ps1
```

Check the app and installer bytes for the local user name before uploading.
Run `python scripts/third-party-notices.py` after any dependency change.
Ship only `Taskless-Setup-<version>-x64.exe`. Create GitHub releases
as drafts on the installer's exact commit. The owner publishes them.

## Running it on the owner's desktop

Taskless is live UI: it reserves screen space, and it can hide the Windows
taskbar.
- Tell the owner before launching it. Stop it with `taskless --quit` and
  check that the work areas came back.
- First check whether the owner already has Taskless running
  (`tasklist /FI "IMAGENAME eq taskless.exe"`). Only one instance runs, so a
  test launch silently does nothing and `--quit` would close theirs. Ask,
  or relaunch their build afterwards.
- Start the owner's Taskless through Explorer (`explorer.exe
  <full path>\taskless.exe`), so it does not belong to the agent's session:
  see docs/STATUS.md for the observed shutdown during session changes.
- `hide_native_taskbar` is on by default. After any test run, check that
  both taskbars are visible again and auto-hide is back to its previous
  state.
- Never move the real mouse or type to test interaction while the owner is
  using the PC. Run nothing on screen (restart, test window, recording)
  while they play: look for a game in the log's "full screen started"
  lines and in the running processes first. To screenshot the dock's
  hover state, use `TASKLESS_DEMO_HOVER=<item index>[,<offset in icon
  widths>]` (debug builds only).
- To see a panel without showing anything on screen, use a debug build:
  `taskless --shot settings:animations text:dock save:<file.bmp>` or
  `--shot start ...` (src/shot.rs lists the steps). The window opens far
  from every screen and runs beside the owner's Taskless.
  `--shot speeds` times real animations. `--shot icons` moves the owner's
  desktop icons for five seconds: save `--desktop-report` first.
- The settings window writes the config file. Test it on a copy:
  - debug builds read `TASKLESS_CONFIG=<path>` as the config file;
  - `TASKLESS_DEMO_SETTINGS=<general|dock|bar|animations|look>` opens
    the window without taking the focus;
  - post mouse messages to the `TasklessSettings` window from a
    per-monitor DPI aware process.
- The admin helper (src/shell/elevated.rs) is tested without Windows'
  prompt: start `taskless.exe --elevated-helper` from a debug build with
  `TASKLESS_HELPER_TEST=1`, then run `taskless.exe --helper-probe <hwnd>`
  with the same variable. Never turn `general.manage_admin_windows` on
  for the owner: the install prompt takes their screen.
- The log ends each run with activity counters (window events, taskbar
  re-hides, dock rebinds, bar renders): the first place to look for idle
  work.
- `taskless --diagnose` logs how pinned entries and windows are identified,
  which is the first stop for any app-matching bug.
- On HDR screens, a GDI capture (`BitBlt`, `CopyFromScreen`, `GetPixel`)
  returns each window's own colors before the compositor's SDR
  brightness boost.
  Judge any color or seam with
  `cargo run --release --example screen_probe -- x,y ...`, which reads the
  composed image, and `--patch` to measure a plain GDI window as a
  reference. `--grab x,y,w,h out.bmp` saves an area as displayed, and
  `taskless --glass-preview [seconds]` shows the glass over a light and a
  dark page (it runs beside a running Taskless); `taskless --bar-preview
  [seconds]` shows the top bar's capsule styles over a dark bar, a light
  bar and a wallpaper strip (`TASKLESS_PREVIEW_IMAGE=<file.bmp>`).

## Conventions

- Event-driven only: no polling loops and no render loop. Draw into a
  surface when its content changes; motion is composition properties and
  animations.
  - One exception, the refracting dock glass (`dock.glass =
    "refraction"`, src/refraction.rs): it captures the screen and redraws
    when what is under the glass changes (a video below it means up to
    one drawing per frame). It must stay driven by the capture's frames
    and their dirty regions, skip the echo of its own drawing, and stop
    capturing while the dock is out of sight. Check the log's
    `refraction: (drawn, skipped, settled)` counters after any change
    there.
  - The Control Center's sound meters (src/control.rs `METER_MS`): sound
    has no events, so the output's and each app's peak are read about
    30 times a second, only while the Control Center is open.
  - The genie (src/fly.rs, a window pouring into its dock icon or out of
    it) is composition animations like the rest, but each flight first
    captures one frame of a helper window showing the window's DWM
    thumbnail (Windows.Graphics.Capture), then stops capturing. To see it
    without taking the focus, run a debug build with
    `TASKLESS_DEMO_FLIGHT=TasklessHookTest` and
    `examples/shell_hook_test.rs --wait-open`, and record it with
    `examples/screen_record.rs` (`SCREEN_RECORD_CROP` saves full-size
    frames).
- Every config key has a default, and a bad value must never stop startup.
- Commits follow Conventional Commits (`type(scope): summary`, lowercase,
  72 characters at most) and carry no AI attribution trailers.
