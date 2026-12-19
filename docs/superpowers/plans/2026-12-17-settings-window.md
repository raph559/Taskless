# Settings window implementation plan

The settings window edits `config.toml` and applies changes immediately.

**Architecture:**
- The pure parts live in `src/settings_model.rs` and are unit-tested: the
  table of settings, reading values, layout, hit testing, and the mapping
  between slider position and value.
- The window lives in `src/settings.rs`: composition visuals and Direct2D,
  like `src/menu.rs`.
- `src/config.rs` gains serialization, a safe `set_value`, and a
  `needs_rebuild` comparison.
- `src/app.rs` opens the window, routes its messages, writes, and reloads.

**Tech stack:** Rust 2024; windows-rs 0.61.3; Windows.UI.Composition;
Direct2D/DirectWrite; serde, toml 0.8 and toml_edit 0.22.

**Spec:** [docs/superpowers/specs/2026-12-17-settings-window-design.md](../specs/2026-12-17-settings-window-design.md)

## Global constraints
- Event-driven only: no polling loop and no render loop. The window
  draws only when its content changes.
- Every config key keeps its default, and a bad value never stops
  startup. Never write text that `config::parse` rejects.
- Pinned versions: windows 0.61.3, taffy 0.5, toml 0.8.
- Use lowercase Conventional Commits within 72 characters and follow
  the commit guidelines in `AGENTS.md`.
- Follow the desktop test precautions in `AGENTS.md`. Keep the pointer
  and foreground window undisturbed. Use a scratch config with the
  debug-only `TASKLESS_CONFIG` and `TASKLESS_DEMO_SETTINGS` variables
  and capture the window with `screen_probe --grab`.

## Review focus
1. **A file that already fails to parse.** The window must not overwrite
   it. It shows a notice and the "open the file" button.
   Test: `set_value_refuses_a_broken_file`.
2. **A float such as 1.1 written as 1.100000023841858.** Values are
   rounded to the step in f64.
   Test: `slider_values_round_to_step`.
3. **A setting set to its default.** It is written as a key, and the
   comments are kept.
   Test: `set_value_writes_and_keeps_comments`.
4. **A value outside the table's choices** (for example a hand-written
   `animation_speed = 1.25`). No segment is selected, and nothing
   crashes.
   Test: `choice_index_none_for_unknown_value`.
5. **Moving the window between screens of different DPI.** It is laid
   out again at the new scale. This is checked by hand, by logging the
   scale it was laid out at.

---

### Task 1: Config serialization, safe writes, partial reload
**Files:** `src/config.rs`, `src/app.rs` (`reload_config`,
`config_path` use, `watch_config`).
**Produces:**
- `Config: Serialize`, and `Color` serialized as `#RRGGBBAA`.
- `pub fn value_of(config: &Config, table: &str, key: &str) -> Option<toml::Value>`.
- `pub fn set_value(path: &Path, table: &str, key: &str, value: toml_edit::Value) -> std::io::Result<()>`.
  The result goes through `parse`; on error, nothing is written. A
  missing file starts from `DEFAULT_FILE`.
- `pub fn needs_rebuild(old: &Config, new: &Config) -> bool`. It is false
  when only these changed:
  - `general.{animation_speed, start_at_login, hide_native_taskbar}`;
  - `dock.{auto_hide, minimize_into_dock, minimize_effect, click_minimizes}`;
  - `topbar.stats_interval_ms`.
- `config_path()` honours `TASKLESS_CONFIG` in debug builds only, and the
  config watcher watches `config_path().parent()`.

- [ ] Tests:
  - `serialized_defaults_parse_back` (`toml::to_string(&Config::default())`
    parses back to the defaults);
  - `set_value_writes_and_keeps_comments`;
  - `set_value_keeps_the_comment_after_a_value`;
  - `set_value_refuses_a_broken_file`;
  - `set_value_refuses_an_invalid_value` (writing `dock.auto_hide = 5`
    returns Err, and the file is unchanged);
  - `live_settings_skip_rebuild`.
- [ ] Implement, then run `cargo test` until it passes.
- [ ] `reload_config`: when `needs_rebuild` is false, skip `rebuild()`. If
  `auto_hide` changed, call `update_dodge()`.
- [ ] Commit: `feat(config): write single settings safely and reload in place`.

### Task 2: Settings table and pure layout
**Files:** create `src/settings_model.rs`, and declare it in `src/main.rs`.
**Produces:**
- `pub enum Section { General, Dock, Bar, Animations, Look }`.
- `pub enum Control`:
  - `Toggle`;
  - `Choice(&'static [Opt])`;
  - `Slider { min: f64, max: f64, step: f64, integer: bool, unit: &'static str }`;
  - `Chips(&'static [Opt])`;
  - `OpenFile`.
- `pub struct Opt { value: Val, fr: &str, en: &str }` and
  `pub enum Val { S(&str), F(f64) }`.
- `pub struct Setting { section, table, key, fr, en, fr_sub, en_sub, control }`.
- `pub static SETTINGS: &[Setting]`, with the contents of the spec's
  "Sections" table.
- `pub fn rows(section) -> Vec<RowLayout>`. All values in DIPs: a row is
  48 tall, or 60 with a sub-line; cards have 14 padding and 18 between
  groups.
- `pub fn slider_fraction(...)`, `pub fn slider_value(...)` (rounded to the
  step), `pub fn choice_index(...)`, `pub fn to_toml(...)`.

- [ ] Tests:
  - `every_setting_key_exists_and_kinds_match` (each key is in
    `value_of(&Config::default())`; toggles are bool; sliders are numbers;
    choices are strings or floats);
  - `every_choice_survives_sanitize`;
  - `slider_values_round_to_step`;
  - `choice_index_none_for_unknown_value`;
  - `rows_stack_without_overlap`.
- [ ] Commit: `feat(settings): table of settings and their layout`.

### Task 3: Window framework and app wiring
**Files:** create `src/settings.rs`; modify `src/app.rs`, `src/main.rs`,
`src/win.rs` and `src/format.rs` (the label "Réglages…").
**Window:**
- Created with `WS_EX_NOREDIRECTIONBITMAP` and
  `WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX`.
- `WM_NCCALCSIZE` returns 0. The DWM border colour is set to none.
- 720×540 DIP, centred on the screen under the pointer.
- Glass: tint `(30,32,40,200)`, with a sidebar 200 DIP wide.
**API:**
- `Settings::open(gfx, class, config, lang, section, activate) -> Result<Settings>`
- `handle(msg, wp, lp) -> Option<Action>`
- `sync(config)`
- `destroy()`
**Action** is one of: `Close`, `Write { table, key, value: toml_edit::Value }`, `OpenFile`.
**App:**
- `settings: Option<Settings>`, routed before the menu and surface
  handling.
- Included in `is_own_window`.
- `CMD_CONFIG` opens the window and does not give the focus back.
- `WM_APP_SETTINGS` comes from `taskless --settings`, which calls
  `AllowSetForegroundWindow` for the running process.
- `TASKLESS_DEMO_SETTINGS=<section>` opens the window without taking the
  focus.
- The window is destroyed in `shutdown`.

- [ ] Build. Run a debug build with `TASKLESS_CONFIG` pointing at a
  scratch copy and `TASKLESS_DEMO_SETTINGS=dock`, then grab a screenshot.
- [ ] Commit: `feat(settings): settings window opened from the bar menu`.

### Task 4: Controls, scrolling, writes
**Files:** `src/settings.rs`.
**Controls:**
- Toggle: track 38×22 and knob 18; the colour and the knob's position
  animate.
- Choice: a pill that glides over the selected segment.
- Slider: track, fill and a thumb of 18. Mouse capture while dragging;
  the value is written on release.
- Chips: each selected chip shows an accent pill.
**Scrolling:** the mouse wheel moves the content by 48 DIP per notch,
clamped, with an implicit Offset animation.
**Writes:** each write goes to the app, which calls `set_value`, then
`reload_config`, then `sync`.

- [ ] Post click messages from a DPI-aware test process. Check that the
  toggle flips, the scratch config gains the key and the log shows the
  reload.
- [ ] Capture the Dock section for visual review.
- [ ] Commit: `feat(settings): toggles, choices, sliders and chips`.

### Task 5: Remaining sections, docs, deploy
- [ ] Fill the sections from the spec, and grab a screenshot of each.
- [ ] Update `docs/DESIGN.md` and `docs/STATUS.md` to reflect the new window.
- [ ] Run `cargo clippy --workspace --all-targets` and `cargo test --workspace`.
- [ ] Deploy the release build, then commit and push:
  `feat(settings): every everyday setting in the window`.
