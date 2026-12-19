//! Search uses the same editor, ranking, commands and calculator as the
//! live panel. Only the preview's pins and two example paths supply data.
//! No window, global hotkey, clipboard or file index is needed here.
use super::*;
use crate::{
    search::{Group, Input, Item, Model},
    shell::{apps::StartApp, files::FoundFile},
};

const SAMPLES: [&str; 3] = ["photo", ">", "= 18 × 4"];
const WIDTH: f32 = 346.;
const FIELD: f32 = 40.;
const ROW: f32 = 26.;
const HEADER: f32 = 19.;
const VISIBLE: usize = 4;
const LEFT: f32 = (W - WIDTH) / 2.;

#[derive(Default)]
pub(super) struct Demo {
    input: Input,
    model: Model,
    editing: bool,
    wheel: i32,
}

impl Demo {
    pub fn load(&mut self, pins: &[Pin], lang: Lang) {
        let mut apps: Vec<_> = pins
            .iter()
            .enumerate()
            .map(|(i, pin)| StartApp {
                name: pin.name.clone(),
                target: pin.name.clone(),
                icon: i.to_string(),
            })
            .collect();
        apps.push(StartApp {
            name: "Photos".into(),
            target: "Photos".into(),
            icon: String::new(),
        });
        self.model.set_apps(apps, &[]);
        self.example(0, lang);
    }

    pub fn example(&mut self, index: usize, lang: Lang) {
        self.input.clear();
        for unit in SAMPLES[index].encode_utf16() {
            self.input.character(unit);
        }
        self.editing = false;
        self.refresh(lang);
    }

    pub fn matches_example(&self, index: usize) -> bool {
        self.input.text() == SAMPLES[index]
    }

    pub fn blur(&mut self) -> bool {
        std::mem::take(&mut self.editing)
    }

    pub fn refresh(&mut self, lang: Lang) {
        self.wheel = 0;
        self.model.update(self.input.text(), lang, true);
        let query = self.model.file_query.clone();
        if query.is_empty() {
            return;
        }
        let (pictures, album, photo) = match lang {
            Lang::Fr => ("Images", "Photos de voyage", "Photo du jour.jpg"),
            Lang::En => ("Pictures", "Travel photos", "Photo of the day.jpg"),
        };
        let files = [(album, true), (photo, false)]
            .into_iter()
            .filter(|(name, _)| crate::start::rank(name, &query).is_some())
            .map(|(name, dir)| FoundFile {
                name: name.into(),
                path: name.into(),
                folder: if dir { pictures } else { album }.into(),
                dir,
            })
            .collect();
        self.model.add_files(&query, files);
        self.model.update(self.input.text(), lang, true);
    }

    fn rows(&self) -> impl Iterator<Item = (usize, f32, Option<Group>)> + '_ {
        let mut y = FIELD + 2.;
        let mut group = None;
        self.model
            .items
            .iter()
            .enumerate()
            .skip(self.model.first)
            .take(VISIBLE)
            .map(move |(i, item)| {
                let next = item.group(self.model.empty);
                let heading = (group != Some(next)).then_some(next);
                if heading.is_some() {
                    y += HEADER;
                    group = Some(next);
                }
                let top = y;
                y += ROW;
                (i, top, heading)
            })
    }

    pub fn bounds(&self) -> Bounds {
        let height = self
            .rows()
            .last()
            .map_or(FIELD + 42., |(_, y, _)| y + ROW + 9.);
        (LEFT, (HERO - height) / 2., WIDTH, height)
    }

    fn step(&mut self, delta: i32, wrap: bool) {
        self.model.step(delta, wrap);
        self.model.first = self.model.first.clamp(
            (self.model.selected + 1).saturating_sub(VISIBLE),
            self.model.selected,
        );
    }

    /// The field takes input only after a click. Tab always returns to the
    /// form, and Enter never runs a result or advances setup while editing.
    pub fn handle(&mut self, msg: &MSG, scale: f32, lang: Lang, free: bool) -> bool {
        let bounds = self.bounds();
        match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_MOUSEWHEEL => {
                let mut pt = POINT {
                    x: win::x_lparam(msg.lParam),
                    y: win::y_lparam(msg.lParam),
                };
                if msg.message == WM_MOUSEWHEEL {
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(msg.hwnd, &mut pt);
                    }
                }
                let (x, y) = (pt.x as f32 / scale, pt.y as f32 / scale);
                if !inside(bounds, x, y) {
                    return false;
                }
                if msg.message == WM_MOUSEWHEEL {
                    self.wheel -= (msg.wParam.0 >> 16) as i16 as i32;
                    let delta = self.wheel / WHEEL_DELTA as i32;
                    self.wheel %= WHEEL_DELTA as i32;
                    self.step(delta, false);
                    return true;
                }
                let (x, y) = (x - bounds.0, y - bounds.1);
                let hit = self
                    .rows()
                    .find(|&(_, top, _)| (top..top + ROW).contains(&y));
                if msg.message == WM_MOUSEMOVE {
                    if y < FIELD || hit.is_some() {
                        hand_cursor();
                    }
                    return false;
                }
                self.editing = true;
                if y < FIELD {
                    if x > WIDTH - 34. {
                        self.input.clear();
                        self.refresh(lang);
                    } else {
                        // Select the example so a single key replaces it.
                        self.input.key(msg.hwnd, VK_A.0, true, false);
                    }
                } else if let Some((i, ..)) = hit {
                    self.model.selected = i;
                }
                true
            }
            WM_KEYDOWN if free => {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                match key {
                    VK_DOWN | VK_UP => self.step(if key == VK_DOWN { 1 } else { -1 }, true),
                    VK_TAB => return false,
                    _ if !self.editing => return false,
                    VK_ESCAPE | VK_RETURN => self.editing = false,
                    _ => {
                        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                        // Clipboard shortcuts have no side effects in setup.
                        if ctrl && matches!(key, VK_C | VK_X | VK_V) {
                            return false;
                        }
                        if !self.input.key(msg.hwnd, key.0, ctrl, shift) {
                            unsafe {
                                let _ = TranslateMessage(msg);
                            }
                            return false;
                        }
                        if matches!(key, VK_BACK | VK_DELETE) {
                            self.refresh(lang);
                        }
                    }
                }
                true
            }
            WM_CHAR if free && self.editing && self.input.character(msg.wParam.0 as u16) => {
                self.refresh(lang);
                true
            }
            _ => false,
        }
    }

    pub fn draw(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        image: &ID2D1Bitmap1,
        c: &Choices,
        pins: &[Pin],
    ) -> Result<()> {
        if !c.search {
            return window_menu(gfx, ctx, c.lang);
        }
        let (x, y, w, h) = self.bounds();
        let font = "Segoe UI Variable Text";
        let title = gfx.text_format(font, 14., DWRITE_FONT_WEIGHT_NORMAL)?;
        let text = gfx.text_format(font, 10., DWRITE_FONT_WEIGHT_MEDIUM)?;
        let small = gfx.text_format(font, MIN_PREVIEW_FONT, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let glyph = gfx.text_format("Segoe Fluent Icons", 13., DWRITE_FONT_WEIGHT_NORMAL)?;
        let symbol = |ch: char, x: f32, y: f32, height| {
            let b = gfx.layout(&ch.to_string(), &glyph, height)?;
            gfx::draw_text(ctx, &b, x - b.width / 2., y, white(0.9))
        };
        gfx::fill_rounded(
            ctx,
            rect(x - 1., y + 2., w + 2., h + 1.),
            14.,
            Color::rgba(0, 0, 0, 32),
        )?;
        frosted(
            ctx,
            image,
            rect(x, y, w, h),
            13.,
            Color::rgba(12, 12, 14, 156),
            white(0.24),
        )?;
        symbol('\u{E721}', x + 19., y, FIELD)?;
        let value = self.input.text();
        let field = gfx.layout(value, &title, FIELD)?;
        let pos = |at| -> Result<_> { Ok(gfx.layout(&value[..at], &title, FIELD)?.width) };
        let caret = pos(self.input.cursor())?;
        let left = x + 34.;
        let room = w - 70.;
        let origin = left - (caret - room).max(0.);
        if value.is_empty() {
            let placeholder = crate::start::leading(gfx, c.lang.t("search"), &text, room, FIELD)?;
            gfx::draw_text(ctx, &placeholder, left + 3., y, white(0.76))?;
        } else {
            gfx::fill_rounded(ctx, rect(x + w - 26., y + 13., 14., 14.), 7., white(0.2))?;
            let clear = gfx.layout("×", &title, FIELD)?;
            gfx::draw_text(ctx, &clear, x + w - 19. - clear.width / 2., y, white(0.9))?;
        }
        let sel = self.input.selection();
        let start = pos(sel.start)?;
        let end = pos(sel.end)?;
        if self.editing && !sel.is_empty() {
            let l = (origin + start).max(left);
            let r = (origin + end).min(left + room);
            gfx::fill_rounded(ctx, rect(l, y + 10., r - l, 20.), 2., BLUE.with_alpha(0.65))?;
        }
        unsafe {
            ctx.PushAxisAlignedClip(
                &rect(left - 1., y, room + 2., FIELD),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }
        let painted = gfx::draw_text(ctx, &field, origin, y, white(1.));
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        painted?;
        gfx::fill_rounded(
            ctx,
            rect(origin + caret, y + 11., 1.5, 18.),
            0.75,
            LIGHT_BLUE,
        )?;
        gfx::fill_rounded(ctx, rect(x + 13., y + FIELD, w - 26., 1.), 0., white(0.16))?;
        if self.model.items.is_empty() {
            let b = gfx.layout(c.lang.t("no_results"), &text, h - FIELD)?;
            return gfx::draw_text(ctx, &b, x + 14., y + FIELD, white(0.82));
        }
        for (i, top, heading) in self.rows() {
            let top = y + top;
            if let Some(group) = heading {
                let b = gfx.layout(group.label(c.lang), &small, HEADER)?;
                gfx::draw_text(ctx, &b, x + 14., top - HEADER, white(0.82))?;
            }
            let item = &self.model.items[i];
            let mut end = x + w - 15.;
            if i == self.model.selected {
                let r = rect(x + 9., top, w - 18., ROW);
                gfx::fill_rounded(ctx, r, 7., white(0.15))?;
                gfx::stroke_rounded(ctx, r, 7., 0.75, white(0.16))?;
                let action = match (item, c.lang) {
                    (Item::Answer(_), Lang::Fr) => "Copier",
                    (Item::Answer(_), Lang::En) => "Copy",
                    (_, Lang::Fr) => "Ouvrir",
                    (_, Lang::En) => "Open",
                };
                let b = gfx.layout(action, &small, ROW)?;
                symbol('\u{E751}', end - 7., top, ROW)?;
                end -= 18. + b.width;
                gfx::draw_text(ctx, &b, end, top, white(0.9))?;
                end -= 10.;
            }
            match item {
                Item::App(app) => {
                    if let Some(pin) = app.icon.parse::<usize>().ok().and_then(|i| pins.get(i)) {
                        at(ctx, x + 15., top + 5., || {
                            crate::icon::paint(ctx, &pin.icon, 16.);
                            Ok(())
                        })?;
                    } else {
                        gfx::fill_rounded(ctx, rect(x + 15., top + 5., 16., 16.), 4., BLUE)?;
                        symbol('\u{E91B}', x + 23., top, ROW)?;
                    }
                }
                Item::File(file) => {
                    let b = gfx.layout(&file.folder, &small, ROW)?;
                    end -= b.width;
                    gfx::draw_text(ctx, &b, end, top, white(0.8))?;
                    end -= 10.;
                    symbol(item.glyph(), x + 23., top, ROW)?;
                }
                _ => symbol(item.glyph(), x + 23., top, ROW)?,
            }
            let name = crate::start::leading(gfx, item.title(), &text, end - x - 39., ROW)?;
            gfx::draw_text(ctx, &name, x + 39., top, white(1.))?;
        }
        Ok(())
    }
}

fn window_menu(gfx: &Gfx, ctx: &ID2D1DeviceContext, lang: Lang) -> Result<()> {
    let x = (W - WIN_W) / 2.;
    let y = (HERO - WIN_H) / 2.;
    at(ctx, x, y, || draw_app_window(ctx))?;
    let (left, top) = (x + 5., y + 22.);
    let font = gfx.text_format("Segoe UI Variable Text", 10., DWRITE_FONT_WEIGHT_NORMAL)?;
    let labels = match lang {
        Lang::Fr => [
            "Restaurer",
            "Déplacer",
            "Taille",
            "Réduire",
            "Agrandir",
            "Fermer",
        ],
        Lang::En => ["Restore", "Move", "Size", "Minimize", "Maximize", "Close"],
    };
    gfx::fill_rounded(
        ctx,
        rect(left, top, 131., 126.),
        6.,
        Color::rgba(43, 43, 43, 255),
    )?;
    gfx::fill_rounded(ctx, rect(left + 4., top + 23., 123., 19.), 3., white(0.11))?;
    for (i, label) in labels.into_iter().enumerate() {
        let y = top + 4. + i as f32 * 19. + if i == 5 { 4. } else { 0. };
        let b = gfx.layout(label, &font, 19.)?;
        gfx::draw_text(
            ctx,
            &b,
            left + 16.,
            y,
            white(if i == 0 { 0.45 } else { 0.94 }),
        )?;
    }
    gfx::fill_rounded(ctx, rect(left + 4., top + 101., 123., 1.), 0., white(0.16))?;
    gfx::draw_text(
        ctx,
        &gfx.layout("Alt+F4", &font, 19.)?,
        left + 83.,
        top + 103.,
        white(0.8),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_use_local_files_and_the_live_commands_and_calculator() {
        let mut demo = Demo::default();
        demo.load(&[], Lang::En);
        assert_eq!(demo.model.items[0].title(), "Photos");
        assert_eq!(demo.model.items[1].title(), "Travel photos");
        assert!(!demo.model.waiting);
        demo.refresh(Lang::Fr);
        assert_eq!(demo.model.items[1].title(), "Photos de voyage");
        demo.example(1, Lang::Fr);
        assert_eq!(demo.model.items[0].title(), "Réglages de Taskless");
        demo.refresh(Lang::En);
        assert_eq!(demo.model.items[0].title(), "Taskless settings");
        demo.example(2, Lang::En);
        assert!(matches!(&demo.model.items[..], [Item::Answer(a)] if a == "72"));
    }

    #[test]
    fn field_accepts_unicode_and_enter_stays_in_the_demo() {
        let mut demo = Demo::default();
        demo.load(&[], Lang::Fr);
        let (x, y, ..) = demo.bounds();
        let click = MSG {
            message: WM_LBUTTONDOWN,
            lParam: LPARAM((x as isize + 42) | ((y as isize + 20) << 16)),
            ..Default::default()
        };
        assert!(demo.handle(&click, 1., Lang::Fr, false));
        for ch in "> écran".encode_utf16() {
            let msg = MSG {
                message: WM_CHAR,
                wParam: WPARAM(ch as usize),
                ..Default::default()
            };
            assert!(demo.handle(&msg, 1., Lang::Fr, true));
        }
        assert!(!demo.matches_example(0));
        assert_eq!(demo.model.items[0].title(), "Paramètres d’affichage");
        let enter = MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_RETURN.0 as usize),
            ..Default::default()
        };
        assert!(demo.handle(&enter, 1., Lang::Fr, true));
        assert!(!demo.editing);
    }

    #[test]
    fn panel_stays_centered_and_selected_row_visible() {
        let mut demo = Demo::default();
        demo.load(&[], Lang::En);
        for index in 0..SAMPLES.len() {
            demo.example(index, Lang::En);
            for _ in 0..=demo.model.items.len() {
                let (x, y, w, h) = demo.bounds();
                assert_eq!((x * 2. + w, y * 2. + h), (W, HERO));
                assert!(y > 24. && y + h < HERO - TASKBAR_H);
                assert!(demo.rows().any(|(i, _, _)| i == demo.model.selected));
                demo.step(1, true);
            }
        }
    }
}
