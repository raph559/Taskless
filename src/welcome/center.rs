//! The first-run Control Center only edits a small, in-memory desktop.
//! The master volume, output and player belong to the Sound demo.
use super::*;

const WIDTH: f32 = 198.;
const DETAILS: f32 = 48.;
const MASTER: f32 = DETAILS + 78. + 6.;
const PLAYER: f32 = MASTER + 44. + 6.;
const HEIGHT: f32 = PLAYER + 97.;

pub(super) struct Layout {
    pub bounds: Bounds,
    pub master: Bounds,
    pub player: Bounds,
    scale: f32,
}

impl Layout {
    pub fn new(c: &Choices) -> Self {
        let pad = if c.panel { 5. } else { 0. };
        let scale = (desktop_bottom(c) - 8. - 27.) / (HEIGHT + pad * 2.);
        let x = W - 9.5 - (WIDTH + pad) * scale;
        let y = 27. + pad * scale;
        let block = |top, h| (x, y + top * scale, WIDTH * scale, h * scale);
        Self {
            bounds: block(0., HEIGHT),
            master: block(MASTER, 44.),
            player: block(PLAYER, 97.),
            scale,
        }
    }

    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        (
            (x - self.bounds.0) / self.scale,
            (y - self.bounds.1) / self.scale,
        )
    }

    pub fn opens_mixer(&self, x: f32, y: f32) -> bool {
        let (x, y) = self.local(x, y);
        inside((4., MASTER + 2., 72., 20.), x, y)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Toggle(usize),
    Expand(usize),
    Connect(usize),
    Brightness(usize),
}

pub(super) struct Demo {
    enabled: [bool; 2],
    connected: [usize; 2],
    expanded: Option<usize>,
    levels: [f32; 2],
    drag: Option<usize>,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            enabled: [true; 2],
            connected: [0; 2],
            expanded: None,
            levels: [0.8, 0.54],
            drag: None,
        }
    }
}

impl Demo {
    fn target(&self, x: f32, y: f32) -> Option<Target> {
        if inside((0., 0., WIDTH, 42.), x, y) {
            let i = usize::from(x >= WIDTH / 2.);
            return Some(if x - i as f32 * WIDTH / 2. < 36. {
                Target::Toggle(i)
            } else {
                Target::Expand(i)
            });
        }
        for i in 0..2 {
            if self.expanded.is_some() {
                if inside((4., DETAILS + 14. + 38. * i as f32, WIDTH - 8., 23.), x, y) {
                    return Some(Target::Connect(i));
                }
            } else if inside((8., DETAILS + 18. + 29. * i as f32, WIDTH - 16., 28.), x, y) {
                return Some(Target::Brightness(i));
            }
        }
        None
    }

    pub fn hit(&self, layout: &Layout, x: f32, y: f32) -> bool {
        let (x, y) = layout.local(x, y);
        self.drag.is_some() || self.target(x, y).is_some()
    }

    pub fn cancel_pointer(&mut self) {
        self.drag = None;
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn apply(&mut self, target: Target) {
        match target {
            Target::Toggle(i) => {
                self.enabled[i] = !self.enabled[i];
                if self.expanded == Some(i) {
                    self.expanded = None;
                }
            }
            Target::Expand(i) => {
                self.enabled[i] = true;
                self.expanded = (self.expanded != Some(i)).then_some(i);
            }
            Target::Connect(j) => {
                if let Some(i) = self.expanded.take() {
                    self.connected[i] = j;
                }
            }
            Target::Brightness(i) => self.drag = Some(i),
        }
    }

    pub fn handle(&mut self, msg: &MSG, scale: f32, layout: &Layout) -> bool {
        if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE.0 as usize {
            return self.expanded.take().is_some();
        }
        let (x, y) = layout.local(
            win::x_lparam(msg.lParam) as f32 / scale,
            win::y_lparam(msg.lParam) as f32 / scale,
        );
        match msg.message {
            WM_LBUTTONDOWN => {
                let Some(t) = self.target(x, y) else {
                    return false;
                };
                self.apply(t);
                if self.drag.is_some() {
                    unsafe {
                        let _ = SetCapture(msg.hwnd);
                    }
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONUP if self.drag.is_some() => {}
            _ => return false,
        }
        if let Some(i) = self.drag {
            self.levels[i] = ((x - 9.) / (WIDTH - 18.)).clamp(0., 1.);
            if msg.message == WM_LBUTTONUP {
                self.drag = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
        }
        true
    }

    pub fn draw(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        image: &ID2D1Bitmap1,
        c: &Choices,
        sound: &sound::Demo,
    ) -> Result<()> {
        let layout = Layout::new(c);
        let (x, y, w, h) = layout.bounds;
        let k = layout.scale;
        let glass = |r, radius| {
            frosted(
                ctx,
                image,
                r,
                radius * k,
                Color::rgba(23, 24, 31, 229),
                white(0.16),
            )
        };
        if c.panel {
            let pad = 5. * k;
            glass(rect(x - pad, y - pad, w + 2. * pad, h + 2. * pad), 16.)?;
        }
        // Keep the glass in wallpaper coordinates. Transform the contents
        // together so slider hit areas follow the very same scale.
        for (dy, height) in [(0., 42.), (DETAILS, 78.), (MASTER, 44.)] {
            let tile = rect(x, y + dy * k, w, height * k);
            if c.panel {
                gfx::fill_rounded(ctx, tile, 11. * k, white(0.087))?;
            } else {
                glass(tile, 12.)?;
            }
        }
        let base = gfx::push_transform(ctx, k, x, y);
        let painted = (|| {
            self.controls(gfx, ctx, c.lang)?;
            at(ctx, 0., MASTER, || sound.draw_master(gfx, ctx, c.lang))?;
            let arrow = gfx.text_format("Segoe Fluent Icons", 8., DWRITE_FONT_WEIGHT_NORMAL)?;
            let left = if c.lang == Lang::Fr { 31. } else { 45. };
            gfx::draw_text(
                ctx,
                &gfx.layout("\u{E76C}", &arrow, 18.)?,
                left,
                MASTER + 3.,
                white(0.7),
            )?;
            Ok(())
        })();
        unsafe { ctx.SetTransform(&base) };
        painted
    }

    fn controls(&self, gfx: &Gfx, ctx: &ID2D1DeviceContext, lang: Lang) -> Result<()> {
        let t = |fr: &'static str, en: &'static str| if lang == Lang::Fr { fr } else { en };
        let face = "Segoe UI Variable Text";
        let title = gfx.text_format(face, 10., DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let small = gfx.text_format(face, 9., DWRITE_FONT_WEIGHT_NORMAL)?;
        let icon = gfx.text_format("Segoe Fluent Icons", 11., DWRITE_FONT_WEIGHT_NORMAL)?;
        let chevron = gfx.text_format("Segoe Fluent Icons", 8., DWRITE_FONT_WEIGHT_NORMAL)?;
        let text = |s: &str, f: &IDWriteTextFormat, x, y, h, color| {
            gfx::draw_text(ctx, &gfx.layout(s, f, h)?, x, y, color)
        };
        let names = [[t("Maison", "Home"), "Studio 5G"], ["Buds", "Mini Speaker"]];
        for i in 0..2 {
            let x = WIDTH / 2. * i as f32;
            let on = self.enabled[i];
            let fill = if on {
                Color::rgba(56, 132, 251, 255)
            } else {
                white(0.13)
            };
            gfx::fill_rounded(ctx, rect(x + 8., 9., 24., 24.), 12., fill)?;
            text(
                ["\u{E701}", "\u{E702}"][i],
                &icon,
                x + 14.5,
                9.,
                24.,
                white(1.),
            )?;
            text(
                ["Wi-Fi", "Bluetooth"][i],
                &title,
                x + 36.,
                8.,
                13.,
                white(1.),
            )?;
            let label = if on {
                names[i][self.connected[i]]
            } else {
                t("Inactif", "Off")
            };
            text(label, &small, x + 36., 20., 13., white(0.68))?;
            let arrow = if self.expanded == Some(i) {
                "\u{E70D}"
            } else {
                "\u{E76C}"
            };
            text(arrow, &chevron, x + 89., 0., 42., white(0.74))?;
        }
        if let Some(i) = self.expanded {
            let headings = if i == 0 {
                [
                    t("Réseau enregistré", "Saved network"),
                    t("Autre réseau", "Other network"),
                ]
            } else {
                [
                    t("Appareil jumelé", "Paired device"),
                    t("Autre appareil", "Other device"),
                ]
            };
            for j in 0..2 {
                let top = DETAILS + 38. * j as f32;
                text(headings[j], &small, 10., top, 16., white(0.68))?;
                if self.connected[i] == j {
                    gfx::fill_rounded(ctx, rect(4., top + 15., WIDTH - 8., 22.), 7., white(0.1))?;
                    text("\u{E73E}", &icon, WIDTH - 24., top + 15., 22., white(1.))?;
                }
                text(
                    ["\u{E701}", "\u{E7F6}"][i],
                    &icon,
                    10.,
                    top + 15.,
                    22.,
                    white(0.92),
                )?;
                text(names[i][j], &title, 29., top + 15., 22., white(0.95))?;
            }
        } else {
            text(
                t("Luminosité", "Brightness"),
                &title,
                9.,
                DETAILS + 2.,
                16.,
                white(1.),
            )?;
            for (i, &v) in self.levels.iter().enumerate() {
                let y = DETAILS + 17. + i as f32 * 29.;
                let name = if i == 0 {
                    t("Écran 1", "Display 1")
                } else {
                    t("Écran 2", "Display 2")
                };
                text(name, &small, 9., y, 11., white(0.72))?;
                let value = format!("{:.0}%", v * 100.);
                let b = gfx.layout(&value, &small, 11.)?;
                gfx::draw_text(ctx, &b, WIDTH - 9. - b.width, y, white(0.72))?;
                let track = |w, color| {
                    gfx::fill_rounded(ctx, rect(9., y + 12., w, 14.), (w / 2.).min(7.), color)
                };
                track(WIDTH - 18., white(0.15))?;
                if v > 0. {
                    track((WIDTH - 18.) * v, white(0.9))?;
                }
                let ink = if v > 0.075 {
                    Color::rgba(36, 36, 39, 255)
                } else {
                    white(1.)
                };
                text("\u{E706}", &icon, 15., y + 12., 14., ink)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_preserves_geometry_and_separate_brightness_targets() {
        let mut c = Choices::new(Lang::En);
        let demo = Demo::default();
        for (c_hide, panel) in [(true, false), (true, true), (false, false), (false, true)] {
            c.hide = c_hide;
            c.panel = panel;
            let l = Layout::new(&c);
            assert!(l.player.1 + l.player.3 <= desktop_bottom(&c) - 7.);
            assert!(l.master.1 + l.master.3 < l.player.1);
            for (i, dy) in [36., 65.].into_iter().enumerate() {
                let (x, y) = l.local(
                    l.bounds.0 + 80. * l.scale,
                    l.bounds.1 + (DETAILS + dy) * l.scale,
                );
                assert_eq!(demo.target(x, y), Some(Target::Brightness(i)));
            }
        }
    }

    #[test]
    fn expanding_devices_replaces_the_brightness_targets() {
        let mut d = Demo::default();
        d.apply(Target::Expand(1));
        assert_eq!(d.target(40., DETAILS + 60.), Some(Target::Connect(1)));
        d.apply(Target::Connect(1));
        assert_eq!(d.connected, [0, 1]);
        assert_eq!(d.expanded, None);
        d.apply(Target::Toggle(0));
        assert_eq!(d.enabled, [false, true]);
        assert_eq!(d.levels, [0.8, 0.54]);
    }
}
