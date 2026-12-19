//! Alt+Tab in setup and Settings. Only the icons come from the shell.
//! The windows are illustrations, drawn once. The compositor owns all
//! motion, including the selected title and the stage's stacking order.

use crate::config::Color;
use crate::format::Lang;
use crate::gfx::{self, Gfx, rect, v2, v3};
use crate::switcher_model::{self as model, size};
use crate::welcome::{MIN_PREVIEW_FONT, PreviewDesktop, WIN_H, WIN_W};
use std::sync::OnceLock;
use windows::Foundation::TimeSpan;
use windows::UI::Composition::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;
use windows_numerics::Vector3;

mod interaction;
pub(crate) use interaction::Preview;
use interaction::{Row, Stage};

const WHITE: Color = Color::rgba(255, 255, 255, 255);
const INK: Color = Color::rgba(18, 24, 39, 255);
const STEP_MS: i64 = 1450;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum App {
    Files,
    Browser,
    Terminal,
    Photos,
    Settings,
}

use App::*;
const WINDOWS: [App; 4] = [Files, Browser, Terminal, Photos];
const ICONS: [App; 5] = [Files, Browser, Terminal, Photos, Settings];
const STAGE: [App; 5] = [Settings, Files, Browser, Terminal, Photos];
const CARD_PATH: [usize; 6] = [0, 1, 2, 3, 2, 1];
// Explorer has two windows. Alt+Tab visits both before moving on.
const ICON_PATH: [usize; 9] = [0, 1, 2, 3, 4, 5, 4, 3, 2];
fn icon_slot(selection: usize) -> usize {
    selection.saturating_sub(1)
}
// Keep neighbours on each side, even at the ends of the trip.
const STAGE_PATH: [usize; 4] = [2, 3, 2, 1];

// Use the browser associated with web links, including on machines
// without Edge. Only its icon and name are needed, never any open tabs.
struct BrowserInfo {
    icon: String,
    title: String,
}

fn browser() -> &'static BrowserInfo {
    use windows::Win32::UI::Shell::*;
    static INFO: OnceLock<BrowserInfo> = OnceLock::new();
    INFO.get_or_init(|| {
        let query = |what| {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let hr = unsafe {
                AssocQueryStringW(ASSOCF_IS_PROTOCOL, what, w!("https"), None, Some(PWSTR(buf.as_mut_ptr())), &mut len)
            };
            if hr.0 == 0 && len > 1 && len as usize <= buf.len() {
                String::from_utf16_lossy(&buf[..len as usize - 1])
            } else {
                String::new()
            }
        };
        let icon = query(ASSOCSTR_EXECUTABLE);
        let name = query(ASSOCSTR_FRIENDLYAPPNAME);
        let name = name.strip_suffix(" Internet Browser").unwrap_or(&name);
        let title = if (1..=24).contains(&name.chars().count()) {
            format!("Taskless – {name}")
        } else {
            "Taskless".to_owned()
        };
        BrowserInfo { icon, title }
    })
}

impl App {
    // The small Settings preview uses document names common to both languages.
    fn title(self, lang: Option<Lang>) -> &'static str {
        match (self, lang) {
            (Files, Some(Lang::Fr)) => "Documents – Explorateur de fichiers",
            (Files, Some(Lang::En)) => "Documents – File Explorer",
            (Files, None) => "Documents",
            (Browser, None) => "Taskless",
            (Browser, Some(_)) => &browser().title,
            (Terminal, _) => "PowerShell – Terminal",
            (Photos, Some(Lang::Fr)) => "Crépuscule.jpg – Photos",
            (Photos, Some(Lang::En)) => "Dusk.jpg – Photos",
            (Photos, None) => "Photos",
            (Settings, Some(Lang::Fr)) => "Paramètres",
            (Settings, Some(Lang::En)) => "Settings",
            (Settings, None) => "Bluetooth",
        }
    }

    pub(crate) fn icon(self, gfx: &Gfx, ctx: &ID2D1DeviceContext, x: f32, y: f32, side: f32) -> Result<()> {
        // Keep only device-independent pixels between style or DPI changes.
        // Never consult running windows, installed-app lists or personal files.
        static CACHE: [OnceLock<Option<crate::icon::Pixels>>; ICONS.len()] = [const { OnceLock::new() }; ICONS.len()];
        let (source, glyph, tint) = match self {
            Files => (r"C:\Windows\explorer.exe", "\u{E8B7}", Color::rgba(220, 147, 15, 255)),
            Browser => (browser().icon.as_str(), "\u{E774}", Color::rgba(0, 149, 179, 255)),
            Terminal => (r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", "\u{E756}", INK),
            Photos => (r"shell:AppsFolder\Microsoft.Windows.Photos_8wekyb3d8bbwe!App", "\u{E91B}", Color::rgba(31, 123, 236, 255)),
            Settings => (r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel", "\u{E713}", Color::rgba(90, 110, 142, 255)),
        };
        if let Some(px) = CACHE[self as usize].get_or_init(|| {
            if source.is_empty() { None } else { crate::icon::pixels(source, 96) }
        }) {
            let image = crate::icon::from_pixels(gfx, px)?;
            let transform = gfx::push_transform(ctx, 1., x, y);
            crate::icon::paint(ctx, &image, side);
            unsafe { ctx.SetTransform(&transform) };
            Ok(())
        } else {
            // Some installations have no associated browser or Store apps.
            gfx::fill_rounded(ctx, rect(x, y, side, side), side * 0.22, tint)?;
            let font = gfx.text_format("Segoe MDL2 Assets", side * 0.64, DWRITE_FONT_WEIGHT_NORMAL)?;
            let block = gfx.layout(glyph, &font, side)?;
            gfx::draw_text(ctx, &block, x + (side - block.width) / 2., y, WHITE)
        }
    }
}

/// The picture of `style` ("cards", "icons", "stage", "windows"), `w` by
/// `h` DIPs at `s` pixels per DIP.
pub fn build(gfx: &Gfx, style: &str, w: f32, h: f32, s: f32) -> Result<ContainerVisual> {
    let c = &gfx.compositor;
    let root = c.CreateContainerVisual()?;
    root.SetSize(v2((w * s).round(), (h * s).round()))?;
    // The desktop, clipped round.
    let desk = gfx.surface((w * s).round(), (h * s).round())?;
    gfx.draw(&desk, s, |ctx| desktop(ctx, w, h))?;
    let desk_sprite = gfx.sprite(&desk)?;
    root.Children()?.InsertAtTop(&desk_sprite)?;
    let clip = c.CreateRoundedRectangleGeometry()?;
    clip.SetCornerRadius(v2(10.0 * s, 10.0 * s))?;
    clip.SetSize(v2((w * s).round(), (h * s).round()))?;
    root.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
    Scene { gfx, root: &root, w, h, s, lang: None }.show(style, None)?;
    Ok(root)
}

/// Setup has its own desktop and language choice.
pub(crate) fn overlay(
    gfx: &Gfx, root: &ContainerVisual, style: &str, (w, h): (f32, f32), s: f32, lang: Lang, desktop: PreviewDesktop,
) -> Result<Preview> {
    Scene { gfx, root, w, h, s, lang: Some(lang) }.show(style, Some(desktop))
}

struct Scene<'a> {
    gfx: &'a Gfx,
    root: &'a ContainerVisual,
    w: f32,
    h: f32,
    s: f32,
    lang: Option<Lang>,
}

impl Scene<'_> {
    fn show(&self, style: &str, setup: Option<PreviewDesktop>) -> Result<Preview> {
        match style {
            "stage" => stage(self, setup),
            "icons" => self.icons(),
            _ => self.strip(style == "windows"),
        }
    }

    fn sprite(&self, r: D2D_RECT_F, paint: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<SpriteVisual> {
        let surface = self.gfx.surface(((r.right - r.left) * self.s).round(), ((r.bottom - r.top) * self.s).round())?;
        self.gfx.draw(&surface, self.s, paint)?;
        let sprite = self.gfx.sprite(&surface)?;
        sprite.SetOffset(v3((r.left * self.s).round(), (r.top * self.s).round()))?;
        self.root.Children()?.InsertAtTop(&sprite)?;
        Ok(sprite)
    }

    fn panel(&self, r: D2D_RECT_F, radius: f32, native: bool) -> Result<()> {
        self.sprite(r, |ctx| {
            let frame = rect(0., 0., r.right - r.left, r.bottom - r.top);
            if native {
                gfx::fill_rounded(ctx, frame, radius, Color::rgba(37, 37, 40, 246))
            } else {
                panel(ctx, frame, radius)
            }
        })?;
        Ok(())
    }

    /// The caption lives in its own plane, always upright. Only one
    /// drawing per distinct title, even on the way back along the row.
    fn captions(&self, top: f32, titles: &[&str], path: &[usize]) -> Result<Vec<SpriteVisual>> {
        let height = caption_h(self.h);
        let font = self.gfx.text_format("Segoe UI", height * 0.53, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let mut captions = Vec::new();
        for (i, &title) in titles.iter().enumerate() {
            let block = self.gfx.layout(title, &font, height)?;
            let w = block.width + height;
            let sprite = self.sprite(rect((self.w - w) / 2., top, w, height), |ctx| {
                panel(ctx, rect(0., 0., w, height), height / 2.)?;
                gfx::draw_text(ctx, &block, height / 2., 0., WHITE)
            })?;
            let fade = scalar(self.gfx, path.len(), |j| if path[j] == i { 1. } else { 0. })?;
            sprite.StartAnimation(h!("Opacity"), &fade)?;
            captions.push(sprite);
        }
        Ok(captions)
    }

    /// Windows puts titles above each thumbnail. Taskless lifts the
    /// selection, with a moving ring between its still and its badge.
    fn strip(&self, native: bool) -> Result<Preview> {
        let (w, h, s) = (self.w, self.h, self.s);
        let k = row_scale(w, h);
        let (gap, pad, cw) = (20. * k, 18. * k, 136. * k);
        let ch = cw * WIN_H / WIN_W;
        let badge = 26. * k;
        let header = if native { 25. * k } else { 0. };
        let pw = 4. * cw + 3. * gap + 2. * pad;
        let ph = 2. * pad + ch + if native { header } else { badge / 2. };
        let x = (w - pw) / 2.;
        let y = if native { (h - ph) / 2. } else { row_top(h, ph, k) };
        let left = |i: usize| x + pad + i as f32 * (cw + gap);
        self.panel(rect(x, y, pw, ph), if native { 11. * k } else { 18. * k }, native)?;
        let path = CARD_PATH;
        let lift = if native { 1. } else { size::CARD_LIFT };
        let dx = cw * (lift - 1.) / 2. + 5. * k;
        let dy = ch * (lift - 1.) / 2. + 5. * k;
        let slots: Vec<_> = (0..WINDOWS.len()).map(|i| rect(left(i) - dx, y + pad - dy, cw + 2. * dx, ch + header + 2. * dy)).collect();
        let mut row = Row::new(slots, lift, false);
        let places = path.map(|i| (row.slots[i].left, row.slots[i].top));
        let mut marker = |line, fill| {
            let shape = looping_marker(self.gfx, &places, (cw + 2. * dx, ch + header + 2. * dy), 9. * k, line, fill, s)?;
            row.markers.push(shape.clone());
            self.root.Children()?.InsertAtTop(&shape)
        };
        marker(None, Some(WHITE.with_alpha(0.13)))?;
        let title = self.gfx.text_format("Segoe UI", 12. * k, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let mut badges = Vec::new();
        for (i, app) in WINDOWS.into_iter().enumerate() {
            let x = left(i);
            let top = y + pad;
            let still = self.sprite(rect(x, top, cw, ch + header), |ctx| {
                if native {
                    app.icon(self.gfx, ctx, 0., 2. * k, 15. * k)?;
                    let label = ["Documents", "Taskless", "Terminal", "Photos"][i];
                    let block = self.gfx.layout(label, &title, 19. * k)?;
                    gfx::draw_text(ctx, &block, 21. * k, 0., WHITE)?;
                }
                gfx::push_transform(ctx, cw / WIN_W, 0., header);
                window(self.gfx, ctx, app, self.lang)
            })?;
            if !native {
                let badge_sprite = self.sprite(rect(x + (cw - badge) / 2., top + ch - badge / 2., badge, badge), |ctx| {
                    app.icon(self.gfx, ctx, 0., 0., badge)
                })?;
                let scale = vector(self.gfx, path.len(), |j| zoom(if path[j] == i { lift } else { 1. }))?;
                still.SetCenterPoint(v3(cw * s / 2., ch * s / 2.))?;
                badge_sprite.SetCenterPoint(v3(badge * s / 2., (badge - ch) * s / 2.))?;
                still.StartAnimation(h!("Scale"), &scale)?;
                badge_sprite.StartAnimation(h!("Scale"), &scale)?;
                row.lifted.push((i, still));
                row.lifted.push((i, badge_sprite.clone()));
                badges.push(badge_sprite);
            }
        }
        marker(Some((WHITE.with_alpha(0.95), (2. * k).max(1.5))), None)?;
        if !native {
            let children = self.root.Children()?;
            for badge in badges {
                children.Remove(&badge)?;
                children.InsertAtTop(&badge)?;
            }
            let titles = WINDOWS.map(|app| app.title(self.lang));
            row.captions = self.captions(y + ph + 10. * k, &titles, &path)?;
        }
        Ok(Preview::row(self, row))
    }

    fn icons(&self) -> Result<Preview> {
        let (w, h, s) = (self.w, self.h, self.s);
        let k = row_scale(w, h);
        let (slot, gap, pad, side) = (size::SLOT * k, size::SLOT_GAP * k, size::CAPSULE_PAD * k, size::ICON * k);
        let pw = ICONS.len() as f32 * (slot + gap) - gap + 2. * pad;
        let ph = slot + 2. * pad;
        let (x, y) = ((w - pw) / 2., row_top(h, ph, k));
        self.panel(rect(x, y, pw, ph), 26. * k, false)?;
        let left = |i: usize| x + pad + i as f32 * (slot + gap);
        let path = ICON_PATH;
        let slots = (0..ICONS.len()).map(|i| rect(left(i), y + pad, slot, slot)).collect();
        let mut row = Row::new(slots, 1.1, true);
        let places = path.map(|i| (left(icon_slot(i)), y + pad));
        let marker = looping_marker(self.gfx, &places, (slot, slot), 15. * k, Some((WHITE.with_alpha(0.35), 1.)), Some(WHITE.with_alpha(0.22)), s)?;
        self.root.Children()?.InsertAtTop(&marker)?;
        row.markers.push(marker);
        let inset = (slot - side) / 2.;
        for (i, app) in ICONS.into_iter().enumerate() {
            let sprite = self.sprite(rect(left(i) + inset, y + pad + inset, side, side), |ctx| app.icon(self.gfx, ctx, 0., 0., side))?;
            sprite.SetCenterPoint(v3(side * s / 2., side * s / 2.))?;
            let scale = vector(self.gfx, path.len(), |j| zoom(if icon_slot(path[j]) == i { row.lift } else { 1. }))?;
            sprite.StartAnimation(h!("Scale"), &scale)?;
            row.lifted.push((i, sprite));
        }
        for i in 0..2 {
            let d = 5. * k;
            let x = left(0) + slot / 2. + (9. * i as f32 - 7.) * k;
            let dot = self.sprite(rect(x, y + pad + slot + k, d, d), |ctx| gfx::fill_rounded(ctx, rect(0., 0., d, d), d / 2., WHITE))?;
            let fade = scalar(self.gfx, path.len(), |j| if path[j] == i { 1. } else { 0.45 })?;
            dot.StartAnimation(h!("Opacity"), &fade)?;
            row.dots.push(dot);
        }
        let mut titles: [_; ICONS.len() + 1] = std::array::from_fn(|i| ICONS[icon_slot(i)].title(self.lang));
        titles[1] = match self.lang {
            None => "Images",
            Some(Lang::Fr) => "Images – Explorateur de fichiers",
            Some(Lang::En) => "Pictures – File Explorer",
        };
        row.captions = self.captions(y + ph + 10. * k, &titles, &path)?;
        Ok(Preview::row(self, row))
    }
}

fn caption_h(h: f32) -> f32 {
    (h * 0.10).clamp(18., 26.)
}

fn row_scale(w: f32, h: f32) -> f32 {
    (w / 704.).min((h - caption_h(h)) / 150.).min(1.)
}

fn row_top(h: f32, panel: f32, k: f32) -> f32 {
    (h - panel - 10. * k - caption_h(h)) / 2.
}

/// A dark wallpaper with two soft glows, and two windows left open on it.
fn desktop(ctx: &ID2D1DeviceContext, w: f32, h: f32) -> Result<()> {
    unsafe {
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: gfx::d2d_color(Color::rgba(28, 34, 72, 255)) },
            D2D1_GRADIENT_STOP { position: 1.0, color: gfx::d2d_color(Color::rgba(64, 30, 62, 255)) },
        ];
        let target: ID2D1RenderTarget = ctx.cast()?;
        let collection = target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let brush = ctx.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: v2(0.0, 0.0),
                endPoint: v2(w, h),
            },
            None,
            &collection,
        )?;
        ctx.FillRectangle(&gfx::rect(0.0, 0.0, w, h), &brush);
    }
    gfx::fill_rounded(ctx, gfx::rect(w * 0.06, h * 0.12, w * 0.42, h * 0.7), 6.0, Color::rgba(255, 255, 255, 10))?;
    gfx::fill_rounded(ctx, gfx::rect(w * 0.55, h * 0.2, w * 0.38, h * 0.62), 6.0, Color::rgba(255, 255, 255, 8))
}

/// As in the Dock and Animations artwork, draw at one reference size.
/// No labels here are taken from the machine.
fn window(gfx: &Gfx, ctx: &ID2D1DeviceContext, app: App, lang: Option<Lang>) -> Result<()> {
    if app == Files {
        return crate::welcome::draw_app_window(ctx);
    }
    let body = rect(0., 0., WIN_W, WIN_H);
    let light = matches!(app, Browser | Settings);
    let ink = if light { INK } else { WHITE };
    gfx::fill_rounded(ctx, body, 8., if light { Color::rgba(228, 235, 245, 255) } else { INK })?;
    let font = gfx.text_format("Segoe UI", 9., DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let (tab, accent) = match app {
        Browser => ("Taskless", Color::rgba(41, 106, 250, 255)),
        Photos => ("Photos", Color::rgba(255, 136, 115, 255)),
        Settings => ("Bluetooth", Color::rgba(15, 103, 199, 255)),
        _ => ("PowerShell", Color::rgba(74, 205, 255, 255)),
    };
    gfx::fill_rounded(ctx, rect(7., 4., 94., 17.), 4., WHITE.with_alpha(if light { 0.9 } else { 0.1 }))?;
    gfx::fill_rounded(ctx, rect(13., 8., 8., 8.), 4., accent)?;
    gfx::draw_text(ctx, &gfx.layout(tab, &font, 17.)?, 26., 4., ink)?;
    gfx::draw_text(ctx, &gfx.layout("—      □      ×", &font, 21.)?, 175., 0., ink.with_alpha(0.8))?;
    match app {
        Browser => {
            gfx::fill_rounded(ctx, rect(7., 23., 222., 13.), 6.5, WHITE)?;
            gfx::draw_text(ctx, &gfx.layout("‹    ›    ↻      Taskless", &font, 13.)?, 14., 23., INK.with_alpha(0.7))?;
            gradient(ctx, rect(0., 40., WIN_W, 92.), 8., &[
                (0., Color::rgba(18, 39, 120, 255)),
                (0.55, Color::rgba(32, 113, 236, 255)),
                (1., Color::rgba(26, 209, 195, 255)),
            ])?;
            let display = gfx.text_format("Segoe UI Variable Display", 31., DWRITE_FONT_WEIGHT_BOLD)?;
            let logo = gfx.layout("Taskless", &display, 41.)?;
            gfx::draw_text(ctx, &logo, (WIN_W - logo.width) / 2., 50., WHITE)?;
            for (i, app) in ICONS.iter().enumerate() {
                app.icon(gfx, ctx, 65. + 22. * i as f32, 94., 17.)?;
            }
        }
        Photos => landscape(ctx)?,
        Settings => {
            let glyph = gfx.text_format("Segoe MDL2 Assets", 13., DWRITE_FONT_WEIGHT_NORMAL)?;
            for (i, (sign, label)) in [("\u{E702}", "Bluetooth"), ("\u{E701}", "Wi-Fi"), ("\u{E767}", "Audio")].into_iter().enumerate() {
                let top = 29. + i as f32 * 31.;
                gfx::fill_rounded(ctx, rect(13., top, 210., 27.), 4., WHITE)?;
                gfx::draw_text(ctx, &gfx.layout(sign, &glyph, 27.)?, 23., top, accent)?;
                gfx::draw_text(ctx, &gfx.layout(label, &font, 27.)?, 45., top, ink)?;
                gfx::fill_rounded(ctx, rect(185., top + 8., 24., 11.), 5.5, accent)?;
                gfx::fill_rounded(ctx, rect(199., top + 10., 7., 7.), 3.5, WHITE)?;
            }
        }
        _ => {
            let code = gfx.text_format("Cascadia Mono", 11., DWRITE_FONT_WEIGHT_NORMAL)?;
            let green = Color::rgba(128, 237, 177, 255);
            for (i, (line, color)) in [
                ("PS > ls", green),
                ("    Documents", WHITE),
                (if lang == Some(Lang::En) { "    Pictures" } else { "    Images" }, WHITE),
                ("    Taskless", accent),
                ("PS > ▏", green),
            ].into_iter().enumerate() {
                let y = 28. + 17. * i as f32;
                gfx::draw_text(ctx, &gfx.layout(line, &code, 16.)?, 12., y, color)?;
                if (1..=3).contains(&i) {
                    gfx::fill_rounded(ctx, rect(19., y + 4., 10., 8.), 1.5, Color::rgba(255, 195, 70, 255))?;
                }
            }
        }
    }
    gfx::stroke_rounded(ctx, rect(0.5, 0.5, WIN_W - 1., WIN_H - 1.), 7.5, 1., WHITE.with_alpha(0.24))
}

fn landscape(ctx: &ID2D1DeviceContext) -> Result<()> {
    gradient(ctx, rect(12., 23., 212., 100.), 2., &[
        (0., Color::rgba(72, 55, 144, 255)),
        (0.48, Color::rgba(250, 112, 129, 255)),
        (0.67, Color::rgba(255, 181, 111, 255)),
        (1., Color::rgba(128, 71, 156, 255)),
    ])?;
    gfx::fill_rounded(ctx, rect(125., 49., 36., 36.), 18., Color::rgba(255, 228, 157, 255))?;
    for (i, width) in [36., 22., 31., 15., 22., 8.].into_iter().enumerate() {
        gfx::fill_rounded(ctx, rect(143. - width / 2., 88. + i as f32 * 4., width, 1.5), 1., WHITE.with_alpha(0.55))?;
    }
    // Two ridges framing the water.
    unsafe {
        let factory = ctx.GetFactory()?;
        for (points, color) in [
            ([(12., 56.), (47., 68.), (80., 59.), (113., 80.), (145., 86.), (176., 73.), (196., 79.), (224., 61.), (224., 91.), (12., 87.)], Color::rgba(103, 56, 122, 240)),
            ([(12., 69.), (54., 78.), (68., 91.), (119., 96.), (88., 107.), (155., 118.), (187., 98.), (224., 83.), (224., 123.), (12., 123.)], Color::rgba(38, 32, 76, 255)),
        ] {
            let path = factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(v2(points[0].0, points[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for (x, y) in &points[1..] {
                sink.AddLine(v2(*x, *y));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(color), None)?;
            ctx.FillGeometry(&path, &brush, None);
        }
    }
    Ok(())
}

fn gradient(ctx: &ID2D1DeviceContext, r: D2D_RECT_F, radius: f32, colors: &[(f32, Color)]) -> Result<()> {
    unsafe {
        let stops: Vec<_> = colors.iter().map(|&(position, c)| D2D1_GRADIENT_STOP { position, color: gfx::d2d_color(c) }).collect();
        let target: ID2D1RenderTarget = ctx.cast()?;
        let collection = target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let brush = ctx.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: v2(r.left, r.top),
                endPoint: v2(r.left, r.bottom),
            },
            None,
            &collection,
        )?;
        ctx.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &brush);
    }
    Ok(())
}

/// A glass panel: dark, translucent, a fine light edge.
fn panel(ctx: &ID2D1DeviceContext, r: D2D_RECT_F, radius: f32) -> Result<()> {
    gradient(ctx, r, radius, &[
        (0., Color::rgba(33, 54, 91, 220)),
        (1., Color::rgba(13, 21, 40, 226)),
    ])?;
    gfx::stroke_rounded(
        ctx,
        gfx::rect(r.left + 0.5, r.top + 0.5, r.right - r.left - 1.0, r.bottom - r.top - 1.0),
        radius,
        1.0,
        Color::rgba(255, 255, 255, 84),
    )
}

/// A rounded outline (or fill) whose place loops over `places` (DIPs),
/// staying a moment on each.
fn looping_marker(
    gfx: &Gfx,
    places: &[(f32, f32)],
    size: (f32, f32),
    radius: f32,
    line: Option<(Color, f32)>,
    fill: Option<Color>,
    s: f32,
) -> Result<ShapeVisual> {
    let c = &gfx.compositor;
    let v = c.CreateShapeVisual()?;
    v.SetSize(v2((size.0 * s).round() + 4.0, (size.1 * s).round() + 4.0))?;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    let stroke = line.map_or(0.0, |l| l.1 * s);
    geometry.SetOffset(v2(stroke / 2.0, stroke / 2.0))?;
    geometry.SetSize(v2((size.0 * s).round() - stroke, (size.1 * s).round() - stroke))?;
    geometry.SetCornerRadius(v2(radius * s, radius * s))?;
    let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
    if let Some((color, _)) = line {
        shape.SetStrokeBrush(&c.CreateColorBrushWithColor(gfx::ui_color(color))?)?;
        shape.SetStrokeThickness(stroke)?;
    }
    if let Some(color) = fill {
        shape.SetFillBrush(&c.CreateColorBrushWithColor(gfx::ui_color(color))?)?;
    }
    v.Shapes()?.Append(&shape)?;
    let motion = vector(gfx, places.len(), |i| v3((places[i].0 * s).round(), (places[i].1 * s).round()))?;
    v.StartAnimation(h!("Offset"), &motion)?;
    Ok(v)
}

// Leave the first choice in place while the page opens. Each glide
// ends exactly on the next beat, including the return to the start.
fn times(i: usize, n: usize) -> (f32, f32) {
    let end = (i + 1) as f32 / n as f32;
    (end - crate::switcher::GLIDE_MS as f32 / (STEP_MS as f32 * n as f32), end)
}

fn repeat(anim: &KeyFrameAnimation, n: usize) -> Result<()> {
    anim.SetDuration(TimeSpan { Duration: STEP_MS * n as i64 * 10_000 })?;
    anim.SetIterationBehavior(AnimationIterationBehavior::Forever)
}

fn zoom(k: f32) -> Vector3 {
    Vector3 { X: k, Y: k, Z: 1. }
}

fn vector(gfx: &Gfx, n: usize, at: impl Fn(usize) -> Vector3) -> Result<Vector3KeyFrameAnimation> {
    let anim = gfx.compositor.CreateVector3KeyFrameAnimation()?;
    let ease = gfx.compositor.CreateCubicBezierEasingFunction(v2(0.35, 0.), v2(0.65, 1.))?;
    anim.InsertKeyFrame(0., at(0))?;
    for i in 0..n {
        let (start, end) = times(i, n);
        anim.InsertKeyFrame(start, at(i))?;
        anim.InsertKeyFrameWithEasingFunction(end, at((i + 1) % n), &ease)?;
    }
    repeat(&anim.cast()?, n)?;
    Ok(anim)
}

fn scalar(gfx: &Gfx, n: usize, at: impl Fn(usize) -> f32) -> Result<ScalarKeyFrameAnimation> {
    let anim = gfx.compositor.CreateScalarKeyFrameAnimation()?;
    let ease = gfx.compositor.CreateCubicBezierEasingFunction(v2(0.35, 0.), v2(0.65, 1.))?;
    anim.InsertKeyFrame(0., at(0))?;
    for i in 0..n {
        let (start, end) = times(i, n);
        anim.InsertKeyFrame(start, at(i))?;
        anim.InsertKeyFrameWithEasingFunction(end, at((i + 1) % n), &ease)?;
    }
    repeat(&anim.cast()?, n)?;
    Ok(anim)
}

struct StageSize {
    screen: (f32, f32),
    badge: f32,
    title: f32,
    font: f32,
    gap: f32,
    depth: f32,
}

impl StageSize {
    fn new(w: f32, h: f32, desktop: Option<PreviewDesktop>) -> Self {
        if let Some(PreviewDesktop { screen, scale: k }) = desktop {
            // Fit the desktop uniformly. Only the small details need a
            // legibility floor at thumbnail size (a 13 DIP font can become 3).
            Self {
                screen,
                badge: (size::STAGE_ICON * k).max(12.),
                title: (size::CAPTION_H * k).max(15.),
                font: (size::CAPTION_FONT * k).max(MIN_PREVIEW_FONT),
                gap: size::CAPTION_GAP * k,
                depth: size::STAGE_DEPTH * k,
            }
        } else {
            // Settings has a much shallower strip with no desktop bars.
            Self {
                screen: (w, h * 0.92),
                badge: (h * 0.12).clamp(16., 32.),
                title: caption_h(h),
                font: caption_h(h) * 0.53,
                gap: 8. * row_scale(w, h),
                depth: 0.68 * w,
            }
        }
    }
}

fn stage_frames(w: f32, h: f32, size: &StageSize) -> Vec<model::Frame> {
    let entries = STAGE.iter().enumerate().map(|(i, &app)| model::Entry {
        hwnd: i as isize + 1,
        app: app.title(None).to_owned(),
        title: String::new(),
        aspect: WIN_W / WIN_H,
    }).collect();
    let mut m = model::Model::new(entries, model::Style::Stage);
    // Centre the whole stack between the bars: title, window and the
    // half of the badge that hangs below it. All cards pivot together.
    let above = size.title + size.gap;
    let cy = (h + above - size.badge / 2.) / 2.;
    let inset = (w - size.screen.0) / 2.;
    (0..STAGE.len()).map(|i| {
        m.select(i);
        let mut frame = model::stage(&m, size.screen, cy, above);
        frame.caption_x += inset;
        for item in &mut frame.items {
            item.x += inset;
        }
        frame
    }).collect()
}

/// Leave space for the next title as both cards cross the middle.
/// Prefer the short app name to a truncated window title in a tight row.
fn stage_title(scene: &Scene<'_>, app: App, font: &IDWriteTextFormat, size: &StageSize) -> Result<CompositionDrawingSurface> {
    let (gfx, s, h) = (scene.gfx, scene.s, size.title);
    let mut block = gfx.layout(app.title(scene.lang), font, h)?;
    if block.width + h > model::stage_title_width(size.screen.0) {
        let short = match (app, scene.lang) {
            (Files, Some(Lang::Fr)) => "Explorateur de fichiers",
            (Files, Some(Lang::En)) => "File Explorer",
            (Terminal, _) => "Terminal",
            _ => app.title(None),
        };
        block = gfx.layout(short, font, h)?;
    }
    let w = block.width + h;
    let surface = gfx.surface((w * s).round(), (h * s).round())?;
    gfx.draw(&surface, s, |ctx| {
        panel(ctx, rect(0., 0., w, h), h / 2.)?;
        gfx::draw_text(ctx, &block, h / 2., 0., WHITE)
    })?;
    Ok(surface)
}

fn stage(scene: &Scene<'_>, desktop: Option<PreviewDesktop>) -> Result<Preview> {
    let (gfx, root, w, h, s) = (scene.gfx, scene.root, scene.w, scene.h, scene.s);
    let c = &gfx.compositor;
    let dim = c.CreateSpriteVisual()?;
    dim.SetSize(v2(w * s, h * s))?;
    dim.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(6, 8, 24, 152)))?)?;
    root.Children()?.InsertAtTop(&dim)?;
    let size = StageSize::new(w, h, desktop);
    let poses = stage_frames(w, h, &size);
    let frames = STAGE_PATH.map(|i| &poses[i]);
    let count = STAGE.len();
    let ranks: Vec<_> = frames.iter().map(|f| {
        let mut r = [0; STAGE.len()];
        for (place, i) in model::draw_order(&f.items).into_iter().enumerate() {
            r[i] = place;
        }
        r
    }).collect();
    let chosen = frames[0].items[STAGE_PATH[0]];
    let (cx, cy, d) = (w * s / 2., (chosen.y + chosen.h / 2.) * s, size.depth * s);
    let perspective = windows_numerics::Matrix4x4 {
        M11: 1.0, M12: 0.0, M13: 0.0, M14: 0.0,
        M21: 0.0, M22: 1.0, M23: 0.0, M24: 0.0,
        M31: -cx / d, M32: -cy / d, M33: 1.0, M34: -1.0 / d,
        M41: 0.0, M42: 0.0, M43: 0.0, M44: 1.0,
    };
    // A looping animation can't reorder children. Each position in the
    // stacking holds copies of all the windows that ever occupy it.
    // They share the original surface and exchange places mid-glide.
    let mut layers = Vec::new();
    for _ in 0..count {
        let layer = c.CreateContainerVisual()?;
        layer.SetSize(v2(w * s, h * s))?;
        layer.SetTransformMatrix(perspective)?;
        root.Children()?.InsertAtTop(&layer)?;
        layers.push(layer);
    }
    let n = frames.len();
    let side = size.badge;
    let (pw, ph) = (chosen.w, chosen.h);
    // The neighbouring windows should look dimmer without revealing
    // another app through them. Fade a dark wash over an opaque still.
    let shade = gfx.surface((pw * s).round(), (ph * s).round())?;
    gfx.draw(&shade, s, |ctx| gfx::fill_rounded(ctx, rect(0., 0., pw, ph), 8. * pw / WIN_W, INK))?;
    let step = c.CreateStepEasingFunctionWithStepCount(1)?;
    step.SetIsFinalStepSingleFrame(true)?;
    let font = gfx.text_format("Segoe UI", size.font, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let title_y = ((frames[0].caption_y - chosen.y) * s).round();
    let fade = model::stage_title_fade();
    let mut windows = Vec::new();
    for (i, app) in STAGE.into_iter().enumerate() {
        let title = stage_title(scene, app, &font, &size)?;
        let title_x = ((pw * s - title.Size()?.Width) / 2.).round();
        let surface = gfx.surface((pw * s).round(), ((ph + side / 2.) * s).round())?;
        gfx.draw(&surface, s, |ctx| {
            let transform = gfx::push_transform(ctx, pw / WIN_W, 0., 0.);
            window(gfx, ctx, app, scene.lang)?;
            unsafe { ctx.SetTransform(&transform) };
            app.icon(gfx, ctx, (pw - side) / 2., ph - side / 2., side)
        })?;
        let p = |k: usize| frames[k].items[i];
        let offset = vector(gfx, n, |k| v3((p(k).x * s).round(), (p(k).y * s).round()))?;
        let scale = vector(gfx, n, |k| zoom(p(k).scale))?;
        let turn = scalar(gfx, n, |k| p(k).rot_y)?;
        let darken = scalar(gfx, n, |k| 1. - p(k).opacity)?;
        for (r, layer) in layers.iter().enumerate() {
            if !ranks.iter().any(|rank| rank[i] == r) {
                continue;
            }
            let at = |k: usize| if ranks[k][i] == r { 1. } else { 0. };
            let seen = c.CreateScalarKeyFrameAnimation()?;
            seen.InsertKeyFrame(0., at(0))?;
            for k in 0..n {
                let next = (k + 1) % n;
                let (start, end) = times(k, n);
                let mid = (start + end) / 2.;
                seen.InsertKeyFrameWithEasingFunction(mid, at(next), &step)?;
            }
            seen.InsertKeyFrame(1., at(0))?;
            repeat(&seen.cast()?, n)?;
            let copy = gfx.sprite(&surface)?;
            let wash = gfx.sprite(&shade)?;
            wash.StartAnimation(h!("Opacity"), &darken)?;
            copy.Children()?.InsertAtTop(&wash)?;
            // An unclipped child travels and turns with this copy, even
            // when the stacking switches halfway through the glide.
            let caption = gfx.sprite(&title)?;
            caption.SetOffset(v3(title_x, title_y))?;
            gfx.bind(&caption.cast()?, "Opacity", &fade, &copy.cast()?)?;
            copy.Children()?.InsertAtTop(&caption)?;
            copy.SetCenterPoint(v3(pw * s / 2., ph * s / 2.))?;
            copy.SetRotationAxis(Vector3 { X: 0., Y: 1., Z: 0. })?;
            copy.StartAnimation(h!("Offset"), &offset)?;
            copy.StartAnimation(h!("Scale"), &scale)?;
            copy.StartAnimation(h!("RotationAngleInDegrees"), &turn)?;
            copy.StartAnimation(h!("Opacity"), &seen)?;
            layer.Children()?.InsertAtTop(&copy)?;
            // After a gesture we can reorder one original per window.
            if windows.len() == i {
                windows.push((copy, wash));
            }
        }
    }
    Ok(Preview::stage(scene, Stage::new(poses, size, layers, windows)))
}

/// `taskless --switch-preview [seconds]`: the four Alt+Tab pictures as
/// the settings window shows them, side by side, beside a running
/// Taskless without touching it.
pub fn preview(seconds: u64) -> Result<()> {
    use windows::Win32::Foundation::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    const CLASS: PCWSTR = w!("TasklessSwitchPreview");
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
    let gfx = Gfx::new(false)?;
    crate::win::register_class(CLASS, Some(proc))?;
    let monitor = crate::win::monitors()
        .into_iter()
        .find(|m| m.primary)
        .ok_or_else(|| Error::from(E_FAIL))?;
    let s = monitor.scale;
    let (w, h, gap) = (
        crate::settings_model::CARD_W - 2.0 * crate::settings_model::CARD_PAD,
        crate::settings_model::PREVIEW_H - 14.0,
        12.0,
    );
    let styles = ["cards", "icons", "stage", "windows"];
    let total = styles.len() as f32 * (w + gap) - gap;
    let (left, top) = (monitor.rect.left + (40.0 * s) as i32, monitor.rect.top + (60.0 * s) as i32);
    let hwnd = crate::win::create_menu_window(
        CLASS,
        RECT {
            left,
            top,
            right: left + (total * s).round() as i32,
            bottom: top + (h * s).round() as i32,
        },
    )?;
    let (_target, root) = gfx.target(hwnd)?;
    for (k, style) in styles.iter().enumerate() {
        let picture = build(&gfx, style, w, h, s)?;
        picture.SetOffset(v3((k as f32 * (w + gap) * s).round(), 0.0))?;
        root.Children()?.InsertAtTop(&picture)?;
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(None, 1, (seconds * 1000) as u32, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                break;
            }
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_model::{CARD_PAD, CARD_W, PREVIEW_H};

    #[test]
    fn setup_stage_scales_the_real_spacing_depth_and_badge_with_the_desktop() {
        for (sw, sh) in [(2048., 1122.), (1920., 1050.), (1280., 720.), (3440., 1400.)] {
            let desktop = PreviewDesktop::fit(sw, sh);
            let k = desktop.scale;
            let size = StageSize::new(704., 292., Some(desktop));
            let frames = stage_frames(704., 292., &size);
            let selected = STAGE_PATH[0];
            let p = frames[selected].items[selected];
            let next = frames[selected].items[selected + 1];
            let actual_w = (sw * size::STAGE_W).min(sh * size::STAGE_H * WIN_W / WIN_H);
            assert!((p.w - k * actual_w).abs() < 0.01);
            assert!((next.x - p.x - sw * size::STAGE_STEP * k).abs() < 0.01);
            assert!((size.depth - size::STAGE_DEPTH * k).abs() < 0.01);
            assert!((p.y - frames[selected].caption_y - size.title - size::CAPTION_GAP * k).abs() < 0.01);
            assert_eq!(size.badge, (size::STAGE_ICON * k).max(12.));
            assert!(size.title < 18. && size.font >= 8.5);
        }
    }

    #[test]
    fn stage_keeps_the_selected_window_and_title_between_the_bars() {
        for (i, app) in STAGE.iter().enumerate() {
            assert!(!STAGE[..i].contains(app));
        }
        for (w, h, bar, screen) in [
            (704., 292., 30., Some((2048., 1122.))),
            (704., 292., 30., Some((1920., 1050.))),
            (704., 292., 30., Some((1366., 738.))),
            (CARD_W - 2. * CARD_PAD, PREVIEW_H - 14., 0., None),
        ] {
            let size = StageSize::new(w, h, screen.map(|(sw, sh)| PreviewDesktop::fit(sw, sh)));
            let frames = stage_frames(w, h, &size);
            for (i, frame) in frames.iter().enumerate() {
                let p = frame.items[i];
                assert_eq!(model::draw_order(&frame.items).last(), Some(&i));
                assert!(frame.items[..i].iter().all(|other| other.rot_y > 0.));
                assert!(frame.items[i + 1..].iter().all(|other| other.rot_y < 0.));
                assert!(p.y > bar && (p.x + p.w / 2. - w / 2.).abs() < 0.01);
                let bottom = p.y + p.h + size.badge / 2.;
                assert!(frame.caption_y > bar && frame.caption_y + size.title < p.y);
                assert!(bottom < h - bar);
                assert!((frame.caption_y - (h - bottom)).abs() < 0.01);
            }
        }
    }

    #[test]
    fn no_jump_at_the_loop_boundary_or_during_stage_restacking() {
        let icon_positions = ICON_PATH.map(icon_slot);
        for path in [&CARD_PATH[..], &icon_positions[..], &STAGE_PATH[..]] {
            let n = path.len();
            let mut last = 0.;
            for (i, &current) in path.iter().enumerate() {
                assert!(current.abs_diff(path[(i + 1) % n]) <= 1);
                let (start, end) = times(i, n);
                assert!(last < start && start < end);
                let duration = (end - start) * STEP_MS as f32 * n as f32;
                assert!((duration - crate::switcher::GLIDE_MS as f32).abs() < 0.01);
                last = end;
            }
            assert_eq!(last, 1.);
        }
    }
}
