//! First-run sound controls. All changes live here, including the example
//! player. The only clock is a one-second timer while its track plays.
use super::*;
use crate::control::DEMO_TRACKS as TRACKS;

mod player;
pub(super) use player::Player;

const TRACK_TIMER: usize = 3;
const WIDTH: f32 = 198.;
const PLAYER_Y: f32 = 160.;
const MASTER: (f32, f32) = (30., 158.);
const SESSION: (f32, f32) = (104., 79.);
const SEEK: (f32, f32) = (10., 178.);
const QUICK: (f32, f32) = (30., 170.);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slider {
    Level(usize), // Master, browser, music, system sounds.
    Brightness,
    Seek,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Slider(Slider),
    Mute(usize),
    Outputs,
    Device(usize),
    Play,
    Previous,
    NextTrack,
    Quick(usize),
}

const MASTER_SLIDER: Target = Target::Slider(Slider::Level(0));
const SEEK_SLIDER: Target = Target::Slider(Slider::Seek);

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Demo {
    levels: [f32; 4],
    muted: [bool; 4],
    output: usize,
    menu: bool,
    playing: bool,
    track: usize,
    elapsed: u32,
    brightness: f32,
    quick: [bool; 6],
    hot: Option<Target>,
    held: Option<Target>,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            levels: [0.6, 0.24, 0.78, 0.5],
            muted: [false; 4],
            output: 0,
            menu: false,
            playing: false,
            track: 0,
            elapsed: 45,
            brightness: 0.75,
            quick: [true, true, false, false, false, false],
            hot: None,
            held: None,
        }
    }
}

/// The same geometry positions the drawing and converts presses back to
/// local coordinates, even with Windows' taskbar taking up some of the sky.
pub(super) fn bounds(c: &Choices, volume_preview: bool) -> Bounds {
    let right = W - 9.5;
    let top = 27.;
    let bottom = desktop_bottom(c) - 8.;
    if volume_preview {
        if c.volume {
            (right - 150., top, 150., 26.)
        } else {
            ((W - 176.) / 2., bottom - 40., 176., 40.)
        }
    } else if c.center {
        let k = (bottom - top) / (PLAYER_Y + 97.);
        (right - WIDTH * k, top, WIDTH * k, bottom - top)
    } else {
        (right - 214., bottom - 178., 214., 178.)
    }
}

fn osd_track(taskless: bool) -> (f32, f32) {
    if taskless { (29., 85.) } else { (34., 108.) }
}

fn quick_button(i: usize) -> Bounds {
    (
        12. + 66. * (i % 3) as f32,
        12. + 40. * (i / 3) as f32,
        58.,
        26.,
    )
}

fn app_y(i: usize) -> f32 {
    105. + i as f32 * 18.
}

fn output_y(i: usize) -> f32 {
    26. + i as f32 * 22.
}

#[derive(Clone, Copy)]
enum View {
    Mixer {
        master: Bounds,
        player: Bounds,
        expanded: bool,
    },
    Quick(Bounds),
    Osd(Bounds, bool),
}

impl View {
    fn page(c: &Choices, volume_preview: bool) -> Self {
        let r @ (x, y, w, _) = bounds(c, volume_preview);
        if volume_preview {
            Self::Osd(r, c.volume)
        } else if c.center {
            let k = w / WIDTH;
            Self::Mixer {
                master: r,
                player: (x, y + PLAYER_Y * k, w, 97. * k),
                expanded: true,
            }
        } else {
            Self::Quick(r)
        }
    }

    fn compact(master: Bounds, player: Bounds) -> Self {
        Self::Mixer {
            master,
            player,
            expanded: false,
        }
    }

    fn pick(self, menu: bool, x: f32, y: f32) -> Option<Target> {
        match self {
            Self::Osd(r, taskless) => inside(r, x, y).then(|| {
                if x < r.0 + osd_track(taskless).0 {
                    Target::Mute(0)
                } else {
                    MASTER_SLIDER
                }
            }),
            Self::Quick(r) => {
                let (x, y) = (x - r.0, y - r.1);
                if let Some(i) = (0..6).find(|&i| inside(quick_button(i), x, y)) {
                    return Some(Target::Quick(i));
                }
                if inside((24., 96., 182., 21.), x, y) {
                    return Some(Target::Slider(Slider::Brightness));
                }
                inside((7., 118., 199., 21.), x, y).then_some(if x < QUICK.0 - 4. {
                    Target::Mute(0)
                } else {
                    MASTER_SLIDER
                })
            }
            Self::Mixer {
                master,
                player,
                expanded,
            } => {
                let local = |r: Bounds| ((x - r.0) * WIDTH / r.2, (y - r.1) * WIDTH / r.2);
                let (mx, my) = local(master);
                if inside((124., 2., 69., 20.), mx, my) {
                    return Some(Target::Outputs);
                }
                if menu {
                    return (0..2)
                        .find(|&i| inside((6., output_y(i), 186., 22.), mx, my))
                        .map(Target::Device);
                }
                if inside((6., 22., 186., 21.), mx, my) {
                    return Some(if mx < MASTER.0 {
                        Target::Mute(0)
                    } else {
                        MASTER_SLIDER
                    });
                }
                if expanded {
                    if inside((4., 58., 190., 23.), mx, my) {
                        return Some(Target::Outputs);
                    }
                    for i in 0..3 {
                        if inside((5., app_y(i) - 9., 188., 18.), mx, my) {
                            return Some(if mx < SESSION.0 - 6. {
                                Target::Mute(i + 1)
                            } else {
                                Target::Slider(Slider::Level(i + 1))
                            });
                        }
                    }
                }
                let (px, py) = local(player);
                if inside((5., 44., 188., 16.), px, py) {
                    return Some(SEEK_SLIDER);
                }
                [
                    (59., Target::Previous),
                    (99., Target::Play),
                    (139., Target::NextTrack),
                ]
                .into_iter()
                .find_map(|(cx, t)| inside((cx - 16., 62., 32., 30.), px, py).then_some(t))
            }
        }
    }

    fn fraction(self, slider: Slider, x: f32) -> f32 {
        let (local, (left, width)) = match self {
            Self::Mixer { master, player, .. } => match slider {
                Slider::Seek => ((x - player.0) * WIDTH / player.2, SEEK),
                Slider::Level(0) => ((x - master.0) * WIDTH / master.2, MASTER),
                _ => ((x - master.0) * WIDTH / master.2, SESSION),
            },
            Self::Quick(r) => (x - r.0, QUICK),
            Self::Osd(r, taskless) => (x - r.0, osd_track(taskless)),
        };
        ((local - left) / width).clamp(0., 1.)
    }
}

impl Demo {
    fn active(&self, t: Target) -> bool {
        self.held.or(self.hot) == Some(t)
    }

    fn level(&self, channel: usize) -> f32 {
        if self.muted[channel] {
            0.
        } else {
            self.levels[channel]
        }
    }

    fn speaker(&self) -> &'static str {
        if self.level(0) == 0. {
            "\u{E74F}"
        } else {
            "\u{E767}"
        }
    }

    fn duration(&self) -> u32 {
        TRACKS[self.track].2
    }

    fn change_track(&mut self, forward: bool) {
        self.track = (self.track + if forward { 1 } else { TRACKS.len() - 1 }) % TRACKS.len();
        self.elapsed = 0;
    }

    fn tick(&mut self) {
        if self.playing && self.held != Some(SEEK_SLIDER) {
            self.elapsed += 1;
            if self.elapsed >= self.duration() {
                self.change_track(true);
            }
        }
    }

    fn set(&mut self, slider: Slider, value: f32) {
        let value = value.clamp(0., 1.);
        match slider {
            Slider::Level(i) => {
                self.levels[i] = value;
                self.muted[i] = false;
            }
            Slider::Brightness => self.brightness = value,
            Slider::Seek => self.elapsed = (value * self.duration() as f32).round() as u32,
        }
    }

    fn wheel(&mut self, target: Target, steps: f32) -> bool {
        let slider = match target {
            Target::Mute(i) => Slider::Level(i),
            Target::Slider(slider) => slider,
            _ => return false,
        };
        let value = match slider {
            Slider::Level(i) => self.levels[i] + steps * 0.02,
            Slider::Brightness => self.brightness + steps * 0.02,
            Slider::Seek => (self.elapsed as f32 + steps * 5.) / self.duration() as f32,
        };
        self.set(slider, value);
        true
    }

    fn drag(&mut self, view: View, x: f32) {
        if let Some(Target::Slider(s)) = self.held {
            self.set(s, view.fraction(s, x));
        }
    }

    /// Keep a slider captured until release, even beyond the picture.
    /// Buttons activate only on release over the original control.
    fn pointer(&mut self, view: View, message: u32, x: f32, y: f32) -> bool {
        let before = *self;
        let target = view.pick(self.menu, x, y);
        self.hot = target;
        match message {
            WM_LBUTTONDOWN => {
                self.held = target;
                if target.is_none() {
                    self.menu = false;
                }
                self.drag(view, x);
            }
            WM_LBUTTONUP => {
                self.drag(view, x);
                if let Some(button) = self.held.take().filter(|&t| Some(t) == target) {
                    match button {
                        Target::Slider(_) => {}
                        Target::Mute(i) => self.muted[i] = !self.muted[i],
                        Target::Outputs => self.menu = !self.menu,
                        Target::Device(i) => {
                            self.output = i;
                            self.menu = false;
                        }
                        Target::Quick(i) => self.quick[i] = !self.quick[i],
                        Target::Play => self.playing = !self.playing,
                        Target::Previous => self.change_track(false),
                        Target::NextTrack => self.change_track(true),
                    }
                    self.hot = view.pick(self.menu, x, y);
                }
            }
            _ => self.drag(view, x),
        }
        *self != before
    }

    pub(super) fn cancel_pointer(&mut self) {
        // ReleaseCapture also sends WM_CAPTURECHANGED on a normal release.
        // Keep the hovered button until the pointer leaves it.
        if self.held.take().is_some() {
            self.hot = None;
        }
    }

    pub(super) fn dismiss(&mut self, hwnd: HWND) {
        if self.held.is_some() && unsafe { GetCapture() } == hwnd {
            let _ = unsafe { ReleaseCapture() };
        }
        self.cancel_pointer();
        self.hot = None;
        self.menu = false;
    }

    pub(super) fn cancel(&mut self, hwnd: HWND) {
        self.dismiss(hwnd);
        if self.playing {
            let _ = unsafe { KillTimer(Some(hwnd), TRACK_TIMER) };
            self.playing = false;
        }
    }

    pub(super) fn hit(&self, c: &Choices, volume_preview: bool, x: f32, y: f32) -> bool {
        View::page(c, volume_preview)
            .pick(self.menu, x, y)
            .is_some()
    }

    pub(super) fn hit_compact(&self, master: Bounds, player: Bounds, x: f32, y: f32) -> bool {
        View::compact(master, player)
            .pick(self.menu, x, y)
            .is_some()
    }

    pub(super) fn handle_compact(
        &mut self,
        msg: &MSG,
        scale: f32,
        master: Bounds,
        player: Bounds,
    ) -> bool {
        self.input(msg, scale, View::compact(master, player))
    }

    pub(super) fn handle(
        &mut self,
        msg: &MSG,
        scale: f32,
        c: &Choices,
        volume_preview: bool,
    ) -> bool {
        self.input(msg, scale, View::page(c, volume_preview))
    }

    fn input(&mut self, msg: &MSG, scale: f32, view: View) -> bool {
        let hwnd = Some(msg.hwnd);
        let osd = matches!(view, View::Osd(..));
        let extend_osd = || unsafe { SetTimer(hwnd, HIDE_VOLUME, crate::osd::HIDE_AFTER_MS, None) };
        match msg.message {
            WM_TIMER if msg.wParam.0 == TRACK_TIMER && self.playing => {
                let before = self.elapsed;
                self.tick();
                return self.elapsed != before;
            }
            WM_TIMER if msg.wParam.0 == HIDE_VOLUME && osd => {
                if self.held.is_some() {
                    extend_osd();
                    return true;
                }
                self.hot = None;
                return false;
            }
            WM_KEYDOWN if self.menu && msg.wParam.0 == VK_ESCAPE.0 as usize => {
                self.dismiss(msg.hwnd);
                return true;
            }
            WM_NCLBUTTONDOWN if self.menu => {
                self.dismiss(msg.hwnd);
                return false;
            }
            MOUSE_LEFT => {
                self.hot = None;
                return false;
            }
            WM_LBUTTONUP if self.held.is_none() => return false,
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL => {}
            _ => return false,
        }
        let mut origin = RECT::default();
        if msg.message == WM_MOUSEWHEEL && unsafe { GetWindowRect(msg.hwnd, &mut origin) }.is_err()
        {
            return false;
        }
        let x = (win::x_lparam(msg.lParam) - origin.left) as f32 / scale;
        let y = (win::y_lparam(msg.lParam) - origin.top) as f32 / scale;
        if msg.message == WM_MOUSEWHEEL {
            let steps = ((msg.wParam.0 >> 16) as i16) as f32 / WHEEL_DELTA as f32;
            let changed = view
                .pick(self.menu, x, y)
                .is_some_and(|t| self.wheel(t, steps));
            if changed && osd {
                extend_osd();
            }
            return changed;
        }
        let was_playing = self.playing;
        let changed = self.pointer(view, msg.message, x, y);
        // A hover may repaint the mixer while the form still needs to
        // clear its own hover. Outside presses can dismiss the chooser
        // and activate another part of the window in a single gesture.
        if self.held.is_none() && msg.message != WM_LBUTTONUP {
            return false;
        }
        if msg.message == WM_LBUTTONDOWN {
            unsafe {
                let _ = SetCapture(msg.hwnd);
            }
        }
        if msg.message == WM_LBUTTONUP {
            unsafe {
                let _ = ReleaseCapture();
            }
            if was_playing != self.playing {
                if self.playing {
                    self.playing = unsafe { SetTimer(hwnd, TRACK_TIMER, 1000, None) } != 0;
                } else {
                    let _ = unsafe { KillTimer(hwnd, TRACK_TIMER) };
                }
            }
        }
        if changed && osd {
            extend_osd();
        }
        changed
    }
}

const DARK: Color = Color::rgba(32, 32, 40, 255);
const WINDOWS_BLUE: Color = Color::rgba(76, 194, 255, 255);

fn signs<'a>(
    gfx: &'a Gfx,
    ctx: &'a ID2D1DeviceContext,
) -> Result<impl Fn(&str, f32, f32, Color) -> Result<()> + 'a> {
    let glyph = gfx.text_format("Segoe Fluent Icons", 11., DWRITE_FONT_WEIGHT_NORMAL)?;
    Ok(move |t: &str, cx: f32, cy: f32, color: Color| {
        let block = gfx.layout(t, &glyph, 16.)?;
        let (left, ink) = block.ink();
        gfx::draw_text(ctx, &block, cx - left - ink / 2., cy - 8., color)
    })
}

fn device(lang: Lang, index: usize) -> (&'static str, &'static str) {
    match (lang == Lang::Fr, index) {
        (true, 0) => ("\u{E7F6}", "Casque (Studio)"),
        (false, 0) => ("\u{E7F6}", "Headphones (Studio)"),
        (true, _) => ("\u{E7F5}", "Haut-parleurs (Bureau)"),
        (false, _) => ("\u{E7F5}", "Speakers (Desk)"),
    }
}

impl Demo {
    pub(super) fn draw(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        image: &ID2D1Bitmap1,
        c: &Choices,
        volume_preview: bool,
    ) -> Result<()> {
        let (x, y, w, h) = bounds(c, volume_preview);
        let panel = rect(x, y, w, h);
        if volume_preview && c.volume {
            frosted(
                ctx,
                image,
                panel,
                h / 2.,
                Color::rgba(10, 14, 24, 120),
                white(0.18),
            )?;
        } else if volume_preview || !c.center {
            gfx::fill_rounded(ctx, panel, 8., Color::rgba(32, 32, 34, 248))?;
            gfx::stroke_rounded(ctx, panel, 8., 1., white(0.12))?;
        } else {
            let k = w / WIDTH;
            let tile = rect(x, y, w, 154. * k);
            if c.panel {
                let pad = 5. * k;
                let frame = rect(x - pad, y - pad, w + 2. * pad, h + 2. * pad);
                frosted(
                    ctx,
                    image,
                    frame,
                    16. * k,
                    Color::rgba(23, 24, 31, 229),
                    white(0.16),
                )?;
                gfx::fill_rounded(ctx, tile, 11. * k, white(0.087))?;
            } else {
                frosted(
                    ctx,
                    image,
                    tile,
                    12. * k,
                    Color::rgba(28, 29, 38, 225),
                    white(0.16),
                )?;
            }
            let base = gfx::push_transform(ctx, k, x, y);
            let result = self.draw_mixer(gfx, ctx, c.lang);
            unsafe { ctx.SetTransform(&base) };
            return result;
        }
        at(ctx, x, y, || {
            if volume_preview {
                self.draw_osd(gfx, ctx, c.volume, w, h)
            } else {
                self.draw_quick(gfx, ctx, w, h)
            }
        })
    }

    fn draw_osd(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        taskless: bool,
        w: f32,
        h: f32,
    ) -> Result<()> {
        let small = gfx.text_format("Segoe UI Variable Text", 9., DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let sign = signs(gfx, ctx)?;
        let (left, width) = osd_track(taskless);
        let radius = if taskless { 1.5 } else { 2. };
        let level = self.level(0);
        let fill = if taskless { white(0.95) } else { WINDOWS_BLUE };
        sign(self.speaker(), left - 14., h / 2., white(1.))?;
        let bar = |v, color| {
            gfx::fill_rounded(
                ctx,
                rect(left, h / 2. - radius, width * v, radius * 2.),
                radius,
                color,
            )
        };
        bar(1., white(0.25))?;
        bar(level, fill)?;
        if self.active(MASTER_SLIDER) {
            gfx::fill_rounded(
                ctx,
                rect(left + width * level - 4., h / 2. - 4., 8., 8.),
                4.,
                fill,
            )?;
        }
        let number = gfx.layout(&format!("{:.0}", level * 100.), &small, h)?;
        gfx::draw_text(ctx, &number, w - 10. - number.width, 0., white(0.95))
    }

    fn draw_quick(&self, gfx: &Gfx, ctx: &ID2D1DeviceContext, w: f32, h: f32) -> Result<()> {
        let sign = signs(gfx, ctx)?;
        let buttons = [
            "\u{E701}", "\u{E702}", "\u{E709}", "\u{EBAA}", "\u{E708}", "\u{E776}",
        ];
        for (i, glyph) in buttons.into_iter().enumerate() {
            let (x, y, bw, bh) = quick_button(i);
            let on = self.quick[i];
            let button = rect(x, y, bw, bh);
            gfx::fill_rounded(ctx, button, 5., if on { WINDOWS_BLUE } else { white(0.09) })?;
            if self.active(Target::Quick(i)) {
                gfx::stroke_rounded(ctx, button, 5., 1., white(0.42))?;
            }
            sign(
                glyph,
                x + bw / 2.,
                y + bh / 2.,
                if on { DARK } else { white(0.9) },
            )?;
        }
        for (symbol, level, sy, target) in [
            (
                "\u{E706}",
                self.brightness,
                104.,
                Target::Slider(Slider::Brightness),
            ),
            (self.speaker(), self.level(0), 126., MASTER_SLIDER),
        ] {
            let filled = QUICK.1 * level;
            let knob = QUICK.0 + filled;
            sign(symbol, 17., sy + 2.5, white(0.9))?;
            gfx::fill_rounded(ctx, rect(QUICK.0, sy, QUICK.1, 5.), 2.5, white(0.25))?;
            gfx::fill_rounded(ctx, rect(QUICK.0, sy, filled, 5.), 2.5, WINDOWS_BLUE)?;
            gfx::fill_rounded(
                ctx,
                rect(knob - 6., sy - 3.5, 12., 12.),
                6.,
                Color::rgba(60, 60, 62, 255),
            )?;
            let r = if self.active(target) { 5. } else { 4. };
            gfx::fill_rounded(
                ctx,
                rect(knob - r, sy + 2.5 - r, 2. * r, 2. * r),
                r,
                WINDOWS_BLUE,
            )?;
        }
        gfx::fill_rounded(
            ctx,
            rect(1., h - 30., w - 2., 29.),
            7.,
            Color::rgba(26, 26, 28, 255),
        )?;
        sign("\u{E850}", 19., h - 15., white(0.9))?;
        sign("\u{E713}", w - 21., h - 15., white(0.9))
    }

    /// The compact Control Center shares the mixer's 198 by 44 header.
    pub(super) fn draw_master(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        lang: Lang,
    ) -> Result<()> {
        let title =
            gfx.text_format("Segoe UI Variable Text", 10.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let normal = gfx.text_format("Segoe UI Variable Text", 9.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let sign = signs(gfx, ctx)?;
        gfx::draw_text(
            ctx,
            &gfx.layout(lang.t("sound"), &title, 16.)?,
            10.,
            4.,
            white(1.),
        )?;
        let alpha = if self.menu || self.active(Target::Outputs) {
            0.21
        } else {
            0.12
        };
        gfx::fill_rounded(ctx, rect(129., 5., 59., 15.), 7.5, white(alpha))?;
        let name = crate::control::short_name(device(lang, self.output).1);
        gfx::draw_text(
            ctx,
            &gfx.layout(&name, &normal, 15.)?,
            137.,
            5.,
            white(0.92),
        )?;
        sign(
            if self.menu { "\u{E70E}" } else { "\u{E70D}" },
            177.,
            12.5,
            white(0.9),
        )?;
        let level = self.level(0);
        if self.active(MASTER_SLIDER) || self.active(Target::Mute(0)) {
            let percent = gfx.layout(&format!("{:.0}%", level * 100.), &normal, 15.)?;
            gfx::draw_text(ctx, &percent, 120. - percent.width, 5., white(0.85))?;
        }
        gfx::fill_rounded(ctx, rect(10., 24., 178., 16.), 8., white(0.16))?;
        gfx::fill_rounded(
            ctx,
            rect(10., 24., 20. + MASTER.1 * level, 16.),
            8.,
            white(0.5),
        )?;
        sign(self.speaker(), 21., 32., DARK)
    }

    /// Paint over the other blocks so the output list can drop below the header.
    pub(super) fn draw_outputs(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        lang: Lang,
    ) -> Result<()> {
        if !self.menu {
            return Ok(());
        }
        let normal = gfx.text_format("Segoe UI Variable Text", 9.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let sign = signs(gfx, ctx)?;
        let panel = rect(4., 23., 190., 50.);
        gfx::fill_rounded(ctx, panel, 8., Color::rgba(46, 47, 54, 255))?;
        gfx::stroke_rounded(ctx, panel, 8., 1., white(0.22))?;
        for i in 0..2 {
            let y = output_y(i);
            let (icon, name) = device(lang, i);
            if self.active(Target::Device(i)) || self.output == i {
                let alpha = if self.active(Target::Device(i)) {
                    0.17
                } else {
                    0.09
                };
                gfx::fill_rounded(ctx, rect(7., y, 184., 22.), 6., white(alpha))?;
            }
            sign(icon, 19., y + 11., white(1.))?;
            gfx::draw_text(ctx, &gfx.layout(name, &normal, 22.)?, 32., y, white(1.))?;
            if self.output == i {
                sign("\u{E73E}", 180., y + 11., white(1.))?;
            }
        }
        Ok(())
    }

    fn draw_mixer(&self, gfx: &Gfx, ctx: &ID2D1DeviceContext, lang: Lang) -> Result<()> {
        use std::sync::OnceLock;
        self.draw_master(gfx, ctx, lang)?;
        let fr = lang == Lang::Fr;
        let normal = gfx.text_format("Segoe UI Variable Text", 9.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let small = gfx.text_format("Segoe UI Variable Text", 9., DWRITE_FONT_WEIGHT_NORMAL)?;
        let sign = signs(gfx, ctx)?;
        for y in [44., 83.] {
            gfx::fill_rounded(ctx, rect(0., y, WIDTH, 1.), 0., white(0.1))?;
        }
        gfx::draw_text(
            ctx,
            &gfx.layout(lang.t("outputs"), &small, 11.)?,
            10.,
            46.,
            white(0.7),
        )?;
        let (icon, output) = device(lang, self.output);
        let alpha = if self.active(Target::Outputs) {
            0.16
        } else {
            0.1
        };
        gfx::fill_rounded(ctx, rect(4., 59., 190., 21.), 6., white(alpha))?;
        gfx::fill_rounded(ctx, rect(10., 61.5, 16., 16.), 8., BLUE)?;
        sign(icon, 18., 69.5, white(1.))?;
        gfx::draw_text(ctx, &gfx.layout(output, &normal, 21.)?, 32., 59., white(1.))?;
        sign("\u{E73E}", 181., 69.5, white(1.))?;
        gfx::draw_text(
            ctx,
            &gfx.layout(lang.t("apps_sound"), &small, 11.)?,
            10.,
            85.,
            white(0.7),
        )?;
        let rows = [
            if fr { "Navigateur" } else { "Browser" },
            if fr { "Musique" } else { "Music" },
            lang.t("system_sounds"),
        ];
        for (i, name) in rows.into_iter().enumerate() {
            let cy = app_y(i);
            let muted = self.muted[i + 1];
            let level = self.level(i + 1);
            let hot = self.active(Target::Mute(i + 1));
            if muted || hot {
                gfx::fill_rounded(ctx, rect(10., cy - 7., 14., 14.), 4., white(0.15))?;
                sign(
                    if muted { "\u{E74F}" } else { "\u{E767}" },
                    17.,
                    cy,
                    white(1.),
                )?;
            } else if i == 0 {
                switch_mockup::App::Browser.icon(gfx, ctx, 10., cy - 7., 14.)?;
            } else {
                static PLAYER: OnceLock<Option<crate::icon::Pixels>> = OnceLock::new();
                if i == 1 && let Some(px) = PLAYER.get_or_init(|| {
                    crate::icon::pixels(
                        r"shell:AppsFolder\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic",
                        48,
                    )
                }) {
                    let icon = crate::icon::from_pixels(gfx, px)?;
                    at(ctx, 10., cy - 7., || {
                        crate::icon::paint(ctx, &icon, 14.);
                        Ok(())
                    })?;
                } else {
                    gfx::fill_rounded(ctx, rect(10., cy - 7., 14., 14.), 4., white(0.15))?;
                    sign(
                        if i == 1 { "\u{E8D6}" } else { "\u{E7F5}" },
                        17.,
                        cy,
                        white(0.9),
                    )?;
                }
            }
            let alpha = if muted { 0.6 } else { 0.95 };
            gfx::draw_text(
                ctx,
                &gfx.layout(name, &normal, 18.)?,
                30.,
                cy - 9.,
                white(alpha),
            )?;
            let (x, w) = SESSION;
            let radius = if self.active(Target::Slider(Slider::Level(i + 1))) {
                5.5
            } else {
                4.5
            };
            gfx::fill_rounded(ctx, rect(x, cy - 1.5, w, 3.), 1.5, white(0.2))?;
            gfx::fill_rounded(ctx, rect(x, cy - 1.5, w * level, 3.), 1.5, white(0.5))?;
            gfx::fill_rounded(
                ctx,
                rect(
                    x + w * level - radius,
                    cy - radius,
                    2. * radius,
                    2. * radius,
                ),
                radius,
                white(alpha),
            )?;
        }
        self.draw_outputs(gfx, ctx, lang)
    }

    fn draw_cover(&self, gfx: &Gfx, ctx: &ID2D1DeviceContext, lang: Lang) -> Result<()> {
        demo_album(ctx, self.track, false)?;
        let title =
            gfx.text_format("Segoe UI Variable Text", 10.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let normal = gfx.text_format("Segoe UI Variable Text", 9.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let small = gfx.text_format("Segoe UI Variable Text", 9., DWRITE_FONT_WEIGHT_NORMAL)?;
        let text = |t: &str, f: &IDWriteTextFormat, x: f32, y: f32, h: f32, alpha: f32| {
            gfx::draw_text(ctx, &gfx.layout(t, f, h)?, x, y, white(alpha))
        };
        let (name, artist, _) = TRACKS[self.track];
        text(name, &title, 54., 6., 14., 1.)?;
        text(artist, &normal, 54., 20., 12., 0.92)?;
        text(
            if lang == Lang::Fr {
                "Musique · Démo"
            } else {
                "Music · Demo"
            },
            &small,
            54.,
            32.,
            12.,
            0.76,
        )
    }

    fn draw_transport(&self, gfx: &Gfx, ctx: &ID2D1DeviceContext) -> Result<()> {
        use crate::shell::media::clock;
        let small = gfx.text_format("Segoe UI Variable Text", 9., DWRITE_FONT_WEIGHT_NORMAL)?;
        let sign = signs(gfx, ctx)?;
        let duration = self.duration();
        let pos = SEEK.1 * self.elapsed as f32 / duration as f32;
        gfx::fill_rounded(ctx, rect(SEEK.0, 50., SEEK.1, 3.), 1.5, white(0.25))?;
        gfx::fill_rounded(ctx, rect(SEEK.0, 50., pos, 3.), 1.5, white(0.92))?;
        if self.active(SEEK_SLIDER) {
            gfx::fill_rounded(ctx, rect(SEEK.0 + pos - 4., 47.5, 8., 8.), 4., white(1.))?;
        }
        let elapsed = gfx.layout(&clock(i64::from(self.elapsed) * 1000), &small, 12.)?;
        gfx::draw_text(ctx, &elapsed, 10., 55., white(0.85))?;
        let remaining = clock(i64::from(duration - self.elapsed) * 1000);
        let left = gfx.layout(&format!("−{remaining}"), &small, 12.)?;
        gfx::draw_text(ctx, &left, 188. - left.width, 55., white(0.85))?;
        for (target, cx) in [
            (Target::Previous, 59.),
            (Target::Play, 99.),
            (Target::NextTrack, 139.),
        ] {
            let hot = self.active(target);
            if target == Target::Play || hot {
                let r = if hot { 13. } else { 12. };
                let color = if target == Target::Play {
                    white(0.94)
                } else {
                    white(0.15)
                };
                gfx::fill_rounded(ctx, rect(cx - r, 77. - r, r * 2., r * 2.), r, color)?;
            }
        }
        sign("\u{E892}", 59., 77., white(1.))?;
        sign(
            if self.playing { "\u{E769}" } else { "\u{E768}" },
            99.,
            77.,
            DARK,
        )?;
        sign("\u{E893}", 139., 77., white(1.))
    }
}

/// A miniature sunset and its palette behind the player.
fn demo_album(ctx: &ID2D1DeviceContext, track: usize, backdrop: bool) -> Result<()> {
    use windows::Win32::Graphics::Direct2D::Common::*;
    let gradient = |r: D2D_RECT_F, radius: f32, colors: [Color; 3]| -> Result<()> {
        let stops = [0., 0.55, 1.]
            .into_iter()
            .zip(colors)
            .map(|(position, color)| {
                let mut color = gfx::d2d_color(color);
                match track {
                    1 => std::mem::swap(&mut color.r, &mut color.b),
                    2 => std::mem::swap(&mut color.r, &mut color.g),
                    _ => {}
                }
                D2D1_GRADIENT_STOP { position, color }
            })
            .collect::<Vec<_>>();
        unsafe {
            let target: ID2D1RenderTarget = ctx.cast()?;
            let stops = target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let brush = ctx.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: gfx::v2(r.left, r.top),
                    endPoint: gfx::v2(r.left + (r.right - r.left) * 0.35, r.bottom),
                },
                None,
                &stops,
            )?;
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        Ok(())
    };
    if backdrop {
        gradient(
            rect(0., 0., 198., 97.),
            12.,
            [
                Color::rgba(189, 98, 65, 255),
                Color::rgba(123, 57, 78, 255),
                Color::rgba(55, 33, 63, 255),
            ],
        )?;
        return gfx::stroke_rounded(ctx, rect(0., 0., 198., 97.), 12., 1., white(0.16));
    }
    gradient(
        rect(10., 7., 37., 37.),
        6.,
        [
            Color::rgba(93, 46, 114, 255),
            Color::rgba(255, 126, 84, 255),
            Color::rgba(39, 23, 75, 255),
        ],
    )?;
    gfx::fill_rounded(
        ctx,
        rect(21., 14., 15., 15.),
        7.5,
        Color::rgba(255, 231, 154, 255),
    )?;
    for (i, w) in [25., 14., 18., 10., 5.].into_iter().enumerate() {
        gfx::fill_rounded(
            ctx,
            rect(28.5 - w / 2., 28. + i as f32 * 2.5, w, 1.),
            0.5,
            white(0.66),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(demo: &mut Demo, view: View, x: f32, y: f32) {
        demo.pointer(view, WM_LBUTTONDOWN, x, y);
        demo.pointer(view, WM_LBUTTONUP, x, y);
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.0001, "{a} ≠ {b}");
    }

    #[test]
    fn mixer_drag_stays_on_original_channel_outside_picture() {
        for hide in [true, false] {
            let mut c = Choices::new(Lang::En);
            c.hide = hide;
            let mut demo = Demo::default();
            let view = View::page(&c, false);
            let (x, y, w, _) = bounds(&c, false);
            let k = w / WIDTH;
            demo.pointer(view, WM_LBUTTONDOWN, x + 109. * k, y + 32. * k);
            near(demo.level(0), 0.5);
            demo.pointer(view, WM_MOUSEMOVE, -50., y + 105. * k);
            near(demo.level(0), 0.);
            near(demo.level(1), 0.24);
            demo.pointer(view, WM_LBUTTONUP, W + 50., HERO + 200.);
            near(demo.level(0), 1.);
            assert!(demo.held.is_none());
            for i in 1..=3 {
                let row = y + app_y(i - 1) * k;
                click(&mut demo, view, x + 143.5 * k, row);
                near(demo.level(i), 0.5);
                click(&mut demo, view, x + 17. * k, row);
                near(demo.level(i), 0.);
                click(&mut demo, view, x + 17. * k, row);
                near(demo.level(i), 0.5);
            }
            near(demo.level(0), 1.);
        }
    }

    #[test]
    fn compact_view_shares_sound_but_not_app_hit_areas() {
        let c = Choices::new(Lang::Fr);
        let mut demo = Demo::default();
        let layout = center::Layout::new(&c);
        let view = View::compact(layout.master, layout.player);
        let (x, y, w, _) = layout.master;
        let k = w / WIDTH;
        assert!(!demo.hit_compact(layout.master, layout.player, x + 20. * k, y + 12. * k));
        click(&mut demo, view, x + 21. * k, y + 32. * k);
        assert!(demo.muted[0]);
        click(&mut demo, view, x + 109. * k, y + 32. * k);
        assert!(!demo.muted[0]);
        near(demo.level(0), 0.5);
        let (px, py, _, _) = layout.player;
        click(&mut demo, view, px + 99. * k, py + 77. * k);
        assert!(demo.playing);
        click(&mut demo, view, px + 99. * k, py + 51.5 * k);
        assert_eq!(demo.elapsed, 90);
        near(demo.level(1), 0.24);
        near(demo.level(2), 0.78);
    }

    #[test]
    fn output_menu_blocks_underlying_slider_and_closes_on_selection() {
        let c = Choices::new(Lang::Fr);
        let mut demo = Demo::default();
        let view = View::page(&c, false);
        let (x, y, _, _) = bounds(&c, false);
        click(&mut demo, view, x + 150., y + 12.);
        assert!(demo.menu);
        assert_eq!(view.pick(true, x + 100., y + 32.), Some(Target::Device(0)));
        click(&mut demo, view, x + 100., y + 59.);
        assert_eq!(demo.output, 1);
        assert!(!demo.menu);
        near(demo.level(0), 0.6);
        click(&mut demo, view, x + 55., y + 69.);
        assert!(demo.menu);
        click(&mut demo, view, 1., 1.);
        assert!(!demo.menu);
        assert_eq!(demo.output, 1);
    }

    #[test]
    fn seeking_pauses_progress_and_tracks_wrap() {
        let c = Choices::new(Lang::En);
        let mut demo = Demo::default();
        let view = View::page(&c, false);
        let (x, y, _, _) = bounds(&c, false);
        let y = y + PLAYER_Y;
        demo.tick();
        assert_eq!(demo.elapsed, 45);
        click(&mut demo, view, x + 99., y + 77.);
        demo.tick();
        assert_eq!(demo.elapsed, 46);
        demo.pointer(view, WM_LBUTTONDOWN, x + 99., y + 51.);
        demo.tick();
        assert_eq!(demo.elapsed, 90);
        demo.pointer(view, WM_LBUTTONUP, x + 188., y + 51.);
        demo.tick();
        assert_eq!((demo.track, demo.elapsed), (1, 0));
        for track in [0, 2] {
            click(&mut demo, view, x + 59., y + 77.);
            assert_eq!(demo.track, track);
        }
        click(&mut demo, view, x + 139., y + 77.);
        assert_eq!(demo.track, 0);
        demo.pointer(view, WM_LBUTTONDOWN, x + 99., y + 77.);
        demo.pointer(view, WM_LBUTTONUP, x + 59., y + 77.);
        assert!(demo.playing);
        assert_eq!(demo.track, 0);
    }

    #[test]
    fn both_indicators_control_the_same_volume_and_wheel_unmutes() {
        let mut c = Choices::new(Lang::Fr);
        let mut demo = Demo::default();
        for volume in [true, false] {
            c.volume = volume;
            let view = View::page(&c, true);
            let (x, y, _, h) = bounds(&c, true);
            let y = y + h / 2.;
            let (left, width) = osd_track(volume);
            click(&mut demo, view, x + left + width * 0.75, y);
            near(demo.level(0), 0.75);
            click(&mut demo, view, x + 15., y);
            near(demo.level(0), 0.);
            assert!(demo.wheel(MASTER_SLIDER, 1.));
            near(demo.level(0), 0.77);
        }
    }

    #[test]
    fn windows_quick_settings_use_independent_sliders_and_toggles() {
        let mut c = Choices::new(Lang::En);
        c.center = false;
        c.hide = false;
        let mut demo = Demo::default();
        let view = View::page(&c, false);
        let (x, y, _, _) = bounds(&c, false);
        click(&mut demo, view, x + 41., y + 25.);
        assert!(!demo.quick[0]);
        click(&mut demo, view, x + 115., y + 106.);
        near(demo.brightness, 0.5);
        near(demo.level(0), 0.6);
        click(&mut demo, view, x + 17., y + 128.);
        assert!(demo.muted[0]);
        demo.pointer(view, WM_LBUTTONDOWN, x + 200., y + 128.);
        demo.cancel_pointer();
        demo.pointer(view, WM_MOUSEMOVE, x + 30., y + 128.);
        near(demo.level(0), 1.);
        near(demo.brightness, 0.5);
    }
}
