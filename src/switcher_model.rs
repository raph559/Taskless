//! The Alt+Tab switcher without any drawing: the windows it lists, which
//! one is selected, and where each style places them for a selection.
//! The view (src/switcher.rs) moves its visuals to these places and the
//! compositor glides them there.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Cards,
    Icons,
    Stage,
}

impl Style {
    /// None for "windows" (Windows's own switcher) or anything unknown.
    pub fn parse(s: &str) -> Option<Style> {
        match s {
            "cards" => Some(Style::Cards),
            "icons" => Some(Style::Icons),
            "stage" => Some(Style::Stage),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub hwnd: isize,
    /// The app it belongs to (the dock's key): the icons style groups by it.
    pub app: String,
    pub title: String,
    /// Width over height of the window.
    pub aspect: f32,
}

#[derive(Clone, Debug)]
pub struct Model {
    /// Most recently used first (the window in front at 0); in the icons
    /// style, an app's windows follow each other.
    pub entries: Vec<Entry>,
    pub selected: usize,
    pub style: Style,
}

impl Model {
    /// `entries` most recently used first. The previous window (the one
    /// used before the one in front) is selected.
    pub fn new(mut entries: Vec<Entry>, style: Style) -> Model {
        let previous = entries.get(1).map(|e| e.hwnd);
        if style == Style::Icons {
            // Each app's windows together, apps in order of their first.
            let mut apps: Vec<&str> = Vec::new();
            for e in &entries {
                if !apps.contains(&e.app.as_str()) {
                    apps.push(&e.app);
                }
            }
            let rank: Vec<usize> = entries
                .iter()
                .map(|e| apps.iter().position(|a| *a == e.app).unwrap_or(0))
                .collect();
            let mut order: Vec<usize> = (0..entries.len()).collect();
            order.sort_by_key(|&i| rank[i]);
            let mut taken: Vec<Option<Entry>> = entries.into_iter().map(Some).collect();
            entries = order.into_iter().filter_map(|i| taken[i].take()).collect();
        }
        let selected = previous
            .and_then(|h| entries.iter().position(|e| e.hwnd == h))
            .unwrap_or(0);
        Model {
            entries,
            selected,
            style,
        }
    }

    pub fn step(&mut self, forward: bool) {
        let n = self.entries.len();
        if n == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % n
        } else {
            (self.selected + n - 1) % n
        };
    }

    pub fn select(&mut self, i: usize) {
        if i < self.entries.len() {
            self.selected = i;
        }
    }

    /// A window went: the selection stays on the same window, or moves to
    /// the next one (the last if it was the last).
    pub fn remove(&mut self, hwnd: isize) {
        let Some(i) = self.entries.iter().position(|e| e.hwnd == hwnd) else {
            return;
        };
        self.entries.remove(i);
        if i < self.selected {
            self.selected -= 1;
        }
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    /// Apps in order, each with its entries' indices (consecutive in the
    /// icons style).
    pub fn groups(&self) -> Vec<(String, Vec<usize>)> {
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            match groups.iter_mut().find(|g| g.0 == e.app) {
                Some(g) => g.1.push(i),
                None => groups.push((e.app.clone(), vec![i])),
            }
        }
        groups
    }

    /// The group the selection is in, and its place in it.
    pub fn selected_group(&self) -> Option<(usize, usize)> {
        self.groups()
            .iter()
            .enumerate()
            .find_map(|(g, (_, members))| {
                members
                    .iter()
                    .position(|&i| i == self.selected)
                    .map(|k| (g, k))
            })
    }
}

/// Where an item goes, in DIPs from the work area's top left. `w`, `h`:
/// its size before `scale`, which is about its centre; `rot_y`: degrees
/// about the vertical axis through its centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub rot_y: f32,
    pub opacity: f32,
    pub z: i32,
}

/// A style's placements for one selection. `items` follow the entries
/// (the groups in the icons style); rects are (x, y, w, h).
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub panel: Option<(f32, f32, f32, f32)>,
    pub items: Vec<Placement>,
    pub marker: Option<(f32, f32, f32, f32)>,
    /// The title capsule's top, centred on `caption_x`.
    pub caption_x: f32,
    pub caption_y: f32,
}

/// Sizes in DIPs, from the mockups (docs/mockups/alt-tab-styles.html).
pub mod size {
    /// Cards: the box a window's still fits in, between cards, inside the
    /// panel, the ring's distance from the still, the icon over the
    /// still's bottom edge (half of it below), the selected card's lift.
    pub const CARD_W: f32 = 220.0;
    pub const CARD_H: f32 = 138.0;
    pub const CARD_GAP: f32 = 18.0;
    pub const PANEL_PAD: f32 = 22.0;
    pub const PANEL_RADIUS: f32 = 22.0;
    pub const RING: f32 = 6.0;
    pub const CARD_ICON: f32 = 32.0;
    pub const CARD_LIFT: f32 = 1.06;
    /// Icons: a slot, the icon in it, between slots, inside the capsule.
    pub const SLOT: f32 = 64.0;
    pub const ICON: f32 = 52.0;
    pub const SLOT_GAP: f32 = 12.0;
    pub const CAPSULE_PAD: f32 = 16.0;
    /// Title capsule height and space between it and the panel or still.
    pub const CAPTION_H: f32 = 28.0;
    pub const CAPTION_FONT: f32 = 13.0;
    pub const CAPTION_GAP: f32 = 16.0;
    /// Stage: the middle item's share of the screen, the neighbours'
    /// scale and turn, the step between items.
    pub const STAGE_W: f32 = 0.46;
    pub const STAGE_H: f32 = 0.6;
    pub const STAGE_SCALE: f32 = 0.62;
    pub const STAGE_TURN: f32 = 32.0;
    pub const STAGE_STEP: f32 = 0.24;
    /// App badge side and perspective depth, in DIPs.
    pub const STAGE_ICON: f32 = 40.0;
    pub const STAGE_DEPTH: f32 = 1400.0;
    /// The panels' and the middle's height on the screen (a little above
    /// the middle, where the eye already is).
    pub const CENTRE_Y: f32 = 0.46;
    /// The share of the screen panels may take.
    pub const MAX_SHARE: f32 = 0.8;
}

use size::*;

pub fn layout(model: &Model, screen: (f32, f32)) -> Frame {
    match model.style {
        Style::Cards => cards(model, screen),
        Style::Icons => icons(model, screen),
        Style::Stage => stage(model, screen, screen.1 * CENTRE_Y, CAPTION_H + CAPTION_GAP),
    }
}

/// A still's size fitted in `w` by `h` at the window's aspect.
fn fit(aspect: f32, w: f32, h: f32) -> (f32, f32) {
    let aspect = if aspect.is_finite() && aspect > 0.05 {
        aspect
    } else {
        1.6
    };
    if w / h > aspect {
        (h * aspect, h)
    } else {
        (w, w / aspect)
    }
}

fn plain(x: f32, y: f32, w: f32, h: f32) -> Placement {
    Placement {
        x,
        y,
        w,
        h,
        scale: 1.0,
        rot_y: 0.0,
        opacity: 1.0,
        z: 0,
    }
}

fn cards(model: &Model, (sw, sh): (f32, f32)) -> Frame {
    let n = model.entries.len();
    if n == 0 {
        return Frame {
            panel: None,
            items: Vec::new(),
            marker: None,
            caption_x: sw / 2.0,
            caption_y: 0.0,
        };
    }
    let (max_w, max_h) = (sw * MAX_SHARE, sh * MAX_SHARE);
    // The largest scale (down from 1) at which the grid fits.
    let mut k = 1.0f32;
    let (cols, rows) = loop {
        let (cw, ch, gap, pad) = (CARD_W * k, CARD_H * k, CARD_GAP * k, PANEL_PAD * k);
        let cols = (((max_w - 2.0 * pad + gap) / (cw + gap)).floor() as usize).clamp(1, n);
        let rows = n.div_ceil(cols);
        let h = rows as f32 * ch
            + (rows - 1) as f32 * (gap + CARD_ICON * k / 2.0)
            + 2.0 * pad
            + CARD_ICON * k / 2.0;
        if h <= max_h || k < 0.2 {
            break (cols, rows);
        }
        k *= 0.92;
    };
    let (cw, ch, gap, pad) = (CARD_W * k, CARD_H * k, CARD_GAP * k, PANEL_PAD * k);
    let row_pitch = ch + gap + CARD_ICON * k / 2.0;
    let pw = cols as f32 * cw + (cols - 1) as f32 * gap + 2.0 * pad;
    let ph = rows as f32 * ch
        + (rows - 1) as f32 * (gap + CARD_ICON * k / 2.0)
        + 2.0 * pad
        + CARD_ICON * k / 2.0;
    let (px, py) = ((sw - pw) / 2.0, sh * CENTRE_Y - ph / 2.0);
    let mut items = Vec::with_capacity(n);
    for (i, e) in model.entries.iter().enumerate() {
        let (r, c) = (i / cols, i % cols);
        // The last row, shorter, is centred.
        let in_row = if r == rows - 1 { n - r * cols } else { cols };
        let row_w = in_row as f32 * cw + (in_row - 1) as f32 * gap;
        let cell_x = px + (pw - row_w) / 2.0 + c as f32 * (cw + gap);
        let cell_y = py + pad + r as f32 * row_pitch;
        let (w, h) = fit(e.aspect, cw, ch);
        let mut p = plain(cell_x + (cw - w) / 2.0, cell_y + (ch - h) / 2.0, w, h);
        if i == model.selected {
            p.scale = CARD_LIFT;
            p.z = 1;
        }
        items.push(p);
    }
    let marker = items.get(model.selected).map(|p| {
        let (w, h) = (p.w * p.scale, p.h * p.scale);
        let r = RING * k;
        (
            p.x + (p.w - w) / 2.0 - r,
            p.y + (p.h - h) / 2.0 - r,
            w + 2.0 * r,
            h + 2.0 * r,
        )
    });
    Frame {
        panel: Some((px, py, pw, ph)),
        items,
        marker,
        caption_x: sw / 2.0,
        caption_y: py + ph + CAPTION_GAP,
    }
}

fn icons(model: &Model, (sw, sh): (f32, f32)) -> Frame {
    let groups = model.groups();
    let n = groups.len();
    if n == 0 {
        return Frame {
            panel: None,
            items: Vec::new(),
            marker: None,
            caption_x: sw / 2.0,
            caption_y: 0.0,
        };
    }
    let natural = n as f32 * SLOT + (n - 1) as f32 * SLOT_GAP + 2.0 * CAPSULE_PAD;
    let k = (sw * MAX_SHARE / natural).min(1.0);
    let (slot, gap, pad, icon) = (SLOT * k, SLOT_GAP * k, CAPSULE_PAD * k, ICON * k);
    let pw = natural * k;
    let ph = slot + 2.0 * pad;
    let (px, py) = ((sw - pw) / 2.0, sh * CENTRE_Y - ph / 2.0);
    let selected = model.selected_group().map(|g| g.0).unwrap_or(0);
    let items = (0..n)
        .map(|g| {
            let sx = px + pad + g as f32 * (slot + gap);
            let mut p = plain(
                sx + (slot - icon) / 2.0,
                py + pad + (slot - icon) / 2.0,
                icon,
                icon,
            );
            if g == selected {
                p.scale = 1.1;
                p.z = 1;
            }
            p
        })
        .collect();
    let marker = Some((
        px + pad + selected as f32 * (slot + gap),
        py + pad,
        slot,
        slot,
    ));
    Frame {
        panel: Some((px, py, pw, ph)),
        items,
        marker,
        caption_x: sw / 2.0,
        caption_y: py + ph + CAPTION_GAP,
    }
}

/// Stage leaves the bottom edge to the app icon. The preview has its
/// own perspective centre and reserves less room for the title above.
pub fn stage(model: &Model, (sw, sh): (f32, f32), cy: f32, title_space: f32) -> Frame {
    let cx = sw / 2.0;
    let mut caption_y = cy;
    let items = model
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let d = i as i32 - model.selected as i32;
            let far = d.unsigned_abs().min(4) as i32;
            let (w, h) = fit(e.aspect, sw * STAGE_W, sh * STAGE_H);
            let x = cx + (d.signum() * far) as f32 * sw * STAGE_STEP;
            let mut p = plain(x - w / 2.0, cy - h / 2.0, w, h);
            if d == 0 {
                caption_y = (p.y - title_space).max(0.0);
            } else {
                p.scale = STAGE_SCALE;
                p.rot_y = -(d.signum() as f32) * STAGE_TURN;
            }
            p.opacity = match far {
                0 => 1.0,
                1 => 0.85,
                2 => 0.6,
                3 => 0.3,
                _ => 0.0,
            };
            p.z = 10 - far;
            p
        })
        .collect();
    Frame {
        panel: None,
        items,
        marker: None,
        caption_x: cx,
        caption_y,
    }
}

/// Two titles briefly share the row during a glide. The cards shrink
/// and turn as they move one step apart, leaving a little extra room.
pub fn stage_title_width(screen_w: f32) -> f32 {
    screen_w * STAGE_STEP * 1.08
}

/// Bind to the actual animated scale, so a change of direction halfway
/// through a glide also reverses the fade without restarting a timer.
pub fn stage_title_fade() -> String {
    format!("Clamp((frame.Scale.X - {STAGE_SCALE}) / (1.0 - {STAGE_SCALE}), 0.0, 1.0)")
}

/// Repeat intervals (ms) for pointer-driven Stage turning, from just beside
/// the centre window to the screen's outer edge.
pub const STAGE_TURN_SLOW_MS: f32 = 480.0;
pub const STAGE_TURN_FAST_MS: f32 = 210.0;

/// Pointer-driven rotation on the Stage: moving past the centre window's
/// left or right edge returns `(forward, interval_ms)` while more windows
/// remain in that direction, or `None` inside the centre zone or at the end.
pub fn stage_turn_zone(
    x: f32,
    screen_w: f32,
    center_w: f32,
    selected: usize,
    len: usize,
) -> Option<(bool, u32)> {
    if len <= 1 || screen_w <= 0.0 {
        return None;
    }
    let cx = screen_w / 2.0;
    let dead_half = (center_w / 2.0).clamp(screen_w * 0.18, screen_w * 0.30);
    let left_edge = cx - dead_half;
    let right_edge = cx + dead_half;
    let (forward, depth) = if x < left_edge {
        if selected == 0 {
            return None;
        }
        (false, ((left_edge - x) / left_edge.max(1.0)).clamp(0.0, 1.0))
    } else if x > right_edge {
        if selected + 1 >= len {
            return None;
        }
        (
            true,
            ((x - right_edge) / (screen_w - right_edge).max(1.0)).clamp(0.0, 1.0),
        )
    } else {
        return None;
    };
    let ms =
        (STAGE_TURN_SLOW_MS - (STAGE_TURN_SLOW_MS - STAGE_TURN_FAST_MS) * depth).round() as u32;
    Some((forward, ms))
}

/// The order to draw `items` in, bottom first: lower `z` first, ties in
/// their own order.
pub fn draw_order(items: &[Placement]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| items[i].z);
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(hwnd: isize, app: &str) -> Entry {
        Entry {
            hwnd,
            app: app.into(),
            title: format!("window {hwnd}"),
            aspect: 1.6,
        }
    }

    fn model(n: isize, style: Style) -> Model {
        Model::new(
            (1..=n).map(|h| entry(h, &format!("app{h}"))).collect(),
            style,
        )
    }

    const SCREEN: (f32, f32) = (1920.0, 1040.0);

    fn inside(outer: (f32, f32, f32, f32), p: &Placement) -> bool {
        p.x >= outer.0 - 0.01
            && p.y >= outer.1 - 0.01
            && p.x + p.w <= outer.0 + outer.2 + 0.01
            && p.y + p.h <= outer.1 + outer.3 + 0.01
    }

    #[test]
    fn styles_parse() {
        assert_eq!(Style::parse("cards"), Some(Style::Cards));
        assert_eq!(Style::parse("icons"), Some(Style::Icons));
        assert_eq!(Style::parse("stage"), Some(Style::Stage));
        assert_eq!(Style::parse("windows"), None);
    }

    #[test]
    fn new_selects_previous() {
        assert_eq!(model(3, Style::Cards).selected, 1);
    }

    #[test]
    fn step_wraps() {
        let mut m = model(3, Style::Cards);
        m.step(true);
        assert_eq!(m.selected, 2);
        m.step(true);
        assert_eq!(m.selected, 0);
        m.step(false);
        assert_eq!(m.selected, 2);
    }

    #[test]
    fn empty_and_single() {
        let mut empty = model(0, Style::Cards);
        empty.step(true);
        empty.step(false);
        assert_eq!(empty.selected, 0);
        assert!(empty.selected_entry().is_none());
        for style in [Style::Cards, Style::Icons, Style::Stage] {
            empty.style = style;
            assert!(layout(&empty, SCREEN).items.is_empty());
        }
        let mut one = model(1, Style::Cards);
        assert_eq!(one.selected, 0);
        one.step(true);
        assert_eq!(one.selected, 0);
        assert_eq!(layout(&one, SCREEN).items.len(), 1);
    }

    #[test]
    fn remove_selected_moves_to_neighbour() {
        let mut m = model(3, Style::Cards);
        m.select(2);
        m.remove(3);
        assert_eq!(m.selected, 1);
        assert_eq!(m.entries.len(), 2);
        let mut m = model(4, Style::Cards);
        m.select(2);
        m.remove(1);
        assert_eq!(m.selected, 1);
        assert_eq!(m.selected_entry().unwrap().hwnd, 3);
        m.remove(3);
        assert_eq!(m.selected_entry().unwrap().hwnd, 4);
        m.remove(2);
        m.remove(4);
        assert!(m.entries.is_empty());
        assert_eq!(m.selected, 0);
    }

    #[test]
    fn icons_group_windows_of_an_app() {
        let m = Model::new(
            vec![entry(1, "A"), entry(2, "B"), entry(3, "A")],
            Style::Icons,
        );
        let order: Vec<isize> = m.entries.iter().map(|e| e.hwnd).collect();
        assert_eq!(order, [1, 3, 2]);
        assert_eq!(
            m.groups(),
            [("A".to_string(), vec![0, 1]), ("B".to_string(), vec![2])]
        );
        // The previous window (2, of B) is selected; Tab then goes
        // through A's windows.
        let mut m = m;
        assert_eq!(m.selected_entry().unwrap().hwnd, 2);
        m.step(true);
        assert_eq!(m.selected_entry().unwrap().hwnd, 1);
        m.step(true);
        assert_eq!(m.selected_entry().unwrap().hwnd, 3);
        assert_eq!(layout(&m, SCREEN).items.len(), 2);
    }

    #[test]
    fn cards_wrap_within_bounds() {
        let m = model(30, Style::Cards);
        let f = layout(&m, SCREEN);
        let panel = f.panel.unwrap();
        assert!(panel.2 <= SCREEN.0 * 0.8 + 0.01, "{panel:?}");
        assert!(panel.3 <= SCREEN.1 * 0.8 + 0.01, "{panel:?}");
        assert!(panel.0 >= 0.0 && panel.1 >= 0.0);
        assert_eq!(f.items.len(), 30);
        assert!(f.items.iter().all(|p| inside(panel, p)));
    }

    #[test]
    fn cards_few_windows_one_row_centred() {
        let f = layout(&model(4, Style::Cards), SCREEN);
        let panel = f.panel.unwrap();
        assert!((panel.0 + panel.2 / 2.0 - SCREEN.0 / 2.0).abs() < 0.5);
        let y0 = f.items[0].y;
        assert!(
            f.items
                .iter()
                .all(|p| (p.y + p.h / 2.0 - (y0 + f.items[0].h / 2.0)).abs() < 0.5)
        );
    }

    #[test]
    fn marker_follows_selection() {
        let mut m = model(5, Style::Cards);
        for i in 0..5 {
            m.select(i);
            let f = layout(&m, SCREEN);
            let marker = f.marker.unwrap();
            assert!(
                inside(marker, &f.items[i]),
                "{i}: {marker:?} {:?}",
                f.items[i]
            );
            assert!(f.items[i].z > f.items[(i + 1) % 5].z);
        }
        let mut m = model(5, Style::Icons);
        m.select(3);
        let f = layout(&m, SCREEN);
        assert!(inside(f.marker.unwrap(), &f.items[3]));
    }

    #[test]
    fn stage_centres_selection() {
        let mut m = model(9, Style::Stage);
        m.select(4);
        let f = layout(&m, SCREEN);
        assert!(f.panel.is_none() && f.marker.is_none());
        let mid = &f.items[4];
        assert!((mid.x + mid.w / 2.0 - SCREEN.0 / 2.0).abs() < 0.5);
        assert_eq!((mid.opacity, mid.scale, mid.rot_y), (1.0, 1.0, 0.0));
        assert!(mid.w <= SCREEN.0 * 0.46 + 0.01 && mid.h <= SCREEN.1 * 0.6 + 0.01);
        // Neighbours smaller, turned toward the middle, on each side.
        assert!(f.items[3].x < mid.x && f.items[5].x > mid.x);
        assert!(f.items[3].scale < 1.0 && f.items[3].rot_y != 0.0);
        assert_eq!(f.items[3].rot_y, -f.items[5].rot_y);
        assert!(f.items[3].z < mid.z);
        assert_eq!(f.items[0].opacity, 0.0);
        assert_eq!(f.items[8].opacity, 0.0);
        assert!(f.items[2].opacity > 0.0);
    }

    #[test]
    fn stage_title_tracks_the_top_of_the_selected_window() {
        let mut m = model(3, Style::Stage);
        for (i, aspect) in [0.55, 1.6, 3.2].into_iter().enumerate() {
            m.entries[i].aspect = aspect;
            m.select(i);
            for screen in [SCREEN, (1280., 720.), (640., 360.)] {
                let f = layout(&m, screen);
                let p = f.items[i];
                assert!(f.caption_y >= 0.);
                assert!((f.caption_x - (p.x + p.w / 2.)).abs() < 0.01);
                assert!((f.caption_y + CAPTION_H + CAPTION_GAP - p.y).abs() < 0.01);
            }
        }
        for style in [Style::Cards, Style::Icons] {
            let f = layout(&model(3, style), SCREEN);
            let (_, y, _, h) = f.panel.unwrap();
            assert!(f.caption_y > y + h);
        }
    }

    #[test]
    fn stage_draws_the_middle_last() {
        let mut m = model(9, Style::Stage);
        m.select(4);
        let order = draw_order(&layout(&m, SCREEN).items);
        assert_eq!(order.len(), 9);
        assert_eq!(*order.last().unwrap(), 4);
        // The farthest first, the neighbours just under the middle.
        assert!(order.iter().position(|&i| i == 0).unwrap() < order.iter().position(|&i| i == 3).unwrap());
        assert!(order.iter().position(|&i| i == 8).unwrap() < order.iter().position(|&i| i == 5).unwrap());
    }

    #[test]
    fn cards_draw_the_selected_last() {
        let mut m = model(5, Style::Cards);
        m.select(2);
        assert_eq!(draw_order(&layout(&m, SCREEN).items), [0, 1, 3, 4, 2]);
    }

    #[test]
    fn stage_turn_zone_is_quiet_in_centre_faster_at_edges_and_stops_at_ends() {
        let sw = 2048.0;
        let cw = sw * STAGE_W;
        // Centre dead zone stays idle.
        assert_eq!(stage_turn_zone(sw / 2.0, sw, cw, 3, 7), None);
        assert_eq!(stage_turn_zone(sw / 2.0 - cw * 0.45, sw, cw, 3, 7), None);
        assert_eq!(stage_turn_zone(sw / 2.0 + cw * 0.45, sw, cw, 3, 7), None);
        // Right side steps forward, faster closer to the outer edge.
        let (fwd_near, ms_near) = stage_turn_zone(sw * 0.76, sw, cw, 3, 7).unwrap();
        let (fwd_far, ms_far) = stage_turn_zone(sw - 4.0, sw, cw, 3, 7).unwrap();
        assert!(fwd_near && fwd_far);
        assert!(ms_far < ms_near);
        // Left side steps backward.
        let (left_fwd, _) = stage_turn_zone(10.0, sw, cw, 3, 7).unwrap();
        assert!(!left_fwd);
        // Stops cleanly at the ends of the row instead of wrapping.
        assert_eq!(stage_turn_zone(10.0, sw, cw, 0, 7), None);
        assert_eq!(stage_turn_zone(sw - 10.0, sw, cw, 6, 7), None);
        assert!(stage_turn_zone(sw - 10.0, sw, cw, 0, 7).is_some());
        assert!(stage_turn_zone(10.0, sw, cw, 6, 7).is_some());
    }
}
