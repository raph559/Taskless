//! Taskless Search. A single composited window on the pointer's monitor.
//! Apps, their icons and the asynchronous file index are shared with Start.
mod calc;
pub(crate) mod field;
mod input;
mod model;
mod render;

use crate::config::{Color, Config};
use crate::format::Lang;
use crate::gfx::{self, Gfx, Glass, GlassStyle, v3};
use crate::icon::IconImage;
use crate::motion::Motion;
use crate::refraction::{Device, Lens, Refraction};
use crate::shell::{apps::StartApp, files::FoundFile};
use crate::win::{self, Monitor};
pub(crate) use input::Input;
pub(crate) use model::{Command, Item};
pub(crate) use model::{Group, Model};
use std::collections::HashMap;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const WIDTH: f32 = 584.;
const MAX_H: f32 = 544.;
const PAD: f32 = 14.;
const FIELD: f32 = 66.;
const TEXT_X: f32 = 58.;
const HEADER: f32 = 32.;
const ROW: f32 = 44.;
const ICON: f32 = 28.;
const SHADOW: f32 = 24.;
const RESIZE_MS: i64 = 135;
pub(crate) const TIMER_REGION: usize = 1;

/// Align to the physical monitor, so an AppBar at one edge can't pull
/// Search off-center. Respect the work area on a very small display.
fn host_rect(screen: RECT, work: RECT, width: i32, height: i32) -> RECT {
    let axis = |lo: i32, hi: i32, start: i32, end: i32, size: i32| {
        let size = size.min(end - start);
        let pos = (lo + (hi - lo - size) / 2).clamp(start, end - size);
        (pos, pos + size)
    };
    let (left, right) = axis(screen.left, screen.right, work.left, work.right, width);
    let (top, bottom) = axis(screen.top, screen.bottom, work.top, work.bottom, height);
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// The capture surface and HWND stay put. Only the glass and its hit
/// region grow, by the same amount on either side of the midpoint.
fn centered_shape(area: RECT, height: i32) -> RECT {
    let top = area.top + (area.bottom - area.top - height) / 2;
    RECT {
        top,
        bottom: top + height,
        ..area
    }
}

#[derive(Clone, Copy)]
struct Row {
    i: usize,
    y: f32,
    heading: Option<Group>,
}

fn visible(model: &Model, limit: f32) -> Vec<Row> {
    let mut group = None;
    let mut rows = vec![];
    let mut y = FIELD + 3.;
    for (i, item) in model.items.iter().enumerate().skip(model.first) {
        let next = item.group(model.empty);
        let heading = (Some(next) != group).then_some(next);
        if heading.is_some() {
            if group.is_some() {
                y += 6.;
            }
            y += HEADER;
        }
        if y + ROW + PAD > limit && !rows.is_empty() {
            break;
        }
        rows.push(Row { i, y, heading });
        group = Some(next);
        y += ROW;
    }
    rows
}

pub(crate) struct Panel {
    pub hwnd: HWND,
    pub previous: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    glass: Glass,
    area: RECT,
    shape: RECT,
    corner: f32,
    refraction: Option<Refraction>,
    highlight: SpriteVisual,
    surface: CompositionDrawingSurface,
    fonts: render::Fonts,
    lang: Lang,
    s: f32,
    margin: f32,
    width: f32,
    height: f32,
    limit: f32,
    input: Input,
    scroll_x: f32,
    model: Model,
    rows: Vec<Row>,
    icons: HashMap<String, IconImage>,
    last_mouse: Option<(i32, i32)>,
    pressed: Option<Item>,
    dragging: bool,
    wheel: i32,
    copy_error: bool,
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(mut glass) = self.refraction.take() {
            glass.pause();
            crate::log!(
                "search refraction: (drawn, skipped, settled) {:?}",
                glass.counts()
            );
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Panel {
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        lang: Lang,
        monitor: &Monitor,
        previous: HWND,
        icons: HashMap<String, IconImage>,
    ) -> Result<Self> {
        let screen = monitor.work;
        let (sw, sh) = win::rect_wh(&screen);
        let s = monitor
            .scale
            .min(sw as f32 / 360.)
            .min(sh as f32 / 248.)
            .max(0.1);
        let m = (SHADOW * s).round();
        let width = WIDTH.min(((sw as f32 - 2. * m) / s).floor());
        let limit = MAX_H.min(((sh as f32 - 2. * m) / s).floor());
        let pw = (width * s).ceil();
        let ww = (pw + 2. * m) as i32;
        let wh = ((limit * s).ceil() + 2. * m) as i32;
        let window = host_rect(monitor.rect, screen, ww, wh);
        let area = RECT {
            left: m as i32,
            top: m as i32,
            right: ww - m as i32,
            bottom: wh - m as i32,
        };
        let hwnd = win::create_menu_window(class, window)?;
        let build = || -> Result<_> {
            unsafe {
                SetWindowTextW(hwnd, w!("Taskless Search"))?;
            }
            let (target, root) = gfx.target(hwnd)?;
            let style = GlassStyle::parse(&config.dock.glass);
            let corner = config.dock.corner_radius * s;
            let (glass, shadow) = crate::dock::make_glass(gfx, style, corner, config, m, s)?;
            root.Children()?.InsertAtTop(&shadow)?;
            root.Children()?.InsertAtTop(&glass.frame)?;
            // Text needs contrast over a white document. A neutral wash
            // preserves the colors of the desktop and its moving highlights.
            let alpha = match style {
                GlassStyle::Smoked => 64,
                GlassStyle::Frosted => 140,
                GlassStyle::Liquid | GlassStyle::Refraction => 146,
            };
            glass.shade(gfx, Color::rgba(12, 12, 14, alpha))?;
            let highlight_size = ((width - 2. * PAD) * s, ROW * s);
            let mark = gfx.surface(highlight_size.0, highlight_size.1)?;
            gfx.draw(&mark, s, |ctx| {
                let r = gfx::rect(0.5, 0.5, width - 2. * PAD - 1., ROW - 1.);
                let radius = (config.dock.corner_radius * 0.55).min(ROW / 2.);
                gfx::fill_rounded(ctx, r, radius, Color::rgba(255, 255, 255, 37))?;
                gfx::stroke_rounded(ctx, r, radius, 1. / s, Color::rgba(255, 255, 255, 45))
            })?;
            let highlight = gfx.sprite(&mark)?;
            highlight.SetOpacity(0.)?;
            glass.frame.Children()?.InsertAtTop(&highlight)?;
            let surface = gfx.surface(pw, limit * s)?;
            let sprite = gfx.sprite(&surface)?;
            glass.frame.Children()?.InsertAtTop(&sprite)?;
            root.SetCenterPoint(v3(ww as f32 / 2., wh as f32 / 2.))?;
            let fonts = render::Fonts::new(gfx, config)?;
            Ok(Self {
                hwnd,
                previous,
                _target: target,
                root,
                glass,
                area,
                shape: RECT::default(),
                corner,
                refraction: None,
                highlight,
                surface,
                fonts,
                lang,
                s,
                margin: m,
                width,
                height: 0.,
                limit,
                input: Input::default(),
                scroll_x: 0.,
                model: Model::default(),
                rows: vec![],
                icons,
                last_mouse: None,
                pressed: None,
                dragging: false,
                wheel: 0,
                copy_error: false,
            })
        };
        let result = build();
        if result.is_err() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        result
    }

    pub fn show(&mut self, gfx: &Gfx, focus: bool) -> Result<()> {
        gfx.implicit(&self.glass.frame.cast()?, &["Offset", "Size"], Motion::Start.ms(RESIZE_MS))?;
        gfx.implicit(&self.highlight.cast()?, &["Offset", "Opacity"], Motion::Start.ms(105))?;
        self.root.SetOpacity(0.)?;
        self.root.SetScale(windows_numerics::Vector3 {
            X: 0.965,
            Y: 0.965,
            Z: 1.,
        })?;
        gfx.implicit(&self.root.cast()?, &["Opacity", "Scale"], Motion::Start.ms(170))?;
        self.root.SetOpacity(1.)?;
        self.root.SetScale(windows_numerics::Vector3 {
            X: 1.,
            Y: 1.,
            Z: 1.,
        })?;
        unsafe {
            // Showing or growing a window under a stationary mouse can
            // generate WM_MOUSEMOVE. It must not redirect Enter.
            let mut cursor = POINT::default();
            if GetCursorPos(&mut cursor).is_ok()
                && windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut cursor).as_bool()
            {
                self.last_mouse = Some((cursor.x, cursor.y));
            }
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            if focus {
                let _ = SetForegroundWindow(self.hwnd);
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        Ok(())
    }

    /// Just like the dock, show the live, window-excluded capture through
    /// the material. The compositor backdrop stays underneath as a fallback.
    pub fn refract(&mut self, gfx: &Gfx, monitor: &Monitor) -> Result<()> {
        // The dock's pull and saturation, with more diffusion behind text
        // so the lines of an open document don't compete with the results.
        let lens = Lens {
            blur: 9. * self.s,
            ..Lens::frosted(self.shape, self.corner, self.s)
        };
        let capture = Refraction::start(
            Device::shared(&gfx.compositor)?,
            self.hwnd,
            self.area,
            lens,
            crate::hdr::sdr_white(&monitor.name).is_some(),
        )?;
        let brush = gfx
            .compositor
            .CreateSurfaceBrushWithSurface(&capture.surface)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        let (w, h) = win::rect_wh(&self.area);
        let image = self.glass.show_through(
            gfx,
            &brush.cast()?,
            (self.margin, self.margin),
            (w as f32, h as f32),
            None,
        )?;
        self.refraction = Some(capture);
        let fade = gfx.compositor.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0., 0.)?;
        fade.InsertKeyFrame(1., 1.)?;
        fade.SetDuration(Motion::Start.span(120))?;
        image.StartAnimation(h!("Opacity"), &fade)
    }

    pub fn begin_close(&mut self, gfx: &Gfx) -> Result<()> {
        if let Some(glass) = self.refraction.as_mut() {
            glass.pause();
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_REGION);
            let _ = EnableWindow(self.hwnd, false);
        }
        gfx.implicit(
            &self.root.cast()?,
            &["Opacity", "Scale"],
            Motion::Start.ms(crate::start::CLOSE_MS),
        )?;
        self.root.SetOpacity(0.)?;
        self.root.SetScale(windows_numerics::Vector3 {
            X: 0.975,
            Y: 0.975,
            Z: 1.,
        })
    }

    pub fn file_request(&self) -> (&str, i32) {
        (&self.model.file_query, (ICON * self.s).round() as i32)
    }

    pub fn set_apps(
        &mut self,
        gfx: &Gfx,
        preferred: Vec<StartApp>,
        apps: &[StartApp],
    ) -> Result<()> {
        self.model.set_apps(preferred, apps);
        self.update(gfx, false)
    }

    pub fn set_files(
        &mut self,
        gfx: &Gfx,
        query: &str,
        files: Vec<FoundFile>,
        images: &[(String, IconImage)],
    ) -> Result<()> {
        if self.model.add_files(query, files) {
            self.icons.extend(images.iter().cloned());
            self.update(gfx, false)?;
        }
        Ok(())
    }

    pub fn add_icons(&mut self, gfx: &Gfx, images: &[(String, IconImage)]) -> Result<()> {
        self.icons.extend(images.iter().cloned());
        if self.rows.iter().any(|r| {
            self.model.items[r.i]
                .icon()
                .is_some_and(|id| images.iter().any(|(t, _)| t == id))
        }) {
            self.draw(gfx)?;
        }
        Ok(())
    }

    fn update(&mut self, gfx: &Gfx, edited: bool) -> Result<()> {
        if edited {
            self.copy_error = false;
        }
        self.model.update(self.input.text(), self.lang, edited);
        self.arrange(gfx)
    }

    fn arrange(&mut self, gfx: &Gfx) -> Result<()> {
        let model = &mut self.model;
        model.first = model.first.min(model.selected);
        self.rows = visible(model, self.limit);
        if self.rows.last().is_some_and(|r| r.i < model.selected) {
            model.first = model.selected;
            // Fit as many complete rows above the selection as possible.
            while model.first > 0 {
                model.first -= 1;
                if visible(model, self.limit)
                    .last()
                    .is_none_or(|r| r.i < model.selected)
                {
                    model.first += 1;
                    break;
                }
            }
            self.rows = visible(model, self.limit);
        }
        let h = self
            .rows
            .last()
            .map_or(FIELD + 70., |row| row.y + ROW + PAD);
        let s = self.s;
        if self.height != h {
            let shape = centered_shape(self.area, (h * s).ceil() as i32);
            let (w, height) = win::rect_wh(&shape);
            self.glass
                .set_bounds(shape.left as f32, shape.top as f32, w as f32, height as f32)?;
            if let Some(glass) = &self.refraction {
                glass.set_shape(shape);
            }
            self.shape = shape;
            if h >= self.height {
                self.trim_region();
            } else {
                // Allow the old shadow to finish shrinking before clipping.
                unsafe {
                    SetTimer(
                        Some(self.hwnd),
                        TIMER_REGION,
                        Motion::Start.wait(RESIZE_MS as u64) + 20,
                        None,
                    );
                }
            }
            self.height = h;
        }
        if let Some(row) = self.rows.iter().find(|row| row.i == self.model.selected) {
            self.highlight.SetOffset(v3(PAD * s, row.y * s))?;
            self.highlight.SetOpacity(1.)?;
        } else {
            self.highlight.SetOpacity(0.)?;
        }
        self.draw(gfx)
    }

    pub fn trim_region(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_REGION);
        }
        let m = self.margin as i32;
        let region = RECT {
            left: self.shape.left - m,
            top: self.shape.top - m,
            right: self.shape.right + m,
            bottom: self.shape.bottom + m,
        };
        win::set_hit_regions(self.hwnd, &[region]);
    }

    pub fn contains(&self, mut pt: POINT) -> bool {
        unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt) }.as_bool()
            && (self.shape.left..self.shape.right).contains(&pt.x)
            && (self.shape.top..self.shape.bottom).contains(&pt.y)
    }

    pub fn character(&mut self, gfx: &Gfx, unit: u16) -> Result<()> {
        if self.input.character(unit) {
            self.update(gfx, true)?;
        }
        Ok(())
    }

    pub fn key(&mut self, gfx: &Gfx, key: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Result<()> {
        let step = match key {
            VK_UP => -1,
            VK_DOWN => 1,
            VK_TAB if shift => -1,
            VK_TAB => 1,
            VK_PRIOR => -(self.rows.len() as i32),
            VK_NEXT => self.rows.len() as i32,
            _ => {
                let before = self.input.text().to_owned();
                if self.input.key(self.hwnd, key.0, ctrl, shift) {
                    if before != self.input.text() {
                        self.update(gfx, true)?;
                    } else {
                        self.draw(gfx)?;
                    }
                }
                return Ok(());
            }
        };
        self.model
            .step(step, matches!(key, VK_UP | VK_DOWN | VK_TAB));
        self.arrange(gfx)
    }

    pub fn wheel(&mut self, gfx: &Gfx, delta: i16) -> Result<()> {
        self.wheel += delta as i32;
        let step = self.wheel / 120;
        self.wheel %= 120;
        if step != 0 {
            self.model.step(-step, false);
            self.arrange(gfx)?;
        }
        Ok(())
    }

    pub fn selected(&self) -> Option<Item> {
        self.model.items.get(self.model.selected).cloned()
    }

    pub fn copy(&mut self, gfx: &Gfx, value: &str) -> bool {
        if input::copy(self.hwnd, value) {
            return true;
        }
        self.copy_error = true;
        let _ = self.draw(gfx);
        false
    }

    fn coords(&self, (x, y): (i32, i32)) -> (f32, f32) {
        (
            (x - self.shape.left) as f32 / self.s,
            (y - self.shape.top) as f32 / self.s,
        )
    }
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if !(PAD..self.width - PAD).contains(&x) {
            return None;
        }
        self.rows
            .iter()
            .find(|r| (r.y..r.y + ROW).contains(&y))
            .map(|r| r.i)
    }

    pub fn mouse_move(&mut self, gfx: &Gfx, point: (i32, i32)) -> Result<()> {
        if self.last_mouse == Some(point) {
            return Ok(());
        }
        self.last_mouse = Some(point);
        let (x, y) = self.coords(point);
        if self.dragging {
            self.place_cursor(gfx, x, true)?;
        } else if let Some(i) = self.hit(x, y)
            && i != self.model.selected
        {
            self.model.selected = i;
            self.arrange(gfx)?;
        }
        Ok(())
    }

    pub fn mouse_down(&mut self, gfx: &Gfx, point: (i32, i32), shift: bool) -> Result<()> {
        let (x, y) = self.coords(point);
        self.pressed = None;
        if (0.0..FIELD).contains(&y) && (0.0..self.width).contains(&x) {
            if x > self.width - 49. && !self.input.text().is_empty() {
                self.input.clear();
                self.update(gfx, true)?;
            } else {
                self.dragging = true;
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
                self.place_cursor(gfx, x, shift)?;
            }
        } else if let Some(i) = self.hit(x, y) {
            self.pressed = Some(self.model.items[i].clone());
            self.model.selected = i;
            self.arrange(gfx)?;
        }
        Ok(())
    }

    pub fn cancel_drag(&mut self) {
        self.dragging = false;
        self.pressed = None;
    }

    pub fn mouse_up(&mut self, point: (i32, i32)) -> Option<Item> {
        if self.dragging {
            self.dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        let (x, y) = self.coords(point);
        let pressed = self.pressed.take()?;
        let i = self.hit(x, y)?;
        (self.model.items[i] == pressed).then_some(pressed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glass_stays_at_the_display_midpoint_for_every_result_count() {
        for (screen, work, s) in [
            (
                RECT {
                    left: 0,
                    top: 0,
                    right: 2560,
                    bottom: 1440,
                },
                RECT {
                    left: 0,
                    top: 38,
                    right: 2560,
                    bottom: 1440,
                },
                1.25_f32,
            ),
            (
                RECT {
                    left: -1920,
                    top: 270,
                    right: 0,
                    bottom: 1350,
                },
                RECT {
                    left: -1920,
                    top: 270,
                    right: 0,
                    bottom: 1302,
                },
                1.0_f32,
            ),
        ] {
            let host = host_rect(screen, work, (632. * s) as i32, (592. * s) as i32);
            let m = (SHADOW * s).round() as i32;
            let area = RECT {
                left: m,
                top: m,
                right: host.right - host.left - m,
                bottom: host.bottom - host.top - m,
            };
            for h in [136., 159., 291., 462., 507., 544.] {
                let shape = centered_shape(area, (h * s).ceil() as i32);
                assert!(
                    (host.left * 2 + shape.left + shape.right - screen.left - screen.right).abs()
                        <= 1
                );
                assert!(
                    (host.top * 2 + shape.top + shape.bottom - screen.top - screen.bottom).abs()
                        <= 1
                );
            }
        }
    }

    #[test]
    fn compact_display_keeps_the_entire_panel_in_the_work_area() {
        let screen = RECT {
            left: 300,
            top: -600,
            right: 1100,
            bottom: 0,
        };
        let work = RECT {
            top: -540,
            ..screen
        };
        assert_eq!(
            host_rect(screen, work, 632, 540),
            RECT {
                left: 384,
                right: 1016,
                ..work
            }
        );
    }

    #[test]
    fn short_display_still_has_selectable_rows_and_headers() {
        let mut model = Model::default();
        model.update(">", Lang::En, true);
        let rows = visible(&model, 205.);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].heading.is_some());
        assert!(rows[1].heading.is_none());
        model.first = 2;
        assert_eq!(visible(&model, 205.)[0].i, 2);
    }
}
