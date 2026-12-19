# First run: the dock, the top bar and glass (design)

## Why

Generic icons on bright tiles make it hard to recognise the dock in the
first-run preview. Keep the coastal wallpaper and Taskless title, show
the pinned apps on glass, and extend the same wallpaper behind the
settings.

## Approaches

- **A. Dock.** Redraw only the dock.
- **B. Dock and top bar.** Add the two top bar capsules to the desktop
  preview.
- **C. Full window.** Extend the wallpaper behind the settings and
  darken and blur that area for legibility. This design uses option C.

## Goals

- **Dock.** A glass pill like the real dock: frosted white glass, a thin
  light border and a soft shadow. From left to right it holds the
  Windows logo (Start), a separator, the taskbar pins returned by
  `apps::taskbar_pins`, another separator and the Recycle Bin. Load icons
  the same way as the dock, without coloured tiles. Mark each running
  app with a dot below its icon.
- **Top bar.** On every step, two glass capsules at the top of the
  picture. The left one holds the Windows logo and "Taskless". The right
  one holds Wi-Fi and sound glyphs, then the real date and time in the
  language chosen, as the bar formats them.
- **Bottom.** The whole window shows the picture, blurred and darkened,
  with the sharp picture over its top part and a faint light line at the
  picture's lower edge. The controls change as follows:
  - Segmented controls: translucent white with a faint border; the
    chosen segment is lighter, with white text.
  - Progress: the current dash white, the others faint.
  - Main button: Taskless blue (the Control Center's `RADIO_ON`) with
    white text. Back and Cancel: translucent white.
  - Toggle: blue when on.
  - Review step: its summary in white, with icons in the same blue.
- Keep what exists. The steps, the choices, keyboard use, click areas
  (`Row::bounds`), the saved config, the Alt+Tab mockup on the second
  step and the Windows taskbar strip under the dock when "Keep" is
  chosen all stay as they are.

## Non-goals

- No new step, option or text. The picture and its title stay.
- The Wi-Fi and sound glyphs are fixed, not the radios' state.

## Constraints

- Event-driven: draw on input. The clock is redrawn once a minute, while
  the window is open.
- It must work with no pins: then File Explorer and Settings. It must
  also work with many pins: the first ones that fit.
- It renders through Direct2D into the composition surface as today. The
  blur is drawn only when the window redraws (input, the clock), never on
  animation frames.

## Implementation details

- Sizes and spacing, matched to the mockup at 624 × 556 DIPs.
- Blur method: the Direct2D Gaussian blur effect, or a downscaled copy.
- Text and glyph sizes in the capsules.

## Check

- `--welcome-preview` pictures of the three steps, in French and in
  English, taken with PrintWindow so that nothing else on the screen is
  captured.
- With "Keep", and with no pins.
- At 100 % and 125 % scale.
- The existing welcome tests.
