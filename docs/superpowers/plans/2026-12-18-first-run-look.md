# First Run Look Implementation Plan

The first-run preview uses the same glass dock and top bar as the desktop.
It shows taskbar pins with dots under running apps. The wallpaper extends
behind the settings, where a blur keeps the controls legible.

**Architecture:** Only the drawing changes. `welcome.rs` keeps its steps, rows, bounds, keys and saved config. A new pure function chooses the dock's entries. A loader turns them into icons with an open flag, once per dialog. `draw()` paints the blurred picture, the sharp hero, the dock, the bar and the restyled controls into the existing surface. Shared pieces move out of their private homes: the Start logo, the transform helper and the clock text.

**Tech Stack:** Rust 2024, windows-rs 0.61.3, Direct2D/DirectWrite (with the Gaussian blur and saturation effects), Windows.UI.Composition.

**Spec:** `docs/superpowers/specs/2026-12-18-first-run-look-design.md`

## Global Constraints

- The picture and its "Taskless" title stay as they are.
- Event-driven only: redraw on input, plus one clock timer while the window is open (next minute boundary, then every 60 s). No animation frames.
- `Row::bounds`, keyboard handling, `Choices::save` and the existing welcome tests stay unchanged.
- The main button is Taskless blue `Color::rgba(59, 130, 246, 255)` (the Control Center's `RADIO_ON`) with white text.
- With no pins: File Explorer (`C:\Windows\explorer.exe`) and Settings (`shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel`).
- At most `MAX_PINS = 10` icons. Entries that resolve to nothing, and icons that fail to load, are skipped with no gap.
- Debug-only knobs, ignored in release: `TASKLESS_WELCOME_NO_PINS=1` and `TASKLESS_WELCOME_SCREEN=<index>`.

## Review Focus

- A pin whose icon fails to load must leave no hole in the dock (Task 2 skips it).
- Fifteen pinned apps must not overflow the 624-DIP picture (`MAX_PINS`, Task 2 test).
- The French date is longer ("Ven. 18 déc.  16:24"): the right capsule must fit its text (measured in Task 3).
- With "Keep" chosen, the dock sits above the Windows taskbar strip and stays clear of it (Task 3 check).
- On the Alt+Tab step the switcher overlay stays above the top bar, and the bar stays visible around it (Task 3 check).

---

### Task 1: Shared helpers (Start logo, transform, clock text)

**Files:**
- Modify: `src/dock.rs` (`draw_start_logo` becomes `pub(crate)`)
- Modify: `src/control.rs` (`push_transform` moves to `src/gfx.rs` as `pub fn push_transform`; control.rs uses it from there)
- Modify: `src/app.rs` (`App::clock_text` calls the new free function)

**Interfaces:**
- Produces: `pub(crate) fn draw_start_logo(ctx: &ID2D1DeviceContext, px: f32) -> Result<()>` in `crate::dock`.
- Produces: `pub fn push_transform(ctx: &ID2D1DeviceContext, k: f32, dx: f32, dy: f32) -> windows_numerics::Matrix3x2` in `crate::gfx`.
- Produces: `pub(crate) fn clock_text(locale: &str, date_format: &str, time_format: &str) -> String` in `crate::app`, with the current body and capitalization.

- [ ] **Step 1: Write the failing test** in `src/app.rs` tests: `clock_text_formats_with_the_given_locale`. It asserts that `clock_text("en-US", "ddd d MMM", "HH:mm")` has two parts split by two spaces, and that the second part is `HH:MM` (5 chars, a colon at index 2). It also asserts that `clock_text("fr-FR", "ddd d MMM", "HH:mm")` starts with an uppercase letter.
- [ ] **Step 2: Run it:** `cargo test clock_text` fails, because `clock_text` is not defined.
- [ ] **Step 3: Extract** the free `clock_text`. Make `draw_start_logo` `pub(crate)` and move `push_transform` to gfx. `App::clock_text` becomes `clock_text(&self.locale, &self.config.topbar.date_format, &self.config.topbar.time_format)`.
- [ ] **Step 4: Run** `cargo test --workspace` and `cargo clippy --workspace --all-targets`: all pass, with no warnings.
- [ ] **Step 5: Commit** `refactor: share the start logo, the clock text and push_transform`.

### Task 2: The dock's entries and icons

**Files:**
- Modify: `src/welcome.rs`

**Interfaces:**
- Consumes: `apps::taskbar_pins() -> Vec<String>`, `apps::resolve_entry(&str) -> Option<AppInfo>`, `icon::load(&Gfx, &str) -> Option<IconImage>`, `apps::window_identity(HWND) -> Identity`, `Identity::same_app`, `tracker::is_app_window(HWND, u32) -> bool`.
- Produces: `const MAX_PINS: usize = 10;`, `fn dock_entries(pins: Vec<String>) -> Vec<String>` (the fallback when empty, truncated to `MAX_PINS`), `struct Pin { icon: IconImage, open: bool }`, `fn load_pins(gfx: &Gfx) -> Vec<Pin>` and `fn load_bin(gfx: &Gfx) -> Option<IconImage>` (`::{645FF040-5081-101B-9F08-00AA002F954E}`).

- [ ] **Step 1: Write the failing test** `dock_entries_fall_back_and_stop_at_ten`. It asserts that `dock_entries(vec![])` is the two fallback entries, in the order given in Global Constraints. It asserts that 15 entries give the first 10, unchanged and in order.
- [ ] **Step 2: Run** `cargo test dock_entries`: it fails, because `dock_entries` is not defined.
- [ ] **Step 3: Implement** `dock_entries`, `load_pins` and `load_bin`. `load_pins` reads the pins, or `vec![]` when `TASKLESS_WELCOME_NO_PINS` is set in a debug build. It sends them through `dock_entries` and `resolve_entry`, then `icon::load(&app.icon)`, skipping failures. `open` is true when an `is_app_window` top-level window has an identity that `same_app`s the entry's.
- [ ] **Step 4: Run** `cargo test --workspace`: all pass.
- [ ] **Step 5: Commit** `feat(setup): load taskbar pins for the first-run dock`.

### Task 3: Drawing: glass dock, top bar, glass bottom, clock

**Files:**
- Modify: `src/welcome.rs` (`dialog`, `draw`, and a new `fn blurred_picture(ctx, image, w, h) -> Result<()>`)
- Modify: `src/main.rs` (nothing to change if `TASKLESS_WELCOME_SCREEN` is read in `first_run`)

**Interfaces:**
- Consumes: Task 1's `dock::draw_start_logo`, `gfx::push_transform` and `app::clock_text`, and Task 2's `load_pins` and `load_bin`.

Mockup values, in DIPs, for a 624 × 556 window:
- **Dock:** a pill 46 tall, 12 from the picture's bottom (above the Windows strip when "Keep" is chosen), 9 of padding, 32-DIP icons, 7 of gap.
  - Fill white α 0.16, border white α 0.45, radius 16.
  - Separators: 1 × 26, white α 0.4.
  - Open dot: 4 DIPs, white α 0.9, 6 under the icon's bottom.
- **Top bar:** capsules 22 tall, 7 from the top and 8 from the sides, radius 11.
  - Fill white α 0.16, border white α 0.35.
  - Text 11 DIPs semibold, white.
  - Left capsule: the Start logo at 13 DIPs, then "Taskless". Right capsule: glyphs `\u{E70D} \u{E701} \u{E767}` in Segoe Fluent Icons, then `clock_text` with the chosen language's locale.
- **Bottom:**
  - Background: the picture blurred (standard deviation 30 at the window's pixel scale), saturation 1.3, covering the whole window, under black α 0.6. The sharp picture is drawn at 0..248, with a 1-DIP line of white α 0.12 at its lower edge.
  - Segments: fill white α 0.07, border white α 0.10. Selected: white α 0.18, white text. Others: white α 0.65.
  - Hint: white α 0.7. Close glyph: white α 0.7.
  - Dashes: current white, others white α 0.22. Back and Cancel: white α 0.10.
  - Toggle: on is blue with a white knob, off is white α 0.25 with a white knob.
  - Review icons: blue. Focus ring: white α 0.7.

- [ ] **Step 1: Load once** in `dialog`: `pins` and `bin` before the loop. The pins are cached for the dialog's life.
- [ ] **Step 2: Paint** following the values above. Remove the tiles and `icons` glyph tiles. Keep the "Keep" strip and the Alt+Tab overlay as they are.
- [ ] **Step 3: Add the clock timer.** Call `SetTimer(hwnd, 1, ms_to_next_minute)`. On `WM_TIMER`, break to redraw and re-arm 60 000 ms. Kill it on return.
- [ ] **Step 4: Read `TASKLESS_WELCOME_SCREEN`** in `first_run` (debug builds only) to pick the monitor index.
- [ ] **Step 5. Build and check the preview.** Run `cargo build`. Follow the desktop test precautions in `AGENTS.md` and point `TASKLESS_CONFIG` to a missing file in a temporary directory. Capture only the `--welcome-preview` window with PrintWindow on each of the three steps. Compare the results with mockup C. Repeat the check under each condition below.
  - in French (Tab, then Left);
  - with "Keep";
  - with `TASKLESS_WELCOME_NO_PINS=1`;
  - with `TASKLESS_WELCOME_SCREEN` set to the index of a monitor at 125 % scale.

  Check:
  - the dock has no holes, and dots show under the open apps;
  - the date fits its capsule;
  - the bar stays visible around the switcher.
- [ ] **Step 6: Run** `cargo test --workspace` and `cargo clippy --workspace --all-targets`: all pass, with no warnings.
- [ ] **Step 7: Commit** `feat(setup): the first run in glass, with the real dock and top bar`, and record the change in docs/STATUS.md.
