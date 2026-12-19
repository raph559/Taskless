# Contributing to Taskless

## Website

Run `python scripts/build-site.py` to stage the public site in
`target/pages`. The English and French demos run locally in the browser
with sample data. Keep the public file list explicit. The Pages workflow
publishes that directory from `main` when site files change.

## Report a bug

[Open an issue](https://github.com/raph559/Taskless/issues) with your Taskless
version, Windows build, steps to reproduce, expected result and what happened.
For display issues, include the monitor layout, scaling and HDR settings.

Include the relevant lines from `%LOCALAPPDATA%\Taskless\taskless.log`.
After a restart, check `taskless.old.log` in the same folder. If a dock icon is
missing or grouped incorrectly, run `.\taskless.exe --diagnose` from the Taskless
folder to append pin and window details.

Issues and attachments are public. Share only the lines needed to reproduce
the problem. Check logs and screenshots for names, personal paths, window
titles, device identifiers, networks and notifications before posting.
Use sample data in demos and describe the observed behavior in your own words.

## Build and test

Read [STATUS](docs/STATUS.md) and [DESIGN](docs/DESIGN.md) before substantial
changes. Use stable Rust (edition 2024) on Windows 11 x64. The
`stable-x86_64-pc-windows-gnu` toolchain needs no Visual Studio.

```powershell
cargo build --release
cargo test --workspace
cargo clippy --workspace --all-targets
```

For monitoring changes, check real readings with
`cargo run -p taskless-monitor --example dump`.

### Build the installer

Run `.\scripts\build-installer.ps1` in PowerShell on Windows 11 x64. The
script downloads a pinned MSYS2 build of NSIS, verifies its SHA-256 and
extracts it with `tar.exe` under `target`. The output is
`target\dist\Taskless-Setup-<version>-x64.exe`. CI runs the installer
silently, checks an upgrade with a locked executable, retries with the
file unlocked and verifies removal.

### Test first launch

To exercise both setup paths without starting the shell or changing the
sign-in entry, point a debug build at a new temporary file.

```powershell
$env:TASKLESS_CONFIG = Join-Path $env:TEMP "taskless-$([guid]::NewGuid()).toml"
cargo run --bin taskless -- --welcome-preview
```

Go straight to review, then try **Customize** and switch tabs with the
arrow keys. Check that Back restores the last tab and Escape leaves the
path absent. Confirming writes the file. Repeat the command with the same
path to check that setup is skipped. Release builds and debug builds
without `TASKLESS_CONFIG` run this preview read-only.

### Test the settings window

Taskless runs one instance at a time. Quit any running copy before testing.
The settings window writes to disk. In a fresh PowerShell session, point a
debug build at a temporary copy of your config. If you have no config yet,
Taskless will create one there.

```powershell
$config = "$env:APPDATA\Taskless\config.toml"
$env:TASKLESS_CONFIG = Join-Path $env:TEMP "taskless-$([guid]::NewGuid()).toml"
if (Test-Path -LiteralPath $config) {
    Copy-Item -LiteralPath $config -Destination $env:TASKLESS_CONFIG
}
cargo run --bin taskless
```

Only debug builds honor `TASKLESS_CONFIG`. The test still uses the live desktop
and shared state. Quit with `.\target\debug\taskless.exe --quit` from another terminal.
Check that taskbars, work areas and auto-hide match their previous state.
Debug builds write `taskless-debug.log`.

## Send a change

- Keep the UI event-driven. Redraw only changed content and use composition
  animations. Avoid polling and render loops. [AGENTS.md](AGENTS.md) describes
  the existing exceptions for capture and audio meters.
- Give every config key a default. Invalid values must never prevent startup.
- Keep windows-rs pinned to `0.61.3`. Handle dependency upgrades separately.
- Use Conventional Commits with a lowercase subject of at most 72 characters,
  including the prefix. For example, `fix(dock): keep pinned apps in order`.
- Describe what you tested in the pull request. Update [STATUS](docs/STATUS.md)
  when a milestone or measurement changes.

## Repository layout

| Path | Purpose |
| --- | --- |
| [`src/main.rs`](src/main.rs), [`src/app.rs`](src/app.rs), `src/win.rs` | Command line, application state, window messages and Win32 utilities |
| [`src/topbar.rs`](src/topbar.rs), `src/tray.rs`, `src/hdr.rs` | Top bar, notification area and HDR color matching |
| [`src/dock.rs`](src/dock.rs), `src/dock_layout.rs`, `src/dock_model.rs`, `src/peek.rs` | Dock layout, app grouping and window previews |
| [`src/control.rs`](src/control.rs), `src/osd.rs`, `src/start.rs`, `src/menu.rs` | Control Center, volume indicator, Start panel and menus |
| [`src/switcher.rs`](src/switcher.rs), `src/switcher_model.rs`, `src/switcher_stills.rs`, `src/switch_mockup.rs` | Alt+Tab, window snapshots and the Settings preview |
| [`src/settings.rs`](src/settings.rs), `src/settings_model.rs`, `src/config.rs`, `src/state.rs`, `src/format.rs` | Settings, configuration, saved state and UI text |
| [`src/gfx.rs`](src/gfx.rs), `src/effects.rs`, `src/icon.rs`, `src/refraction.rs` | Drawing, glass effects and icons |
| [`src/fly.rs`](src/fly.rs), `src/fade.rs`, `src/ghost.rs`, `src/snapshot.rs` | Window animations and capture |
| `src/preview.rs`, `src/bar_preview.rs`, `src/menu_preview.rs` | Standalone visual previews |
| [`src/shell/`](src/shell/) | Windows taskbar, app identity, input hooks, device controls and helpers |
| [`crates/taskless-monitor/`](crates/taskless-monitor/) | CPU, GPU, memory and network sampling |
| [`examples/`](examples/) | Hardware and shell probes, test windows and screen capture tools |
