//! Native frosted-glass hardware detail panel (CPU, GPU, Memory, Network).
//!
//! Opens below a clicked top-bar hardware metric without taking focus.
//! Uses the same frosted glass material, specular edge light, outer shadow,
//! and `Motion::Panels` timing as the Control Center (`src/control.rs`).
//!
//! Event-driven only: the Direct2D surface redraws strictly when live data,
//! active tab/GPU card, keyboard focus, or chart hover scrub index changes.
//! Active tab gliding and button hover highlights are driven on the compositor.

use crate::config::{Color, Config};
use crate::format::Lang;
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock, v2, v3};
use crate::motion::Motion;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
};
use windows::core::*;
use windows_numerics::Vector3;

/// Duration of the panel's closing animation in milliseconds (scaled by `Motion::Panels`).
pub const CLOSE_MS: i64 = 120;

const OPEN_MS: i64 = 190;
const TAB_GLIDE_MS: i64 = 180;
const HOVER_MS: i64 = 110;
const SWITCH_FADE_MS: i64 = 120;

/// Panel geometry in DIPs.
const W: f32 = 328.0;
const PX: f32 = 16.0;
const CW: f32 = W - 2.0 * PX;
const PT: f32 = 12.0;
const PB: f32 = 12.0;
const RADIUS: f32 = 18.0;
const MODULE_R: f32 = 12.0;
const SHADOW: f32 = 22.0;
const GAP: f32 = 8.0;

const TAB_H: f32 = 28.0;
const TAB_INSET: f32 = 2.5;
const HEADER_H: f32 = 22.0;
const GPU_PILL_H: f32 = 24.0;
const HERO_H: f32 = 44.0;
const BAR_H: f32 = 6.0;
const MEM_BAR_H: f32 = 7.0;
const MEM_LEGEND_H: f32 = 14.0;
const CHART_PAD_X: f32 = 10.0;
const CHART_PAD_TOP: f32 = 8.0;
const CHART_PAD_BOT: f32 = 6.0;
const CHART_AXIS_H: f32 = 15.0;
const CHART_PLOT_H: f32 = 66.0;
const NET_PLOT_H: f32 = 74.0;
const CORES_HDR_H: f32 = 15.0;
const CORES_BAR_H: f32 = 26.0;
const CORES_BAR_TWO_ROW_H: f32 = 40.0;
const DETAIL_ROW_H: f32 = 22.0;
const DETAIL_PAD_Y: f32 = 6.0;
const PROC_TITLE_H: f32 = 16.0;
const PROC_ROW_H: f32 = 22.0;
const PROC_GAP: f32 = 3.0;
const SINCE_BOOT_H: f32 = 54.0;
const UNAVAIL_H: f32 = 92.0;
const FOOTER_H: f32 = 32.0;
const SECTION_GAP: f32 = 10.0;

const HISTORY_WINDOW: usize = 60;
const MAX_PROCESSES: usize = 5;

/// Glass material & macOS Sequoia-aligned subsystem palette.
const TILE_TINT: Color = Color::rgba(24, 26, 34, 195);
const MODULE_BG: Color = Color::rgba(255, 255, 255, 13);
const MODULE_BORDER: Color = Color::rgba(255, 255, 255, 18);
const TRACK_BG: Color = Color::rgba(255, 255, 255, 28);
const DIVIDER: Color = Color::rgba(255, 255, 255, 22);
const GRID_LINE: Color = Color::rgba(255, 255, 255, 16);
const BASELINE: Color = Color::rgba(255, 255, 255, 30);

const CPU_BLUE: Color = Color::rgba(56, 189, 248, 255);
const GPU_GREEN: Color = Color::rgba(52, 211, 153, 255);
const RAM_VIOLET: Color = Color::rgba(167, 139, 250, 255);
const RAM_CACHED: Color = Color::rgba(196, 181, 253, 150);
const NET_RX: Color = Color::rgba(56, 189, 248, 255);
const NET_TX: Color = Color::rgba(251, 146, 60, 255);
const NET_RX_LIGHT: Color = Color::rgba(125, 211, 252, 255);
const NET_TX_LIGHT: Color = Color::rgba(253, 186, 116, 255);

const CALLOUT_BG: Color = Color::rgba(14, 16, 24, 242);
const CALLOUT_BORDER: Color = Color::rgba(255, 255, 255, 48);

/// Segoe Fluent Icons glyphs (verified in `SegoeIcons.ttf`).
const ICON_CPU: &str = "\u{E950}";
const ICON_GPU: &str = "\u{E7F4}";
const ICON_RAM: &str = "\u{E964}";
const ICON_ETHERNET: &str = "\u{E839}";
const ICON_WIFI: &str = "\u{E701}";
const ICON_TASKMGR: &str = "\u{E9D9}";

const KINDS: [Kind; 4] = [Kind::Cpu, Kind::Gpu, Kind::Memory, Kind::Network];

type Rect = (f32, f32, f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Cpu,
    Gpu,
    Memory,
    Network,
}

impl Kind {
    fn index(self) -> usize {
        match self {
            Kind::Cpu => 0,
            Kind::Gpu => 1,
            Kind::Memory => 2,
            Kind::Network => 3,
        }
    }

    fn step(self, delta: isize) -> Self {
        let next = (self.index() as isize + delta).rem_euclid(KINDS.len() as isize) as usize;
        KINDS[next]
    }

    fn tab_label(self, lang: Lang) -> &'static str {
        match self {
            Kind::Cpu => "CPU",
            Kind::Gpu => "GPU",
            Kind::Memory => "RAM",
            Kind::Network => {
                if lang == Lang::Fr {
                    "Réseau"
                } else {
                    "Network"
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessRow {
    pub name: String,
    pub value_label: String,
    pub share: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CpuData {
    pub name: String,
    pub usage: f32,
    pub frequency_mhz: Option<f32>,
    pub per_core: Vec<f32>,
    pub history: Vec<f32>,
    pub top_processes: Vec<ProcessRow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuCard {
    pub name: String,
    pub integrated: bool,
    pub usage: f32,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    pub temperature_c: Option<f32>,
    pub power_w: Option<f32>,
    pub fan_percent: Option<f32>,
    pub clock_mhz: Option<f32>,
    pub history: Vec<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuData {
    pub cards: Vec<GpuCard>,
    pub top_processes: Vec<ProcessRow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryData {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub commit_used_bytes: u64,
    pub commit_total_bytes: u64,
    pub cached_bytes: u64,
    pub history: Vec<f32>,
    pub top_processes: Vec<ProcessRow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkData {
    pub connected: bool,
    pub interface_name: String,
    pub is_wifi: bool,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub link_speed_bps: u64,
    pub total_rx_bytes: u64,
    pub total_tx_bytes: u64,
    pub rx_history: Vec<f64>,
    pub tx_history: Vec<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    pub cpu: CpuData,
    pub gpu: GpuData,
    pub memory: MemoryData,
    pub network: NetworkData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Switched(Kind),
    OpenTaskManager,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Tab(Kind),
    GpuCard(usize),
    Chart,
    Footer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Tab,
    GpuCard(usize),
    Footer,
}

/// Complete DIP geometry of the active tab, shared by rendering and hit-testing.
#[derive(Clone, Debug, PartialEq)]
struct Layout {
    kind: Kind,
    height: f32,
    tab_track: Rect,
    tabs: [(Kind, Rect); 4],
    header: Rect,
    gpu_pills: Vec<Rect>,
    hero: Option<Rect>,
    progress_bar: Option<Rect>,
    memory_legend: Option<Rect>,
    chart_card: Option<Rect>,
    chart_plot: Option<Rect>,
    chart_axis_y: f32,
    cores_card: Option<Rect>,
    cores_bars: Option<Rect>,
    details_card: Option<Rect>,
    detail_rows: Vec<Rect>,
    since_boot_card: Option<Rect>,
    processes_title_y: Option<f32>,
    process_rows: Vec<Rect>,
    unavailable_card: Option<Rect>,
    footer: Rect,
}

fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn sanitize_f64(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn gpu_sensor_count(card: &GpuCard) -> usize {
    usize::from(card.temperature_c.is_some())
        + usize::from(card.power_w.is_some())
        + usize::from(card.fan_percent.is_some())
        + usize::from(card.clock_mhz.is_some())
}

fn memory_detail_count(m: &MemoryData) -> usize {
    usize::from(m.total_bytes > 0)
        + usize::from(m.commit_used_bytes > 0 || m.commit_total_bytes > 0)
        + usize::from(m.cached_bytes > 0)
}

fn tab_rects() -> (Rect, [(Kind, Rect); 4]) {
    let track = (PX, PT, CW, TAB_H);
    let seg_w = (CW - 2.0 * TAB_INSET) / 4.0;
    let seg_h = TAB_H - 2.0 * TAB_INSET;
    let tabs = std::array::from_fn(|i| {
        (
            KINDS[i],
            (
                PX + TAB_INSET + i as f32 * seg_w,
                PT + TAB_INSET,
                seg_w,
                seg_h,
            ),
        )
    });
    (track, tabs)
}

fn compute_layout(kind: Kind, data: &Data, gpu_index: usize) -> Layout {
    let (tab_track, tabs) = tab_rects();
    let mut y = PT + TAB_H + 12.0;
    let header = (PX, y, CW, HEADER_H);
    y += HEADER_H;

    let mut gpu_pills = Vec::new();
    let mut hero = None;
    let mut progress_bar = None;
    let mut memory_legend = None;
    let mut chart_card = None;
    let mut chart_plot = None;
    let mut chart_axis_y = 0.0;
    let mut cores_card = None;
    let mut cores_bars = None;
    let mut details_card = None;
    let mut detail_rows = Vec::new();
    let mut since_boot_card = None;
    let mut processes_title_y = None;
    let mut process_rows = Vec::new();
    let mut unavailable_card = None;

    let mut place_chart = |y: &mut f32, plot_h: f32| {
        *y += SECTION_GAP;
        let card_h = CHART_PAD_TOP + plot_h + CHART_AXIS_H + CHART_PAD_BOT;
        chart_card = Some((PX, *y, CW, card_h));
        chart_plot = Some((
            PX + CHART_PAD_X,
            *y + CHART_PAD_TOP,
            CW - 2.0 * CHART_PAD_X,
            plot_h,
        ));
        chart_axis_y = *y + CHART_PAD_TOP + plot_h + 2.0;
        *y += card_h;
    };

    let mut place_details = |y: &mut f32, count: usize| {
        if count == 0 {
            return;
        }
        *y += SECTION_GAP;
        let card_h = 2.0 * DETAIL_PAD_Y + count as f32 * DETAIL_ROW_H;
        details_card = Some((PX, *y, CW, card_h));
        for i in 0..count {
            detail_rows.push((
                PX + 10.0,
                *y + DETAIL_PAD_Y + i as f32 * DETAIL_ROW_H,
                CW - 20.0,
                DETAIL_ROW_H,
            ));
        }
        *y += card_h;
    };

    let mut place_processes = |y: &mut f32, count: usize| {
        *y += SECTION_GAP;
        processes_title_y = Some(*y);
        *y += PROC_TITLE_H + 5.0;
        let rows = count.clamp(1, MAX_PROCESSES);
        for i in 0..rows {
            process_rows.push((PX, *y, CW, PROC_ROW_H));
            *y += PROC_ROW_H;
            if i + 1 < rows {
                *y += PROC_GAP;
            }
        }
    };

    match kind {
        Kind::Cpu => {
            y += 8.0;
            hero = Some((PX, y, CW, HERO_H));
            y += HERO_H;

            place_chart(&mut y, CHART_PLOT_H);

            if !data.cpu.per_core.is_empty() {
                y += SECTION_GAP;
                let bars_h = if data.cpu.per_core.len() > 48 {
                    CORES_BAR_TWO_ROW_H
                } else {
                    CORES_BAR_H
                };
                let card_h = 8.0 + CORES_HDR_H + 6.0 + bars_h + 8.0;
                cores_card = Some((PX, y, CW, card_h));
                cores_bars = Some((PX + 10.0, y + 8.0 + CORES_HDR_H + 6.0, CW - 20.0, bars_h));
                y += card_h;
            }

            place_processes(&mut y, data.cpu.top_processes.len());
        }
        Kind::Gpu => {
            if data.gpu.cards.is_empty() {
                y += 10.0;
                unavailable_card = Some((PX, y, CW, UNAVAIL_H));
                y += UNAVAIL_H;
            } else {
                let card = &data.gpu.cards[gpu_index.min(data.gpu.cards.len() - 1)];
                if data.gpu.cards.len() > 1 {
                    y += 8.0;
                    let n = data.gpu.cards.len();
                    let gap = 6.0;
                    let pill_w = (CW - gap * (n - 1) as f32) / n as f32;
                    for i in 0..n {
                        gpu_pills.push((PX + i as f32 * (pill_w + gap), y, pill_w, GPU_PILL_H));
                    }
                    y += GPU_PILL_H;
                }

                y += 8.0;
                hero = Some((PX, y, CW, HERO_H));
                y += HERO_H;

                if card.vram_total_bytes > 0 {
                    y += 6.0;
                    progress_bar = Some((PX, y, CW, BAR_H));
                    y += BAR_H;
                }

                place_chart(&mut y, CHART_PLOT_H);
                place_details(&mut y, gpu_sensor_count(card));
                place_processes(&mut y, data.gpu.top_processes.len());
            }
        }
        Kind::Memory => {
            y += 8.0;
            hero = Some((PX, y, CW, HERO_H));
            y += HERO_H;

            if data.memory.total_bytes > 0 {
                y += 6.0;
                progress_bar = Some((PX, y, CW, MEM_BAR_H));
                y += MEM_BAR_H;
                if data.memory.cached_bytes > 0 {
                    y += 4.0;
                    memory_legend = Some((PX, y, CW, MEM_LEGEND_H));
                    y += MEM_LEGEND_H;
                }
            }

            place_chart(&mut y, CHART_PLOT_H);
            place_details(&mut y, memory_detail_count(&data.memory));
            place_processes(&mut y, data.memory.top_processes.len());
        }
        Kind::Network => {
            y += 8.0;
            hero = Some((PX, y, CW, HERO_H));
            y += HERO_H;

            place_chart(&mut y, NET_PLOT_H);

            if data.network.link_speed_bps > 0 {
                place_details(&mut y, 1);
                y += 8.0;
            } else {
                y += SECTION_GAP;
            }

            since_boot_card = Some((PX, y, CW, SINCE_BOOT_H));
            y += SINCE_BOOT_H;
        }
    }

    y += 12.0;
    let footer = (PX, y, CW, FOOTER_H);
    let height = y + FOOTER_H + PB;

    Layout {
        kind,
        height,
        tab_track,
        tabs,
        header,
        gpu_pills,
        hero,
        progress_bar,
        memory_legend,
        chart_card,
        chart_plot,
        chart_axis_y,
        cores_card,
        cores_bars,
        details_card,
        detail_rows,
        since_boot_card,
        processes_title_y,
        process_rows,
        unavailable_card,
        footer,
    }
}

impl Layout {
    fn tab_rect(&self, kind: Kind) -> Rect {
        self.tabs[kind.index()].1
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Hit> {
        for &(kind, r) in &self.tabs {
            if inside(r, x, y) {
                return Some(Hit::Tab(kind));
            }
        }
        for (i, &r) in self.gpu_pills.iter().enumerate() {
            if inside(r, x, y) {
                return Some(Hit::GpuCard(i));
            }
        }
        if let Some(plot) = self.chart_plot {
            // Slight vertical pad around the plot lets the pointer inspect baseline samples easily.
            let hit_plot = (plot.0 - 2.0, plot.1 - 4.0, plot.2 + 4.0, plot.3 + 8.0);
            if inside(hit_plot, x, y) {
                return Some(Hit::Chart);
            }
        }
        if inside(self.footer, x, y) {
            return Some(Hit::Footer);
        }
        None
    }

    fn history_len(&self, data: &Data, gpu_index: usize) -> usize {
        match self.kind {
            Kind::Cpu => data.cpu.history.len(),
            Kind::Gpu => data
                .gpu
                .cards
                .get(gpu_index.min(data.gpu.cards.len().saturating_sub(1)))
                .map_or(0, |c| c.history.len()),
            Kind::Memory => data.memory.history.len(),
            Kind::Network => data
                .network
                .rx_history
                .len()
                .max(data.network.tx_history.len()),
        }
    }

    fn scrub_at(&self, x: f32, y: f32, data: &Data, gpu_index: usize) -> Option<usize> {
        let plot = self.chart_plot?;
        let hit_plot = (plot.0 - 2.0, plot.1 - 4.0, plot.2 + 4.0, plot.3 + 8.0);
        if !inside(hit_plot, x, y) {
            return None;
        }
        let len = self.history_len(data, gpu_index);
        scrub_index_at(x, plot, len)
    }

    fn focus_rect(&self, focus: Focus, active_kind: Kind) -> Option<(Rect, f32)> {
        match focus {
            Focus::Tab => Some((self.tab_rect(active_kind), 7.0)),
            Focus::GpuCard(i) => self.gpu_pills.get(i).copied().map(|r| (r, 7.0)),
            Focus::Footer => Some((self.footer, 9.0)),
        }
    }
}

/// Snaps `peak` up (with ~10% headroom) to a clean human step (`1, 2, 2.5, 5, 10 * 10^k`),
/// never below `floor`. Keeps auto-scaled network ceilings legible and stable.
fn nice_ceiling(peak: f64, floor: f64) -> f64 {
    let floor = floor.max(1.0);
    if !peak.is_finite() || peak <= floor {
        return floor;
    }
    let target = peak * 1.1;
    let exp = target.log10().floor();
    let base = 10.0_f64.powf(exp);
    let norm = target / base;
    let step = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    (step * base).max(floor)
}

fn network_ceiling(rx: &[f64], tx: &[f64]) -> f64 {
    let peak = rx
        .iter()
        .chain(tx.iter())
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(0.0_f64, f64::max);
    nice_ceiling(peak, 10_000.0)
}

/// Projects `values` onto `plot`, right-aligned on a timeline of at least `HISTORY_WINDOW`
/// slots so the newest sample always sits at the right edge ("Now").
fn project_series(values: &[f64], ceiling: f64, plot: Rect, slots: usize) -> Vec<(f32, f32)> {
    let len = values.len();
    if len == 0 {
        return Vec::new();
    }
    let slots = slots.max(len).max(HISTORY_WINDOW).max(2);
    let start_slot = slots - len;
    let denom = (slots - 1) as f32;
    let usable_h = (plot.3 - 2.0).max(1.0);
    let ceil = if ceiling.is_finite() && ceiling > 0.0 {
        ceiling
    } else {
        1.0
    };

    values
        .iter()
        .enumerate()
        .map(|(i, &raw)| {
            let t = (start_slot + i) as f32 / denom;
            let x = plot.0 + t * plot.2;
            let frac = (sanitize_f64(raw) / ceil).clamp(0.0, 1.0) as f32;
            let y = plot.1 + 1.0 + usable_h * (1.0 - frac);
            (x, y)
        })
        .collect()
}

/// Maps a pointer `x` inside `plot` back to the corresponding sample index in `0..len`.
/// Returns `None` if `len == 0` or `x` lies in the unpopulated left portion of the timeline.
fn scrub_index_at(x: f32, plot: Rect, len: usize) -> Option<usize> {
    if len == 0 || plot.2 <= 0.0 {
        return None;
    }
    let slots = len.max(HISTORY_WINDOW).max(2);
    let t = ((x - plot.0) / plot.2).clamp(0.0, 1.0);
    let slot = (t * (slots - 1) as f32).round() as usize;
    let start_slot = slots - len;
    if slot < start_slot {
        return None;
    }
    Some((slot - start_slot).min(len - 1))
}

fn sample_x(index: usize, len: usize, plot: Rect, slots: usize) -> f32 {
    let slots = slots.max(len).max(HISTORY_WINDOW).max(2);
    let start_slot = slots - len;
    let t = (start_slot + index.min(len.saturating_sub(1))) as f32 / (slots - 1) as f32;
    plot.0 + t * plot.2
}

/// Computes the panel's window rectangle anchored below `anchor` and clamped to `work`.
fn place_window(anchor: POINT, work: RECT, height_dip: f32, s: f32) -> (RECT, i32, i32) {
    let pw = (W * s).round() as i32;
    let ph = (height_dip * s).round() as i32;
    let m = (SHADOW * s).round() as i32;
    let gap = (GAP * s).round() as i32;
    let edge = (8.0 * s).round() as i32;

    let max_x = (work.right - pw - edge).max(work.left + edge);
    let max_y = (work.bottom - ph - edge).max(work.top + edge);
    let x = (anchor.x - pw / 2).clamp(work.left + edge, max_x);
    let y = (anchor.y + gap).clamp(work.top + edge, max_y);
    let rect = RECT {
        left: x - m,
        top: y - m,
        right: x + pw + m,
        bottom: y + ph + m,
    };
    (rect, x, y)
}

// ---------------------------------------------------------------------------
// Private localized formatting & copy (FR / EN, zero em dashes, zero emoji)
// ---------------------------------------------------------------------------

fn fmt_num(v: f64, decimals: usize, lang: Lang) -> String {
    let v = sanitize_f64(v);
    let s = format!("{v:.decimals$}");
    if lang == Lang::Fr {
        s.replace('.', ",")
    } else {
        s
    }
}

fn fmt_num_trim(v: f64, decimals: usize, lang: Lang) -> String {
    let v = sanitize_f64(v);
    let rounded = if decimals == 0 {
        v.round()
    } else {
        let factor = 10.0_f64.powi(decimals as i32);
        (v * factor).round() / factor
    };
    if decimals > 0 && (rounded - rounded.round()).abs() < 1e-6 {
        format!("{:.0}", rounded.round())
    } else {
        fmt_num(rounded, decimals, lang)
    }
}

fn byte_unit(base: &str, lang: Lang) -> String {
    if lang == Lang::Fr {
        base.replace('B', "o")
    } else {
        base.to_string()
    }
}

fn fmt_percent(v: f32) -> String {
    format!("{}%", sanitize_f32(v).clamp(0.0, 100.0).round() as u32)
}

fn fmt_percent_scrub(v: f32, lang: Lang) -> String {
    let c = sanitize_f32(v).clamp(0.0, 100.0);
    if c > 0.0 && c < 10.0 {
        format!("{}%", fmt_num(c as f64, 1, lang))
    } else {
        format!("{}%", c.round() as u32)
    }
}

fn fmt_freq(mhz: f32, lang: Lang) -> String {
    let mhz = sanitize_f32(mhz).max(0.0);
    if mhz >= 1000.0 {
        format!("{} GHz", fmt_num(mhz as f64 / 1000.0, 2, lang))
    } else {
        format!("{} MHz", mhz.round() as u32)
    }
}

fn fmt_clock(mhz: f32) -> String {
    format!("{} MHz", sanitize_f32(mhz).max(0.0).round() as u32)
}

fn fmt_temp(c: f32) -> String {
    format!("{}°C", sanitize_f32(c).round() as i32)
}

fn fmt_power(w: f32, lang: Lang) -> String {
    let w = sanitize_f32(w).max(0.0);
    if w > 0.0 && w < 10.0 {
        format!("{} W", fmt_num(w as f64, 1, lang))
    } else {
        format!("{} W", w.round() as u32)
    }
}

fn fmt_bytes(bytes: u64, lang: Lang) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    let b = bytes as f64;
    if b >= TIB {
        format!("{} {}", fmt_num(b / TIB, 2, lang), byte_unit("TB", lang))
    } else if b >= GIB {
        let g = b / GIB;
        let dec = if g >= 100.0 { 0 } else { 1 };
        format!("{} {}", fmt_num_trim(g, dec, lang), byte_unit("GB", lang))
    } else if b >= MIB {
        let m = b / MIB;
        let dec = if (1.0..100.0).contains(&m) { 1 } else { 0 };
        format!("{} {}", fmt_num_trim(m, dec, lang), byte_unit("MB", lang))
    } else if b >= KIB {
        format!("{} {}", fmt_num(b / KIB, 0, lang), byte_unit("KB", lang))
    } else {
        format!("{} {}", bytes, byte_unit("B", lang))
    }
}

fn fmt_bytes_pair(used: u64, total: u64, lang: Lang) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    const MIB: f64 = (1u64 << 20) as f64;
    if total >= (1u64 << 30) {
        let u = used as f64 / GIB;
        let t = total as f64 / GIB;
        let t_dec = if t >= 100.0 { 0 } else { 1 };
        format!(
            "{} / {} {}",
            fmt_num(u, 1, lang),
            fmt_num_trim(t, t_dec, lang),
            byte_unit("GB", lang)
        )
    } else if total >= (1u64 << 20) {
        format!(
            "{} / {} {}",
            fmt_num(used as f64 / MIB, 0, lang),
            fmt_num(total as f64 / MIB, 0, lang),
            byte_unit("MB", lang)
        )
    } else {
        format!("{} / {}", fmt_bytes(used, lang), fmt_bytes(total, lang))
    }
}

fn fmt_rate(bytes_per_sec: f64, lang: Lang, trim_zero: bool) -> String {
    let bps = sanitize_f64(bytes_per_sec).max(0.0);
    let num = |v: f64, dec: usize| {
        if trim_zero {
            fmt_num_trim(v, dec, lang)
        } else {
            fmt_num(v, dec, lang)
        }
    };
    if bps >= 1_000_000_000.0 {
        format!("{} {}", num(bps / 1e9, 1), byte_unit("GB/s", lang))
    } else if bps >= 1_000_000.0 {
        let mb = bps / 1e6;
        let dec = if mb >= 100.0 { 0 } else { 1 };
        format!("{} {}", num(mb, dec), byte_unit("MB/s", lang))
    } else if bps >= 10_000.0 {
        format!("{} {}", fmt_num(bps / 1e3, 0, lang), byte_unit("KB/s", lang))
    } else if bps >= 100.0 {
        format!("{} {}", num(bps / 1e3, 1), byte_unit("KB/s", lang))
    } else {
        format!("0 {}", byte_unit("KB/s", lang))
    }
}

fn fmt_link_speed(bps: u64, lang: Lang) -> String {
    let fr = lang == Lang::Fr;
    let b = bps as f64;
    if b >= 1_000_000_000.0 {
        let g = b / 1e9;
        format!(
            "{} {}",
            fmt_num_trim(g, 1, lang),
            if fr { "Gbit/s" } else { "Gbps" }
        )
    } else if b >= 1_000_000.0 {
        let m = b / 1e6;
        format!(
            "{} {}",
            fmt_num_trim(m, 0, lang),
            if fr { "Mbit/s" } else { "Mbps" }
        )
    } else if b >= 1_000.0 {
        format!(
            "{} {}",
            fmt_num(b / 1e3, 0, lang),
            if fr { "Kbit/s" } else { "Kbps" }
        )
    } else {
        format!("{} {}", bps, if fr { "bit/s" } else { "bps" })
    }
}

fn fmt_age(age_secs: usize, lang: Lang) -> String {
    if age_secs == 0 {
        tr(lang, "Maintenant", "Now").to_string()
    } else {
        format!("-{age_secs} s")
    }
}

fn short_gpu_label(card: &GpuCard, index: usize) -> String {
    let trimmed = card.name.trim();
    if trimmed.is_empty() {
        return format!("GPU {}", index + 1);
    }
    let prefixes = [
        "NVIDIA GeForce ",
        "NVIDIA ",
        "AMD Radeon(TM) ",
        "AMD Radeon ",
        "AMD ",
        "Intel(R) ",
        "Intel ",
    ];
    for p in prefixes {
        if let Some(rest) = trimmed.strip_prefix(p)
            && !rest.trim().is_empty()
        {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn tr<'a>(lang: Lang, fr: &'a str, en: &'a str) -> &'a str {
    if lang == Lang::Fr { fr } else { en }
}

// ---------------------------------------------------------------------------
// Direct2D / DirectWrite helpers
// ---------------------------------------------------------------------------

struct Formats {
    tab_active: IDWriteTextFormat,
    tab_idle: IDWriteTextFormat,
    header: IDWriteTextFormat,
    hero: IDWriteTextFormat,
    hero_sub: IDWriteTextFormat,
    label: IDWriteTextFormat,
    section: IDWriteTextFormat,
    row: IDWriteTextFormat,
    row_value: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    pill: IDWriteTextFormat,
    boot_value: IDWriteTextFormat,
    icon_header: IDWriteTextFormat,
    icon_small: IDWriteTextFormat,
    tabular: IDWriteTypography,
}

impl Formats {
    fn new(gfx: &Gfx, config: &Config) -> Result<Self> {
        let font = &config.theme.font;
        let icon = &config.theme.icon_font;
        let tabular = unsafe {
            let t = gfx.dwrite.CreateTypography()?;
            t.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            t
        };
        Ok(Self {
            tab_active: gfx.text_format(font, 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            tab_idle: gfx.text_format(font, 11.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            header: gfx.text_format(font, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            hero: gfx.text_format(font, 21.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            hero_sub: gfx.text_format(font, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            label: gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            section: gfx.text_format(font, 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            row: gfx.text_format(font, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            row_value: gfx.text_format(font, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            caption: gfx.text_format(font, 10.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            pill: gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            boot_value: gfx.text_format(font, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            icon_header: gfx.text_format(icon, 15.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_small: gfx.text_format(icon, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            tabular,
        })
    }

    fn text(
        &self,
        gfx: &Gfx,
        text: &str,
        format: &IDWriteTextFormat,
        height: f32,
        tabular: bool,
    ) -> Result<TextBlock> {
        unsafe {
            let wide = gfx::wide(text);
            let layout = gfx.dwrite.CreateTextLayout(&wide, format, 10_000.0, height)?;
            if tabular && !wide.is_empty() {
                layout.SetTypography(
                    &self.tabular,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                )?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.ceil(),
            })
        }
    }

    fn trimmed(
        &self,
        gfx: &Gfx,
        text: &str,
        format: &IDWriteTextFormat,
        max_w: f32,
        height: f32,
        tabular: bool,
    ) -> Result<TextBlock> {
        unsafe {
            let wide = gfx::wide(text);
            let layout = gfx
                .dwrite
                .CreateTextLayout(&wide, format, max_w.max(1.0), height)?;
            let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            layout.SetTrimming(&trimming, &sign)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if tabular && !wide.is_empty() {
                layout.SetTypography(
                    &self.tabular,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                )?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.min(max_w),
            })
        }
    }

    fn wrapped_centered(
        &self,
        gfx: &Gfx,
        text: &str,
        format: &IDWriteTextFormat,
        max_w: f32,
        height: f32,
    ) -> Result<TextBlock> {
        unsafe {
            let wide = gfx::wide(text);
            let layout = gfx
                .dwrite
                .CreateTextLayout(&wide, format, max_w.max(1.0), height)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.min(max_w),
            })
        }
    }
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    gfx::rect(r.0, r.1, r.2, r.3)
}

fn draw_module_card(ctx: &ID2D1DeviceContext, r: Rect) -> Result<()> {
    gfx::fill_rounded(ctx, d2d_rect(r), MODULE_R, MODULE_BG)?;
    gfx::stroke_rounded(
        ctx,
        gfx::rect(r.0 + 0.5, r.1 + 0.5, r.2 - 1.0, r.3 - 1.0),
        MODULE_R - 0.5,
        1.0,
        MODULE_BORDER,
    )
}

fn draw_line(
    ctx: &ID2D1DeviceContext,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    width: f32,
    color: Color,
) -> Result<()> {
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(color), None)?;
        ctx.DrawLine(v2(x1, y1), v2(x2, y2), &brush, width, None);
    }
    Ok(())
}

fn draw_dot(ctx: &ID2D1DeviceContext, cx: f32, cy: f32, r: f32, color: Color) -> Result<()> {
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(color), None)?;
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: v2(cx, cy),
                radiusX: r,
                radiusY: r,
            },
            &brush,
        );
    }
    Ok(())
}

fn draw_area_series(
    ctx: &ID2D1DeviceContext,
    points: &[(f32, f32)],
    plot: Rect,
    accent: Color,
    fill_top_alpha: f32,
) -> Result<()> {
    if points.is_empty() {
        return Ok(());
    }
    if points.len() == 1 {
        return draw_dot(ctx, points[0].0, points[0].1, 2.2, accent);
    }
    let baseline = plot.1 + plot.3;
    unsafe {
        let factory = ctx.GetFactory()?;

        // Area gradient fill bounded by the baseline.
        let fill_geo = factory.CreatePathGeometry()?;
        let sink = fill_geo.Open()?;
        sink.BeginFigure(v2(points[0].0, baseline), D2D1_FIGURE_BEGIN_FILLED);
        for &(x, y) in points {
            sink.AddLine(v2(x, y));
        }
        sink.AddLine(v2(points[points.len() - 1].0, baseline));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;

        let rt: &ID2D1RenderTarget = ctx;
        let stops = rt.CreateGradientStopCollection(
            &[
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: gfx::d2d_color(accent.with_alpha(fill_top_alpha)),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.7,
                    color: gfx::d2d_color(accent.with_alpha(fill_top_alpha * 0.25)),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: gfx::d2d_color(accent.with_alpha(0.01)),
                },
            ],
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        let grad = ctx.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: v2(0.0, plot.1),
                endPoint: v2(0.0, baseline),
            },
            None,
            &stops,
        )?;
        ctx.FillGeometry(&fill_geo, &grad, None);

        // Crisp 1.75 DIP curve stroke.
        let line_geo = factory.CreatePathGeometry()?;
        let sink = line_geo.Open()?;
        sink.BeginFigure(v2(points[0].0, points[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
        for &(x, y) in &points[1..] {
            sink.AddLine(v2(x, y));
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;

        let stroke_style = factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            },
            None,
        )?;
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(accent), None)?;
        ctx.DrawGeometry(&line_geo, &brush, 1.75, &stroke_style);
    }
    Ok(())
}

fn draw_chart_grid(ctx: &ID2D1DeviceContext, plot: Rect) -> Result<()> {
    for step in [0.25_f32, 0.5, 0.75] {
        let y = (plot.1 + plot.3 * step).round() + 0.5;
        draw_line(ctx, plot.0, y, plot.0 + plot.2, y, 1.0, GRID_LINE)?;
    }
    let base_y = (plot.1 + plot.3).round() - 0.5;
    draw_line(ctx, plot.0, base_y, plot.0 + plot.2, base_y, 1.0, BASELINE)
}

fn draw_scrub_pill(
    ctx: &ID2D1DeviceContext,
    plot: Rect,
    anchor_x: f32,
    parts: &[(&TextBlock, Color)],
) -> Result<()> {
    let pad_x = 7.0;
    let pill_h = 18.0;
    let content_w: f32 = parts.iter().map(|(b, _)| b.width).sum();
    let pill_w = (content_w + 2.0 * pad_x).min(plot.2 - 2.0);
    let max_x = (plot.0 + plot.2 - pill_w - 1.0).max(plot.0 + 1.0);
    // Offset to the right of the vertical scrub line when room permits; flip left near the end.
    let x = if anchor_x + 8.0 + pill_w <= plot.0 + plot.2 - 1.0 {
        anchor_x + 8.0
    } else {
        (anchor_x - 8.0 - pill_w).clamp(plot.0 + 1.0, max_x)
    };
    let y = plot.1 + 2.0;
    let pill = gfx::rect(x, y, pill_w, pill_h);
    gfx::fill_rounded(ctx, pill, 6.0, CALLOUT_BG)?;
    gfx::stroke_rounded(
        ctx,
        gfx::rect(x + 0.5, y + 0.5, pill_w - 1.0, pill_h - 1.0),
        5.5,
        1.0,
        CALLOUT_BORDER,
    )?;
    let mut cursor = x + pad_x;
    for &(block, color) in parts {
        gfx::draw_text(ctx, block, cursor, y, color)?;
        cursor += block.width;
    }
    Ok(())
}

fn rounded_clip(gfx: &Gfx, visual: &Visual, radius: f32) -> Result<CompositionRoundedRectangleGeometry> {
    let c = &gfx.compositor;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetCornerRadius(v2(radius, radius))?;
    gfx.bind(&geometry.cast()?, "Size", "frame.Size", visual)?;
    visual.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
    Ok(geometry)
}

fn span(ms: i64) -> windows::Foundation::TimeSpan {
    Motion::Panels.span(ms)
}

// ---------------------------------------------------------------------------
// HardwarePanel
// ---------------------------------------------------------------------------

pub struct HardwarePanel {
    pub hwnd: HWND,
    lang: Lang,
    text: Color,
    s: f32,
    anchor_y: i32,
    work: RECT,
    window_at: (i32, i32),
    kind: Kind,
    gpu_index: usize,
    layout: Layout,
    hovered: Option<Hit>,
    hover_pill_target: Option<Rect>,
    scrub_index: Option<usize>,
    pointer: Option<(i32, i32)>,
    tracking: bool,
    focus: Focus,
    kb_focus_visible: bool,
    root: ContainerVisual,
    glass: Glass,
    content_box: ContainerVisual,
    tab_pill: SpriteVisual,
    hover_pill: SpriteVisual,
    hover_clip: CompositionRoundedRectangleGeometry,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    formats: Formats,
    _target: DesktopWindowTarget,
}

impl HardwarePanel {
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        lang: Lang,
        anchor: POINT,
        kind: Kind,
        data: &Data,
    ) -> Result<Self> {
        let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        let s = dx.max(96) as f32 / 96.0;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let work = if info.rcWork.right > info.rcWork.left && info.rcWork.bottom > info.rcWork.top {
            info.rcWork
        } else {
            info.rcMonitor
        };

        let layout = compute_layout(kind, data, 0);
        let (window, _panel_x, _panel_y) = place_window(anchor, work, layout.height, s);
        let raw_window_left = window.left;
        #[cfg(debug_assertions)]
        let window = if crate::win::OUT_OF_SIGHT.load(std::sync::atomic::Ordering::Relaxed) {
            RECT {
                left: window.left + 12_000,
                right: window.right + 12_000,
                ..window
            }
        } else {
            window
        };

        let hwnd = crate::win::create_surface_window(class, "Taskless Hardware", window)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let px = |v: f32| (v * s).round();
        let (pw, ph, m) = (px(W), px(layout.height), px(SHADOW));
        let r = RADIUS * s;
        let highlight = config.theme.glass_highlight;
        let text = config.theme.text;

        let glass = Glass::new(gfx, r, TILE_TINT, highlight, Edge::None)?;
        glass.edge_light(gfx, r, s, highlight)?;
        glass.set_bounds(m, m, pw, ph)?;
        let shadow = glass.shadow(gfx, r, m, s, true)?;
        root.Children()?.InsertAtTop(&shadow)?;
        root.Children()?.InsertAtTop(&glass.frame)?;

        // Clipped foreground container aligned with the glass panel.
        let content_box = c.CreateContainerVisual()?;
        content_box.SetOffset(v3(m, m))?;
        content_box.SetSize(v2(pw, ph))?;
        rounded_clip(gfx, &content_box.cast()?, r)?;
        root.Children()?.InsertAtTop(&content_box)?;

        // Recessed segmented tab track behind the gliding active pill.
        let track_r = layout.tab_track;
        let tab_track = c.CreateSpriteVisual()?;
        tab_track.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(
            255, 255, 255, 16,
        )))?)?;
        tab_track.SetOffset(v3(px(track_r.0), px(track_r.1)))?;
        tab_track.SetSize(v2(px(track_r.2), px(track_r.3)))?;
        rounded_clip(gfx, &tab_track.cast()?, 9.0 * s)?;
        content_box.Children()?.InsertAtTop(&tab_track)?;

        // Compositor-driven hover highlight for inactive tabs, GPU pills, and footer button.
        let hover_pill = c.CreateSpriteVisual()?;
        hover_pill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(
            text.with_alpha(0.11),
        ))?)?;
        let hover_clip = rounded_clip(gfx, &hover_pill.cast()?, 7.0 * s)?;
        hover_pill.SetOpacity(0.0)?;
        gfx.implicit(
            &hover_pill.cast()?,
            &["Offset", "Size", "Opacity"],
            Motion::Panels.ms(HOVER_MS),
        )?;
        content_box.Children()?.InsertAtTop(&hover_pill)?;

        // Active segmented tab pill with a subtle rim that glides with it on the compositor.
        let active_tab = layout.tab_rect(kind);
        let tab_pill = c.CreateSpriteVisual()?;
        tab_pill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(
            255, 255, 255, 40,
        )))?)?;
        tab_pill.SetOffset(v3(px(active_tab.0), px(active_tab.1)))?;
        tab_pill.SetSize(v2(px(active_tab.2), px(active_tab.3)))?;
        rounded_clip(gfx, &tab_pill.cast()?, 7.0 * s)?;
        let tab_rim = c.CreateShapeVisual()?;
        tab_rim.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        let tab_rim_geo = c.CreateRoundedRectangleGeometry()?;
        tab_rim_geo.SetCornerRadius(v2((7.0 * s - 0.5).max(0.0), (7.0 * s - 0.5).max(0.0)))?;
        tab_rim_geo.SetOffset(v2(0.5, 0.5))?;
        gfx.bind(
            &tab_rim_geo.cast()?,
            "Size",
            "frame.Size - Vector2(1, 1)",
            &tab_pill.cast()?,
        )?;
        let tab_rim_shape = c.CreateSpriteShapeWithGeometry(&tab_rim_geo)?;
        tab_rim_shape.SetStrokeBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(
            255, 255, 255, 46,
        )))?)?;
        tab_rim_shape.SetStrokeThickness(1.0)?;
        tab_rim.Shapes()?.Append(&tab_rim_shape)?;
        tab_pill.Children()?.InsertAtTop(&tab_rim)?;
        gfx.implicit(
            &tab_pill.cast()?,
            &["Offset", "Size"],
            Motion::Panels.ms(TAB_GLIDE_MS),
        )?;
        content_box.Children()?.InsertAtTop(&tab_pill)?;

        let surface = gfx.surface(pw, ph)?;
        let content = gfx.sprite(&surface)?;
        content_box.Children()?.InsertAtTop(&content)?;

        let formats = Formats::new(gfx, config)?;

        let this = Self {
            hwnd,
            lang,
            text,
            s,
            anchor_y: anchor.y,
            work,
            window_at: (window.left, window.top),
            kind,
            gpu_index: 0,
            layout,
            hovered: None,
            hover_pill_target: None,
            scrub_index: None,
            pointer: None,
            tracking: false,
            focus: Focus::Tab,
            kb_focus_visible: false,
            root: root.clone(),
            glass,
            content_box,
            tab_pill,
            hover_pill,
            hover_clip,
            content,
            surface,
            formats,
            _target: target,
        };
        this.redraw(gfx, data)?;

        // Smooth open entrance: slide down + scale from 0.94 + fade, anchored beneath the bar stat.
        let pivot_x = ((anchor.x - raw_window_left) as f32).clamp(m, m + pw);
        root.SetCenterPoint(Vector3 {
            X: pivot_x,
            Y: m,
            Z: 0.0,
        })?;
        root.SetOpacity(0.0)?;
        root.SetScale(Vector3 {
            X: 0.94,
            Y: 0.94,
            Z: 1.0,
        })?;
        root.SetOffset(v3(0.0, -8.0 * s))?;
        let ease = gfx.ease()?;

        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(span(OPEN_MS * 2 / 3))?;
        root.StartAnimation(h!("Opacity"), &fade)?;

        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3 {
                X: 1.0,
                Y: 1.0,
                Z: 1.0,
            },
            &ease,
        )?;
        grow.SetDuration(span(OPEN_MS))?;
        root.StartAnimation(h!("Scale"), &grow)?;

        let slide = c.CreateVector3KeyFrameAnimation()?;
        slide.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, 0.0), &ease)?;
        slide.SetDuration(span(OPEN_MS))?;
        root.StartAnimation(h!("Offset"), &slide)?;

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(this)
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn update(&mut self, gfx: &Gfx, data: &Data) -> Result<()> {
        if !data.gpu.cards.is_empty() {
            self.gpu_index = self.gpu_index.min(data.gpu.cards.len() - 1);
        } else {
            self.gpu_index = 0;
        }
        self.relayout_if_needed(gfx, data)?;
        if let Some(idx) = self.scrub_index {
            let len = self.layout.history_len(data, self.gpu_index);
            if len == 0 {
                self.scrub_index = None;
            } else if idx >= len {
                self.scrub_index = Some(len - 1);
            }
        }
        if let Some((x_px, y_px)) = self.pointer {
            let (x, y) = self.to_dips(x_px, y_px);
            let hit = self.layout.hit_test(x, y);
            self.set_hovered(hit)?;
            self.scrub_index = self.layout.scrub_at(x, y, data, self.gpu_index);
        }
        self.redraw(gfx, data)
    }

    pub fn switch_kind(&mut self, gfx: &Gfx, kind: Kind, data: &Data) -> Result<()> {
        if self.kind == kind {
            return Ok(());
        }
        self.kind = kind;
        self.scrub_index = None;
        if !matches!(self.focus, Focus::Footer) {
            self.focus = Focus::Tab;
        }
        let target = self.layout.tab_rect(kind);
        self.tab_pill
            .SetOffset(v3(self.px(target.0), self.px(target.1)))?;
        self.tab_pill
            .SetSize(v2(self.px(target.2), self.px(target.3)))?;

        self.relayout_if_needed(gfx, data)?;
        self.redraw(gfx, data)?;
        if let Some((x_px, y_px)) = self.pointer {
            let (x, y) = self.to_dips(x_px, y_px);
            let hit = self.layout.hit_test(x, y);
            self.set_hovered(hit)?;
        }
        self.play_switch_fade(gfx)
    }

    pub fn on_mouse_move(
        &mut self,
        gfx: &Gfx,
        x_px: i32,
        y_px: i32,
        data: &Data,
    ) -> Result<()> {
        if !self.tracking {
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            self.tracking = true;
        }
        self.pointer = Some((x_px, y_px));
        let (x, y) = self.to_dips(x_px, y_px);

        let mut needs_redraw = false;
        if self.kb_focus_visible {
            self.kb_focus_visible = false;
            needs_redraw = true;
        }

        let hit = self.layout.hit_test(x, y);
        self.set_hovered(hit)?;

        let new_scrub = self.layout.scrub_at(x, y, data, self.gpu_index);
        if new_scrub != self.scrub_index {
            self.scrub_index = new_scrub;
            needs_redraw = true;
        }
        if needs_redraw {
            self.redraw(gfx, data)?;
        }
        Ok(())
    }

    pub fn on_mouse_leave(&mut self, gfx: &Gfx, data: &Data) -> Result<()> {
        self.tracking = false;
        self.pointer = None;
        self.set_hovered(None)?;
        if self.scrub_index.take().is_some() {
            self.redraw(gfx, data)?;
        }
        Ok(())
    }

    pub fn on_click(
        &mut self,
        gfx: &Gfx,
        x_px: i32,
        y_px: i32,
        data: &Data,
    ) -> Result<Action> {
        let (x, y) = self.to_dips(x_px, y_px);
        match self.layout.hit_test(x, y) {
            Some(Hit::Tab(target)) => {
                if target != self.kind {
                    self.switch_kind(gfx, target, data)?;
                    Ok(Action::Switched(target))
                } else {
                    Ok(Action::None)
                }
            }
            Some(Hit::GpuCard(idx)) => {
                if idx < data.gpu.cards.len() && idx != self.gpu_index {
                    self.gpu_index = idx;
                    self.scrub_index = None;
                    self.relayout_if_needed(gfx, data)?;
                    self.redraw(gfx, data)?;
                    self.set_hovered(self.layout.hit_test(x, y))?;
                }
                Ok(Action::None)
            }
            Some(Hit::Footer) => Ok(Action::OpenTaskManager),
            Some(Hit::Chart) | None => Ok(Action::None),
        }
    }

    pub fn on_key(&mut self, gfx: &Gfx, vk: VIRTUAL_KEY, data: &Data) -> Result<Action> {
        match vk {
            VK_ESCAPE => Ok(Action::Close),
            VK_LEFT => {
                let next = self.kind.step(-1);
                self.kb_focus_visible = true;
                self.focus = Focus::Tab;
                self.switch_kind(gfx, next, data)?;
                Ok(Action::Switched(next))
            }
            VK_RIGHT => {
                let next = self.kind.step(1);
                self.kb_focus_visible = true;
                self.focus = Focus::Tab;
                self.switch_kind(gfx, next, data)?;
                Ok(Action::Switched(next))
            }
            VK_TAB => {
                let stops = self.focus_stops(data);
                let next = if !self.kb_focus_visible {
                    stops[0]
                } else {
                    let pos = stops.iter().position(|&f| f == self.focus).unwrap_or(0);
                    stops[(pos + 1) % stops.len()]
                };
                self.kb_focus_visible = true;
                self.focus = next;
                self.redraw(gfx, data)?;
                Ok(Action::None)
            }
            VK_RETURN | VK_SPACE => {
                if !self.kb_focus_visible {
                    return Ok(Action::None);
                }
                match self.focus {
                    Focus::Footer => Ok(Action::OpenTaskManager),
                    Focus::GpuCard(idx) => {
                        if idx < data.gpu.cards.len() && idx != self.gpu_index {
                            self.gpu_index = idx;
                            self.scrub_index = None;
                            self.relayout_if_needed(gfx, data)?;
                            self.redraw(gfx, data)?;
                        }
                        Ok(Action::None)
                    }
                    Focus::Tab => Ok(Action::None),
                }
            }
            _ => Ok(Action::None),
        }
    }

    pub fn close(&mut self, gfx: &Gfx) -> Result<()> {
        unsafe {
            let _ = EnableWindow(self.hwnd, false);
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;

        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Opacity"), &fade)?;

        let shrink = c.CreateVector3KeyFrameAnimation()?;
        shrink.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3 {
                X: 0.94,
                Y: 0.94,
                Z: 1.0,
            },
            &ease,
        )?;
        shrink.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Scale"), &shrink)?;

        let rise = c.CreateVector3KeyFrameAnimation()?;
        rise.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, -6.0 * self.s), &ease)?;
        rise.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Offset"), &rise)
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }

    /// A panel point (DIPs) in window pixels.
    #[cfg(debug_assertions)]
    pub fn window_point(&self, (x, y): (f32, f32)) -> (i32, i32) {
        let m = self.px(SHADOW);
        ((x * self.s + m).round() as i32, (y * self.s + m).round() as i32)
    }

    // -----------------------------------------------------------------------
    // Internal layout, compositor, and Direct2D rendering
    // -----------------------------------------------------------------------

    fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    fn to_dips(&self, x_px: i32, y_px: i32) -> (f32, f32) {
        let m = self.px(SHADOW);
        ((x_px as f32 - m) / self.s, (y_px as f32 - m) / self.s)
    }

    fn focus_stops(&self, data: &Data) -> Vec<Focus> {
        let mut stops = vec![Focus::Tab];
        if self.kind == Kind::Gpu && data.gpu.cards.len() > 1 {
            for i in 0..data.gpu.cards.len() {
                stops.push(Focus::GpuCard(i));
            }
        }
        stops.push(Focus::Footer);
        stops
    }

    fn relayout_if_needed(&mut self, gfx: &Gfx, data: &Data) -> Result<()> {
        let next = compute_layout(self.kind, data, self.gpu_index);
        let height_changed = (next.height - self.layout.height).abs() >= 0.5;
        self.layout = next;
        if !height_changed {
            return Ok(());
        }

        let (pw, ph, m) = (self.px(W), self.px(self.layout.height), self.px(SHADOW));
        let edge = (8.0 * self.s).round() as i32;
        let gap = (GAP * self.s).round() as i32;
        let max_y = (self.work.bottom - ph as i32 - edge).max(self.work.top + edge);
        let y = (self.anchor_y + gap).clamp(self.work.top + edge, max_y);
        self.window_at.1 = y - m as i32;

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                self.window_at.0,
                self.window_at.1,
                (pw + 2.0 * m) as i32,
                (ph + 2.0 * m) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        self.glass.frame.SetSize(v2(pw, ph))?;
        self.content_box.SetSize(v2(pw, ph))?;
        self.surface = gfx.surface(pw, ph)?;
        let brush = gfx
            .compositor
            .CreateSurfaceBrushWithSurface(&self.surface)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(v2(pw, ph))?;
        Ok(())
    }

    fn set_hovered(&mut self, hit: Option<Hit>) -> Result<()> {
        self.hovered = hit;
        // Keep the active tab and active GPU card crisp without stacking a hover pill under them.
        let pill_target = match hit {
            Some(Hit::Tab(k)) if k != self.kind => Some((self.layout.tab_rect(k), 7.0)),
            Some(Hit::GpuCard(i)) if i != self.gpu_index => {
                self.layout.gpu_pills.get(i).copied().map(|r| (r, 7.0))
            }
            Some(Hit::Footer) => Some((self.layout.footer, 9.0)),
            _ => None,
        };
        let next_rect = pill_target.map(|(r, _)| r);
        if next_rect == self.hover_pill_target {
            return Ok(());
        }
        let was_visible = self.hover_pill_target.is_some();
        self.hover_pill_target = next_rect;

        match pill_target {
            Some((r, radius)) => {
                let offset = v3(self.px(r.0), self.px(r.1));
                let size = v2(self.px(r.2), self.px(r.3));
                self.hover_clip
                    .SetCornerRadius(v2(radius * self.s, radius * self.s))?;
                if !was_visible {
                    let implicit = self.hover_pill.ImplicitAnimations()?;
                    self.hover_pill.SetImplicitAnimations(None)?;
                    self.hover_pill.SetOffset(offset)?;
                    self.hover_pill.SetSize(size)?;
                    self.hover_pill.SetImplicitAnimations(&implicit)?;
                } else {
                    self.hover_pill.SetOffset(offset)?;
                    self.hover_pill.SetSize(size)?;
                }
                self.hover_pill.SetOpacity(1.0)
            }
            None => self.hover_pill.SetOpacity(0.0),
        }
    }

    fn play_switch_fade(&self, gfx: &Gfx) -> Result<()> {
        let fade = gfx.compositor.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, 0.45)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &gfx.ease()?)?;
        fade.SetDuration(span(SWITCH_FADE_MS))?;
        self.content.StartAnimation(h!("Opacity"), &fade)
    }

    fn redraw(&self, gfx: &Gfx, data: &Data) -> Result<()> {
        let s = self.s;
        let lang = self.lang;
        let text = self.text;
        let sec = text.with_alpha(0.78);
        let muted = text.with_alpha(0.68);
        let layout = &self.layout;
        let f = &self.formats;

        // Pre-build tab and footer text layouts before BeginDraw.
        let tab_blocks: Vec<(Rect, TextBlock, bool)> = layout
            .tabs
            .iter()
            .map(|&(k, r)| {
                let active = k == self.kind;
                let fmt = if active { &f.tab_active } else { &f.tab_idle };
                Ok((r, f.text(gfx, k.tab_label(lang), fmt, r.3, false)?, active))
            })
            .collect::<Result<_>>()?;

        let footer_icon = f.text(gfx, ICON_TASKMGR, &f.icon_small, FOOTER_H, false)?;
        let footer_text = f.text(
            gfx,
            tr(
                lang,
                "Ouvrir le Gestionnaire des tâches",
                "Open Task Manager",
            ),
            &f.section,
            FOOTER_H,
            false,
        )?;

        gfx.draw(&self.surface, s, |ctx| {
            // Segmented tab track hairline border & labels.
            gfx::stroke_rounded(
                ctx,
                gfx::rect(
                    layout.tab_track.0 + 0.5,
                    layout.tab_track.1 + 0.5,
                    layout.tab_track.2 - 1.0,
                    layout.tab_track.3 - 1.0,
                ),
                8.5,
                1.0,
                Color::rgba(255, 255, 255, 16),
            )?;
            for (r, block, active) in &tab_blocks {
                let x = r.0 + (r.2 - block.width) / 2.0;
                gfx::draw_text(ctx, block, x, r.1, if *active { text } else { muted })?;
            }

            // Tab-specific content.
            match self.kind {
                Kind::Cpu => self.draw_cpu(gfx, ctx, data, text, sec, muted)?,
                Kind::Gpu => self.draw_gpu(gfx, ctx, data, text, sec, muted)?,
                Kind::Memory => self.draw_memory(gfx, ctx, data, text, sec, muted)?,
                Kind::Network => self.draw_network(gfx, ctx, data, text, sec, muted)?,
            }

            // Footer button.
            let fr = layout.footer;
            gfx::fill_rounded(ctx, d2d_rect(fr), 9.0, Color::rgba(255, 255, 255, 12))?;
            gfx::stroke_rounded(
                ctx,
                gfx::rect(fr.0 + 0.5, fr.1 + 0.5, fr.2 - 1.0, fr.3 - 1.0),
                8.5,
                1.0,
                Color::rgba(255, 255, 255, 26),
            )?;
            let (icon_left, icon_w) = footer_icon.ink();
            let total_w = icon_w + 7.0 + footer_text.width;
            let start_x = fr.0 + (fr.2 - total_w) / 2.0;
            gfx::draw_text(ctx, &footer_icon, start_x - icon_left, fr.1, sec)?;
            gfx::draw_text(ctx, &footer_text, start_x + icon_w + 7.0, fr.1, text)?;

            // High-contrast keyboard focus ring when navigating via keyboard.
            if self.kb_focus_visible
                && let Some((focus_r, radius)) = layout.focus_rect(self.focus, self.kind)
            {
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(
                        focus_r.0 - 1.0,
                        focus_r.1 - 1.0,
                        focus_r.2 + 2.0,
                        focus_r.3 + 2.0,
                    ),
                    radius + 1.0,
                    1.5,
                    Color::rgba(255, 255, 255, 220),
                )?;
            }

            Ok(())
        })
    }

    fn draw_header_metric(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        glyph: &str,
        glyph_color: Color,
        title: &str,
        right_value: Option<&str>,
    ) -> Result<()> {
        let text = self.text;
        let h = self.layout.header;
        let f = &self.formats;
        let icon = f.text(gfx, glyph, &f.icon_header, h.3, false)?;
        let (icon_left, icon_w) = icon.ink();
        gfx::draw_text(ctx, &icon, h.0 - icon_left, h.1, glyph_color)?;

        let right_w = if let Some(val) = right_value {
            let block = f.text(gfx, val, &f.header, h.3, true)?;
            gfx::draw_text(ctx, &block, h.0 + h.2 - block.width, h.1, text)?;
            block.width + 10.0
        } else {
            0.0
        };

        let title_x = h.0 + icon_w.max(15.0) + 8.0;
        let title_max = (h.0 + h.2 - right_w - title_x).max(20.0);
        let title_block = f.trimmed(gfx, title, &f.header, title_max, h.3, false)?;
        gfx::draw_text(ctx, &title_block, title_x, h.1, text)
    }

    fn draw_single_chart(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        history: &[f32],
        accent: Color,
        text: Color,
        muted: Color,
    ) -> Result<()> {
        let (Some(card), Some(plot)) = (self.layout.chart_card, self.layout.chart_plot) else {
            return Ok(());
        };
        let f = &self.formats;
        let lang = self.lang;
        draw_module_card(ctx, card)?;
        draw_chart_grid(ctx, plot)?;

        let values: Vec<f64> = history.iter().map(|&v| sanitize_f32(v) as f64).collect();
        let slots = values.len().max(HISTORY_WINDOW);
        let pts = project_series(&values, 100.0, plot, slots);

        if pts.len() >= 2 {
            draw_area_series(ctx, &pts, plot, accent, 0.34)?;
        } else if pts.len() == 1 {
            draw_dot(ctx, pts[0].0, pts[0].1, 2.5, accent)?;
        } else {
            let msg = f.text(
                gfx,
                tr(lang, "Collecte en cours…", "Collecting history…"),
                &f.caption,
                16.0,
                false,
            )?;
            gfx::draw_text(
                ctx,
                &msg,
                plot.0 + (plot.2 - msg.width) / 2.0,
                plot.1 + (plot.3 - 16.0) / 2.0,
                muted,
            )?;
        }

        // Ceiling label hidden during active hover scrub so the callout never collides with it.
        if self.scrub_index.is_none() {
            let ceil = f.text(gfx, "100%", &f.caption, 13.0, true)?;
            gfx::draw_text(ctx, &ceil, plot.0 + plot.2 - ceil.width, plot.1, muted)?;
        }

        // Interactive vertical scrub line, anchor dot, and floating callout pill.
        if let Some(idx) = self.scrub_index
            && let Some(&raw) = history.get(idx)
            && let Some(&(px, py)) = pts.get(idx)
        {
            draw_line(
                ctx,
                px,
                plot.1,
                px,
                plot.1 + plot.3,
                1.0,
                Color::rgba(255, 255, 255, 145),
            )?;
            draw_dot(ctx, px, py, 4.0, Color::rgba(255, 255, 255, 245))?;
            draw_dot(ctx, px, py, 2.5, accent)?;

            let age = history.len().saturating_sub(1).saturating_sub(idx);
            let label = format!("{} · {}", fmt_percent_scrub(raw, lang), fmt_age(age, lang));
            let callout = f.text(gfx, &label, &f.caption, 18.0, true)?;
            draw_scrub_pill(ctx, plot, px, &[(&callout, text)])?;
        }

        // X-axis labels.
        let left_ax = f.text(gfx, "-60 s", &f.caption, CHART_AXIS_H, true)?;
        let right_ax = f.text(
            gfx,
            tr(lang, "Maintenant", "Now"),
            &f.caption,
            CHART_AXIS_H,
            false,
        )?;
        gfx::draw_text(ctx, &left_ax, plot.0, self.layout.chart_axis_y, muted)?;
        gfx::draw_text(
            ctx,
            &right_ax,
            plot.0 + plot.2 - right_ax.width,
            self.layout.chart_axis_y,
            muted,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_process_list(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        title: &str,
        empty_msg: &str,
        rows: &[ProcessRow],
        bar_color: Color,
        text: Color,
        sec: Color,
        muted: Color,
    ) -> Result<()> {
        let Some(title_y) = self.layout.processes_title_y else {
            return Ok(());
        };
        let f = &self.formats;
        let heading = f.text(gfx, title, &f.section, PROC_TITLE_H, false)?;
        gfx::draw_text(ctx, &heading, PX, title_y, sec)?;

        if rows.is_empty() {
            if let Some(&r) = self.layout.process_rows.first() {
                let empty = f.trimmed(gfx, empty_msg, &f.row, r.2, r.3, false)?;
                gfx::draw_text(ctx, &empty, r.0, r.1, muted)?;
            }
            return Ok(());
        }

        for (row, &r) in rows.iter().take(MAX_PROCESSES).zip(&self.layout.process_rows) {
            let share = sanitize_f32(row.share).clamp(0.0, 1.0);
            if share > 0.005 {
                let bw = (r.2 * share).max(6.0).min(r.2);
                gfx::fill_rounded(ctx, gfx::rect(r.0, r.1, bw, r.3), 6.0, bar_color)?;
            } else {
                gfx::fill_rounded(ctx, d2d_rect(r), 6.0, Color::rgba(255, 255, 255, 7))?;
            }

            let val_block = f.text(gfx, &row.value_label, &f.row_value, r.3, true)?;
            let val_x = r.0 + r.2 - 8.0 - val_block.width;
            gfx::draw_text(ctx, &val_block, val_x, r.1, text)?;

            let name_x = r.0 + 8.0;
            let name_max = (val_x - 10.0 - name_x).max(20.0);
            let name_block = f.trimmed(gfx, &row.name, &f.row, name_max, r.3, false)?;
            gfx::draw_text(ctx, &name_block, name_x, r.1, text)?;
        }
        Ok(())
    }

    fn draw_detail_rows(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        items: &[(&str, String)],
        text: Color,
        sec: Color,
    ) -> Result<()> {
        let Some(card) = self.layout.details_card else {
            return Ok(());
        };
        if items.is_empty() {
            return Ok(());
        }
        draw_module_card(ctx, card)?;
        let f = &self.formats;
        for (i, ((label, value), &r)) in items.iter().zip(&self.layout.detail_rows).enumerate() {
            if i > 0 {
                let sep_y = r.1.round() + 0.5;
                draw_line(
                    ctx,
                    r.0,
                    sep_y,
                    r.0 + r.2,
                    sep_y,
                    1.0,
                    Color::rgba(255, 255, 255, 14),
                )?;
            }
            let val_block = f.text(gfx, value, &f.row_value, r.3, true)?;
            let val_x = r.0 + r.2 - val_block.width;
            gfx::draw_text(ctx, &val_block, val_x, r.1, text)?;

            let lbl_max = (val_x - 10.0 - r.0).max(20.0);
            let lbl_block = f.trimmed(gfx, label, &f.row, lbl_max, r.3, false)?;
            gfx::draw_text(ctx, &lbl_block, r.0, r.1, sec)?;
        }
        Ok(())
    }

    fn draw_cpu(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        data: &Data,
        text: Color,
        sec: Color,
        muted: Color,
    ) -> Result<()> {
        let lang = self.lang;
        let f = &self.formats;
        let cpu = &data.cpu;

        let name = if cpu.name.trim().is_empty() {
            tr(lang, "Processeur", "Processor")
        } else {
            cpu.name.trim()
        };
        let pct = fmt_percent(cpu.usage);
        self.draw_header_metric(gfx, ctx, ICON_CPU, CPU_BLUE, name, Some(&pct))?;

        // 2-col hero: Usage | Frequency (only when present).
        if let Some(hero) = self.layout.hero {
            let lbl_u = f.text(gfx, tr(lang, "Utilisation", "Usage"), &f.label, 14.0, false)?;
            let val_u = f.text(gfx, &pct, &f.hero, 28.0, true)?;
            gfx::draw_text(ctx, &lbl_u, hero.0, hero.1, muted)?;
            gfx::draw_text(ctx, &val_u, hero.0, hero.1 + 15.0, text)?;

            if let Some(freq) = cpu.frequency_mhz {
                let mid = hero.0 + hero.2 * 0.5;
                draw_line(
                    ctx,
                    mid,
                    hero.1 + 4.0,
                    mid,
                    hero.1 + hero.3 - 4.0,
                    1.0,
                    DIVIDER,
                )?;
                let rx = mid + 14.0;
                let lbl_f =
                    f.text(gfx, tr(lang, "Fréquence", "Frequency"), &f.label, 14.0, false)?;
                let val_f = f.text(gfx, &fmt_freq(freq, lang), &f.hero, 28.0, true)?;
                gfx::draw_text(ctx, &lbl_f, rx, hero.1, muted)?;
                gfx::draw_text(ctx, &val_f, rx, hero.1 + 15.0, text)?;
            }
        }

        self.draw_single_chart(gfx, ctx, &cpu.history, CPU_BLUE, text, muted)?;

        // Logical cores micro-bar chart (handles 1 to 64+ threads cleanly).
        if let (Some(card), Some(bars)) = (self.layout.cores_card, self.layout.cores_bars) {
            draw_module_card(ctx, card)?;
            let heading = f.text(
                gfx,
                tr(lang, "Cœurs logiques", "Logical cores"),
                &f.section,
                CORES_HDR_H,
                false,
            )?;
            let count = f.text(
                gfx,
                &cpu.per_core.len().to_string(),
                &f.caption,
                CORES_HDR_H,
                true,
            )?;
            gfx::draw_text(ctx, &heading, bars.0, card.1 + 8.0, sec)?;
            gfx::draw_text(ctx, &count, bars.0 + bars.2 - count.width, card.1 + 8.0, muted)?;

            let n = cpu.per_core.len();
            let rows = if n > 48 { 2 } else { 1 };
            let per_row = n.div_ceil(rows);
            let row_gap = 4.0;
            let row_h = (bars.3 - row_gap * (rows - 1) as f32) / rows as f32;
            let bar_gap = if per_row <= 12 {
                3.0
            } else if per_row <= 24 {
                2.0
            } else if per_row <= 40 {
                1.5
            } else {
                1.0
            };
            let bar_w = ((bars.2 - bar_gap * per_row.saturating_sub(1) as f32) / per_row as f32)
                .max(1.5);
            let br = (bar_w / 2.0).min(2.5);

            for (idx, &core_val) in cpu.per_core.iter().enumerate() {
                let r_i = idx / per_row;
                let c_i = idx % per_row;
                let bx = bars.0 + c_i as f32 * (bar_w + bar_gap);
                let by = bars.1 + r_i as f32 * (row_h + row_gap);
                gfx::fill_rounded(ctx, gfx::rect(bx, by, bar_w, row_h), br, TRACK_BG)?;

                let frac = (sanitize_f32(core_val) / 100.0).clamp(0.0, 1.0);
                if frac > 0.005 {
                    let fh = (row_h * frac).max(2.0).min(row_h);
                    let color = if frac >= 0.85 {
                        NET_RX_LIGHT
                    } else {
                        CPU_BLUE
                    };
                    gfx::fill_rounded(ctx, gfx::rect(bx, by + row_h - fh, bar_w, fh), br, color)?;
                }
            }
        }

        self.draw_process_list(
            gfx,
            ctx,
            tr(lang, "Processus principaux", "Top processes"),
            tr(lang, "Aucun processus actif", "No active processes"),
            &cpu.top_processes,
            CPU_BLUE.with_alpha(0.20),
            text,
            sec,
            muted,
        )
    }

    fn draw_gpu(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        data: &Data,
        text: Color,
        sec: Color,
        muted: Color,
    ) -> Result<()> {
        let lang = self.lang;
        let f = &self.formats;

        if data.gpu.cards.is_empty() {
            self.draw_header_metric(
                gfx,
                ctx,
                ICON_GPU,
                muted,
                tr(lang, "Processeur graphique", "Graphics"),
                None,
            )?;
            if let Some(card) = self.layout.unavailable_card {
                draw_module_card(ctx, card)?;
                let title = f.text(
                    gfx,
                    tr(lang, "Aucun GPU détecté", "No GPU detected"),
                    &f.section,
                    18.0,
                    false,
                )?;
                let sub = f.wrapped_centered(
                    gfx,
                    tr(
                        lang,
                        "Les compteurs graphiques ne sont pas disponibles.",
                        "Graphics counters are not available.",
                    ),
                    &f.row,
                    card.2 - 28.0,
                    40.0,
                )?;
                gfx::draw_text(
                    ctx,
                    &title,
                    card.0 + (card.2 - title.width) / 2.0,
                    card.1 + 20.0,
                    text,
                )?;
                gfx::draw_text(ctx, &sub, card.0 + 14.0, card.1 + 44.0, muted)?;
            }
            return Ok(());
        }

        let active_idx = self.gpu_index.min(data.gpu.cards.len() - 1);
        let card = &data.gpu.cards[active_idx];
        let name = if card.name.trim().is_empty() {
            "GPU"
        } else {
            card.name.trim()
        };
        let pct = fmt_percent(card.usage);
        self.draw_header_metric(gfx, ctx, ICON_GPU, GPU_GREEN, name, Some(&pct))?;

        // Compact multi-GPU card switcher pills.
        for (i, (c, &r)) in data.gpu.cards.iter().zip(&self.layout.gpu_pills).enumerate() {
            let active = i == active_idx;
            if active {
                gfx::fill_rounded(ctx, d2d_rect(r), 7.0, GPU_GREEN.with_alpha(0.22))?;
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(r.0 + 0.5, r.1 + 0.5, r.2 - 1.0, r.3 - 1.0),
                    6.5,
                    1.0,
                    GPU_GREEN.with_alpha(0.65),
                )?;
            } else {
                gfx::fill_rounded(ctx, d2d_rect(r), 7.0, Color::rgba(255, 255, 255, 12))?;
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(r.0 + 0.5, r.1 + 0.5, r.2 - 1.0, r.3 - 1.0),
                    6.5,
                    1.0,
                    MODULE_BORDER,
                )?;
            }
            let lbl = short_gpu_label(c, i);
            let block = f.trimmed(
                gfx,
                &lbl,
                if active { &f.pill } else { &f.label },
                r.2 - 12.0,
                r.3,
                false,
            )?;
            gfx::draw_text(
                ctx,
                &block,
                r.0 + (r.2 - block.width) / 2.0,
                r.1,
                if active { text } else { muted },
            )?;
        }

        // 2-col hero: Load | VRAM.
        if let Some(hero) = self.layout.hero {
            let lbl_l = f.text(gfx, tr(lang, "Charge", "Load"), &f.label, 14.0, false)?;
            let val_l = f.text(gfx, &pct, &f.hero, 28.0, true)?;
            gfx::draw_text(ctx, &lbl_l, hero.0, hero.1, muted)?;
            gfx::draw_text(ctx, &val_l, hero.0, hero.1 + 15.0, text)?;

            if card.vram_total_bytes > 0 || card.vram_used_bytes > 0 {
                let mid = hero.0 + hero.2 * 0.42;
                draw_line(
                    ctx,
                    mid,
                    hero.1 + 4.0,
                    mid,
                    hero.1 + hero.3 - 4.0,
                    1.0,
                    DIVIDER,
                )?;
                let rx = mid + 14.0;
                let lbl_v = f.text(gfx, "VRAM", &f.label, 14.0, false)?;
                gfx::draw_text(ctx, &lbl_v, rx, hero.1, muted)?;

                let used_s = fmt_bytes(card.vram_used_bytes, lang);
                let used_block = f.text(gfx, &used_s, &f.hero, 28.0, true)?;
                gfx::draw_text(ctx, &used_block, rx, hero.1 + 15.0, text)?;

                if card.vram_total_bytes > 0 {
                    let tot_s = format!(" / {}", fmt_bytes(card.vram_total_bytes, lang));
                    let avail_w = (hero.0 + hero.2 - (rx + used_block.width)).max(16.0);
                    let tot_block = f.trimmed(gfx, &tot_s, &f.hero_sub, avail_w, 20.0, true)?;
                    gfx::draw_text(ctx, &tot_block, rx + used_block.width, hero.1 + 22.0, muted)?;
                }
            }
        }

        // Thin VRAM progress bar.
        if let Some(bar) = self.layout.progress_bar
            && card.vram_total_bytes > 0
        {
            let r = bar.3 / 2.0;
            gfx::fill_rounded(ctx, d2d_rect(bar), r, TRACK_BG)?;
            let frac = (card.vram_used_bytes as f64 / card.vram_total_bytes as f64)
                .clamp(0.0, 1.0) as f32;
            if frac > 0.005 {
                let fw = (bar.2 * frac).max(bar.3).min(bar.2);
                gfx::fill_rounded(ctx, gfx::rect(bar.0, bar.1, fw, bar.3), r, GPU_GREEN)?;
            }
        }

        self.draw_single_chart(gfx, ctx, &card.history, GPU_GREEN, text, muted)?;

        // Only present sensors are rendered; absent sensors leave zero clutter.
        let mut sensors: Vec<(&str, String)> = Vec::with_capacity(4);
        if let Some(t) = card.temperature_c {
            sensors.push((tr(lang, "Température", "Temperature"), fmt_temp(t)));
        }
        if let Some(p) = card.power_w {
            sensors.push((tr(lang, "Consommation", "Power"), fmt_power(p, lang)));
        }
        if let Some(fan) = card.fan_percent {
            sensors.push((tr(lang, "Ventilateur", "Fan"), fmt_percent(fan)));
        }
        if let Some(clk) = card.clock_mhz {
            sensors.push((tr(lang, "Horloge", "Clock"), fmt_clock(clk)));
        }
        self.draw_detail_rows(gfx, ctx, &sensors, text, sec)?;

        self.draw_process_list(
            gfx,
            ctx,
            tr(lang, "Processus GPU", "GPU processes"),
            tr(
                lang,
                "Aucune activité GPU par processus",
                "No active GPU processes",
            ),
            &data.gpu.top_processes,
            GPU_GREEN.with_alpha(0.20),
            text,
            sec,
            muted,
        )
    }

    fn draw_memory(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        data: &Data,
        text: Color,
        sec: Color,
        muted: Color,
    ) -> Result<()> {
        let lang = self.lang;
        let f = &self.formats;
        let mem = &data.memory;

        let pct_val = if mem.total_bytes > 0 {
            (mem.used_bytes as f64 / mem.total_bytes as f64 * 100.0) as f32
        } else {
            0.0
        };
        let pct = fmt_percent(pct_val);
        self.draw_header_metric(
            gfx,
            ctx,
            ICON_RAM,
            RAM_VIOLET,
            tr(lang, "Mémoire", "Memory"),
            Some(&pct),
        )?;

        // 2-col hero: Used | Available.
        if let Some(hero) = self.layout.hero {
            let lbl_u = f.text(gfx, tr(lang, "Utilisée", "Used"), &f.label, 14.0, false)?;
            let val_u = f.text(gfx, &fmt_bytes(mem.used_bytes, lang), &f.hero, 28.0, true)?;
            gfx::draw_text(ctx, &lbl_u, hero.0, hero.1, muted)?;
            gfx::draw_text(ctx, &val_u, hero.0, hero.1 + 15.0, text)?;

            let mid = hero.0 + hero.2 * 0.5;
            draw_line(
                ctx,
                mid,
                hero.1 + 4.0,
                mid,
                hero.1 + hero.3 - 4.0,
                1.0,
                DIVIDER,
            )?;
            let rx = mid + 14.0;
            let lbl_a = f.text(
                gfx,
                tr(lang, "Disponible", "Available"),
                &f.label,
                14.0,
                false,
            )?;
            let val_a = f.text(
                gfx,
                &fmt_bytes(mem.available_bytes, lang),
                &f.hero,
                28.0,
                true,
            )?;
            gfx::draw_text(ctx, &lbl_a, rx, hero.1, muted)?;
            gfx::draw_text(ctx, &val_a, rx, hero.1 + 15.0, text)?;
        }

        // Segmented bar (used + cached/standby when present).
        if let Some(bar) = self.layout.progress_bar
            && mem.total_bytes > 0
        {
            let r = bar.3 / 2.0;
            gfx::fill_rounded(ctx, d2d_rect(bar), r, TRACK_BG)?;
            let total = mem.total_bytes as f64;
            let used_frac = (mem.used_bytes as f64 / total).clamp(0.0, 1.0) as f32;
            let cached_frac = (mem.cached_bytes as f64 / total).clamp(0.0, 1.0 - used_frac as f64)
                as f32;

            let used_w = if used_frac > 0.005 {
                (bar.2 * used_frac).max(bar.3).min(bar.2)
            } else {
                0.0
            };
            if cached_frac > 0.005 {
                let comb_w = (bar.2 * (used_frac + cached_frac))
                    .max(used_w + 3.0)
                    .min(bar.2);
                gfx::fill_rounded(ctx, gfx::rect(bar.0, bar.1, comb_w, bar.3), r, RAM_CACHED)?;
            }
            if used_w > 0.0 {
                gfx::fill_rounded(ctx, gfx::rect(bar.0, bar.1, used_w, bar.3), r, RAM_VIOLET)?;
                if cached_frac > 0.005 && used_w + 1.5 < bar.2 {
                    draw_line(
                        ctx,
                        bar.0 + used_w + 0.5,
                        bar.1,
                        bar.0 + used_w + 0.5,
                        bar.1 + bar.3,
                        1.0,
                        Color::rgba(24, 26, 34, 210),
                    )?;
                }
            }
        }

        if let Some(leg) = self.layout.memory_legend {
            let cy = leg.1 + leg.3 / 2.0;
            draw_dot(ctx, leg.0 + 3.5, cy, 3.0, RAM_VIOLET)?;
            let u_lbl = f.text(gfx, tr(lang, "Utilisée", "Used"), &f.caption, leg.3, false)?;
            gfx::draw_text(ctx, &u_lbl, leg.0 + 10.0, leg.1, muted)?;

            let cx = leg.0 + 10.0 + u_lbl.width + 14.0;
            draw_dot(ctx, cx + 3.5, cy, 3.0, RAM_CACHED)?;
            let c_lbl = f.text(gfx, tr(lang, "En cache", "Cached"), &f.caption, leg.3, false)?;
            gfx::draw_text(ctx, &c_lbl, cx + 10.0, leg.1, muted)?;
        }

        self.draw_single_chart(gfx, ctx, &mem.history, RAM_VIOLET, text, muted)?;

        // Real detail rows.
        let mut details: Vec<(&str, String)> = Vec::with_capacity(3);
        if mem.total_bytes > 0 {
            details.push(("Total", fmt_bytes(mem.total_bytes, lang)));
        }
        if mem.commit_used_bytes > 0 || mem.commit_total_bytes > 0 {
            let val = if mem.commit_total_bytes > 0 {
                fmt_bytes_pair(mem.commit_used_bytes, mem.commit_total_bytes, lang)
            } else {
                fmt_bytes(mem.commit_used_bytes, lang)
            };
            details.push((tr(lang, "Validée", "Committed"), val));
        }
        if mem.cached_bytes > 0 {
            details.push((tr(lang, "Cache", "Cached"), fmt_bytes(mem.cached_bytes, lang)));
        }
        self.draw_detail_rows(gfx, ctx, &details, text, sec)?;

        self.draw_process_list(
            gfx,
            ctx,
            tr(lang, "Processus principaux", "Top processes"),
            tr(lang, "Aucun processus actif", "No active processes"),
            &mem.top_processes,
            RAM_VIOLET.with_alpha(0.22),
            text,
            sec,
            muted,
        )
    }

    fn draw_network(
        &self,
        gfx: &Gfx,
        ctx: &ID2D1DeviceContext,
        data: &Data,
        text: Color,
        sec: Color,
        muted: Color,
    ) -> Result<()> {
        let lang = self.lang;
        let f = &self.formats;
        let net = &data.network;

        // Header: Ethernet / Wi-Fi icon + interface name + status dot & text.
        let h = self.layout.header;
        let glyph = if net.is_wifi { ICON_WIFI } else { ICON_ETHERNET };
        let icon = f.text(gfx, glyph, &f.icon_header, h.3, false)?;
        let (icon_left, icon_w) = icon.ink();
        gfx::draw_text(
            ctx,
            &icon,
            h.0 - icon_left,
            h.1,
            if net.connected { NET_RX } else { muted },
        )?;

        let status_str = if net.connected {
            tr(lang, "Connecté", "Connected")
        } else {
            tr(lang, "Déconnecté", "Disconnected")
        };
        let status_block = f.text(gfx, status_str, &f.label, h.3, false)?;
        let status_x = h.0 + h.2 - status_block.width;
        let dot_x = status_x - 8.5;
        draw_dot(
            ctx,
            dot_x,
            h.1 + h.3 / 2.0,
            3.5,
            if net.connected {
                GPU_GREEN
            } else {
                Color::rgba(255, 255, 255, 115)
            },
        )?;
        gfx::draw_text(ctx, &status_block, status_x, h.1, sec)?;

        let iface = if net.interface_name.trim().is_empty() {
            if net.is_wifi { "Wi-Fi" } else { "Ethernet" }
        } else {
            net.interface_name.trim()
        };
        let title_x = h.0 + icon_w.max(15.0) + 8.0;
        let title_max = (dot_x - 10.0 - title_x).max(20.0);
        let title_block = f.trimmed(gfx, iface, &f.header, title_max, h.3, false)?;
        gfx::draw_text(ctx, &title_block, title_x, h.1, text)?;

        // 2-col hero with subtle vertical hairline divider: RX (blue) | TX (amber).
        if let Some(hero) = self.layout.hero {
            let down_arrow = f.text(gfx, "↓", &f.section, 14.0, false)?;
            let rx_lbl = f.text(gfx, tr(lang, "Réception", "Download"), &f.label, 14.0, false)?;
            let rx_val = f.text(
                gfx,
                &fmt_rate(net.rx_bytes_per_sec, lang, false),
                &f.hero,
                28.0,
                true,
            )?;
            gfx::draw_text(ctx, &down_arrow, hero.0, hero.1, NET_RX)?;
            gfx::draw_text(ctx, &rx_lbl, hero.0 + down_arrow.width + 4.0, hero.1, sec)?;
            gfx::draw_text(ctx, &rx_val, hero.0, hero.1 + 15.0, text)?;

            let mid = hero.0 + hero.2 * 0.5;
            draw_line(
                ctx,
                mid,
                hero.1 + 4.0,
                mid,
                hero.1 + hero.3 - 4.0,
                1.0,
                DIVIDER,
            )?;
            let right_x = mid + 14.0;
            let up_arrow = f.text(gfx, "↑", &f.section, 14.0, false)?;
            let tx_lbl = f.text(gfx, tr(lang, "Envoi", "Upload"), &f.label, 14.0, false)?;
            let tx_val = f.text(
                gfx,
                &fmt_rate(net.tx_bytes_per_sec, lang, false),
                &f.hero,
                28.0,
                true,
            )?;
            gfx::draw_text(ctx, &up_arrow, right_x, hero.1, NET_TX)?;
            gfx::draw_text(
                ctx,
                &tx_lbl,
                right_x + up_arrow.width + 4.0,
                hero.1,
                sec,
            )?;
            gfx::draw_text(ctx, &tx_val, right_x, hero.1 + 15.0, text)?;
        }

        // 60 s dual-series area chart.
        if let (Some(card), Some(plot)) = (self.layout.chart_card, self.layout.chart_plot) {
            draw_module_card(ctx, card)?;
            draw_chart_grid(ctx, plot)?;

            let ceiling = network_ceiling(&net.rx_history, &net.tx_history);
            let max_len = net.rx_history.len().max(net.tx_history.len());
            let slots = max_len.max(HISTORY_WINDOW);
            let rx_pts = project_series(&net.rx_history, ceiling, plot, slots);
            let tx_pts = project_series(&net.tx_history, ceiling, plot, slots);

            if max_len == 0 {
                let msg = f.text(
                    gfx,
                    tr(lang, "Collecte en cours…", "Collecting history…"),
                    &f.caption,
                    16.0,
                    false,
                )?;
                gfx::draw_text(
                    ctx,
                    &msg,
                    plot.0 + (plot.2 - msg.width) / 2.0,
                    plot.1 + (plot.3 - 16.0) / 2.0,
                    muted,
                )?;
            } else {
                draw_area_series(ctx, &rx_pts, plot, NET_RX, 0.34)?;
                draw_area_series(ctx, &tx_pts, plot, NET_TX, 0.28)?;
            }

            if self.scrub_index.is_none() {
                let ceil = f.text(gfx, &fmt_rate(ceiling, lang, true), &f.caption, 13.0, true)?;
                gfx::draw_text(ctx, &ceil, plot.0 + plot.2 - ceil.width, plot.1, muted)?;
            }

            if let Some(idx) = self.scrub_index
                && max_len > 0
            {
                let idx = idx.min(max_len - 1);
                let age = max_len - 1 - idx;
                let sx = sample_x(idx, max_len, plot, slots);
                draw_line(
                    ctx,
                    sx,
                    plot.1,
                    sx,
                    plot.1 + plot.3,
                    1.0,
                    Color::rgba(255, 255, 255, 145),
                )?;

                let rx_at = net.rx_history.len().checked_sub(1 + age);
                let tx_at = net.tx_history.len().checked_sub(1 + age);
                if let Some(ri) = rx_at
                    && let Some(&(px, py)) = rx_pts.get(ri)
                {
                    draw_dot(ctx, px, py, 3.8, Color::rgba(255, 255, 255, 245))?;
                    draw_dot(ctx, px, py, 2.3, NET_RX)?;
                }
                if let Some(ti) = tx_at
                    && let Some(&(px, py)) = tx_pts.get(ti)
                {
                    draw_dot(ctx, px, py, 3.8, Color::rgba(255, 255, 255, 245))?;
                    draw_dot(ctx, px, py, 2.3, NET_TX)?;
                }

                let rx_v = rx_at.and_then(|i| net.rx_history.get(i).copied()).unwrap_or(0.0);
                let tx_v = tx_at.and_then(|i| net.tx_history.get(i).copied()).unwrap_or(0.0);
                let b_rx_arrow = f.text(gfx, "↓ ", &f.caption, 18.0, false)?;
                let b_rx_val = f.text(
                    gfx,
                    &format!("{}  ", fmt_rate(rx_v, lang, false)),
                    &f.caption,
                    18.0,
                    true,
                )?;
                let b_tx_arrow = f.text(gfx, "↑ ", &f.caption, 18.0, false)?;
                let b_tx_val = f.text(
                    gfx,
                    &format!("{} · {}", fmt_rate(tx_v, lang, false), fmt_age(age, lang)),
                    &f.caption,
                    18.0,
                    true,
                )?;
                draw_scrub_pill(
                    ctx,
                    plot,
                    sx,
                    &[
                        (&b_rx_arrow, NET_RX_LIGHT),
                        (&b_rx_val, text),
                        (&b_tx_arrow, NET_TX_LIGHT),
                        (&b_tx_val, text),
                    ],
                )?;
            }

            let left_ax = f.text(gfx, "-60 s", &f.caption, CHART_AXIS_H, true)?;
            let right_ax = f.text(
                gfx,
                tr(lang, "Maintenant", "Now"),
                &f.caption,
                CHART_AXIS_H,
                false,
            )?;
            gfx::draw_text(ctx, &left_ax, plot.0, self.layout.chart_axis_y, muted)?;
            gfx::draw_text(
                ctx,
                &right_ax,
                plot.0 + plot.2 - right_ax.width,
                self.layout.chart_axis_y,
                muted,
            )?;
        }

        // Link speed detail row when present.
        if net.link_speed_bps > 0 {
            let speed = fmt_link_speed(net.link_speed_bps, lang);
            self.draw_detail_rows(
                gfx,
                ctx,
                &[(tr(lang, "Vitesse de liaison", "Link speed"), speed)],
                text,
                sec,
            )?;
        }

        // Since boot totals side-by-side.
        if let Some(card) = self.layout.since_boot_card {
            draw_module_card(ctx, card)?;
            let x = card.0 + 10.0;
            let title = f.text(
                gfx,
                tr(lang, "Depuis le démarrage", "Since boot"),
                &f.section,
                16.0,
                false,
            )?;
            gfx::draw_text(ctx, &title, x, card.1 + 8.0, sec)?;

            let row_y = card.1 + 27.0;
            let down = f.text(gfx, "↓", &f.boot_value, 20.0, false)?;
            let rx_tot = f.text(
                gfx,
                &fmt_bytes(net.total_rx_bytes, lang),
                &f.boot_value,
                20.0,
                true,
            )?;
            gfx::draw_text(ctx, &down, x, row_y, NET_RX)?;
            gfx::draw_text(ctx, &rx_tot, x + down.width + 5.0, row_y, text)?;

            let rx2 = card.0 + card.2 * 0.5 + 4.0;
            let up = f.text(gfx, "↑", &f.boot_value, 20.0, false)?;
            let tx_tot = f.text(
                gfx,
                &fmt_bytes(net.total_tx_bytes, lang),
                &f.boot_value,
                20.0,
                true,
            )?;
            gfx::draw_text(ctx, &up, rx2, row_y, NET_TX)?;
            gfx::draw_text(ctx, &tx_tot, rx2 + up.width + 5.0, row_y, text)?;
        }

        Ok(())
    }
}

/// Synthetic hardware dataset for off-screen `--shot hardware:...` previews in debug builds.
#[cfg(any(debug_assertions, test))]
pub fn demo_data() -> Data {
    let cpu_history: Vec<f32> = (0..60)
        .map(|i| {
            let t = i as f32 / 60.0;
            let wave = 24.0 + 14.0 * (t * 9.5).sin() + 8.0 * (t * 21.0).cos();
            let spike = if i == 42 || i == 43 { 26.0 } else { 0.0 };
            (wave + spike).clamp(4.0, 96.0)
        })
        .collect();
    let per_core = vec![
        46.0, 22.0, 68.0, 19.0, 34.0, 52.0, 14.0, 28.0, 88.0, 31.0, 18.0, 41.0, 25.0, 12.0, 36.0,
        29.0,
    ];
    let gpu0_history: Vec<f32> = (0..60)
        .map(|i| {
            let t = i as f32 / 60.0;
            (36.0 + 18.0 * (t * 7.0).sin() + 7.0 * (t * 17.0).cos()).clamp(5.0, 95.0)
        })
        .collect();
    let gpu1_history: Vec<f32> = (0..60)
        .map(|i| (3.0 + 2.5 * ((i as f32) * 0.25).sin()).clamp(1.0, 12.0))
        .collect();
    let mem_history: Vec<f32> = (0..60)
        .map(|i| (44.0 + (i as f32 * 0.05) + 1.5 * ((i as f32) * 0.2).sin()).clamp(10.0, 95.0))
        .collect();
    let rx_history: Vec<f64> = (0..60)
        .map(|i| {
            let t = i as f64 / 60.0;
            let base = 3_600_000.0 + 2_200_000.0 * (t * 8.0).sin() + 1_400_000.0 * (t * 19.0).cos();
            let burst = if i == 48 { 4_200_000.0 } else if i == 18 { 2_500_000.0 } else { 0.0 };
            (base + burst).max(200_000.0)
        })
        .collect();
    let tx_history: Vec<f64> = (0..60)
        .map(|i| {
            let t = i as f64 / 60.0;
            let base = 650_000.0 + 380_000.0 * (t * 11.0).cos();
            let burst = if i == 15 || i == 46 { 950_000.0 } else { 0.0 };
            (base + burst).max(60_000.0)
        })
        .collect();

    const GIB: u64 = 1u64 << 30;
    Data {
        cpu: CpuData {
            name: "AMD Ryzen 9 7950X".into(),
            usage: *cpu_history.last().unwrap_or(&27.0),
            frequency_mhz: Some(4850.0),
            per_core,
            history: cpu_history,
            top_processes: vec![
                ProcessRow {
                    name: "Code.exe".into(),
                    value_label: "11.4%".into(),
                    share: 0.72,
                },
                ProcessRow {
                    name: "rustc.exe".into(),
                    value_label: "8.2%".into(),
                    share: 0.52,
                },
                ProcessRow {
                    name: "msedge.exe".into(),
                    value_label: "4.6%".into(),
                    share: 0.30,
                },
                ProcessRow {
                    name: "Discord.exe".into(),
                    value_label: "1.9%".into(),
                    share: 0.14,
                },
                ProcessRow {
                    name: "dwm.exe".into(),
                    value_label: "1.1%".into(),
                    share: 0.08,
                },
            ],
        },
        gpu: GpuData {
            cards: vec![
                GpuCard {
                    name: "NVIDIA GeForce RTX 4080".into(),
                    integrated: false,
                    usage: 38.0,
                    vram_used_bytes: (6.2 * GIB as f64) as u64,
                    vram_total_bytes: 16 * GIB,
                    temperature_c: Some(58.0),
                    power_w: Some(136.0),
                    fan_percent: Some(42.0),
                    clock_mhz: Some(2505.0),
                    history: gpu0_history,
                },
                GpuCard {
                    name: "AMD Radeon(TM) Graphics".into(),
                    integrated: true,
                    usage: 4.0,
                    vram_used_bytes: (0.4 * GIB as f64) as u64,
                    vram_total_bytes: 2 * GIB,
                    temperature_c: None,
                    power_w: None,
                    fan_percent: None,
                    clock_mhz: None,
                    history: gpu1_history,
                },
            ],
            top_processes: vec![
                ProcessRow {
                    name: "dwm.exe".into(),
                    value_label: "16.4%".into(),
                    share: 0.65,
                },
                ProcessRow {
                    name: "msedge.exe".into(),
                    value_label: "9.8%".into(),
                    share: 0.40,
                },
                ProcessRow {
                    name: "Code.exe".into(),
                    value_label: "4.2%".into(),
                    share: 0.18,
                },
            ],
        },
        memory: MemoryData {
            used_bytes: (14.8 * GIB as f64) as u64,
            total_bytes: 32 * GIB,
            available_bytes: (17.2 * GIB as f64) as u64,
            commit_used_bytes: (18.6 * GIB as f64) as u64,
            commit_total_bytes: (36.8 * GIB as f64) as u64,
            cached_bytes: (6.4 * GIB as f64) as u64,
            history: mem_history,
            top_processes: vec![
                ProcessRow {
                    name: "msedge.exe".into(),
                    value_label: "3.4 GB".into(),
                    share: 0.78,
                },
                ProcessRow {
                    name: "Code.exe".into(),
                    value_label: "2.1 GB".into(),
                    share: 0.50,
                },
                ProcessRow {
                    name: "rust-analyzer.exe".into(),
                    value_label: "1.6 GB".into(),
                    share: 0.38,
                },
                ProcessRow {
                    name: "Discord.exe".into(),
                    value_label: "780 MB".into(),
                    share: 0.20,
                },
                ProcessRow {
                    name: "explorer.exe".into(),
                    value_label: "410 MB".into(),
                    share: 0.11,
                },
            ],
        },
        network: NetworkData {
            connected: true,
            interface_name: "Ethernet".into(),
            is_wifi: false,
            rx_bytes_per_sec: 8_400_000.0,
            tx_bytes_per_sec: 1_200_000.0,
            link_speed_bps: 1_000_000_000,
            total_rx_bytes: (12.6 * GIB as f64) as u64,
            total_tx_bytes: (1.4 * GIB as f64) as u64,
            rx_history,
            tx_history,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_inside_panel(r: Rect, height: f32) {
        assert!(r.0 >= 0.0, "left negative: {r:?}");
        assert!(r.1 >= 0.0, "top negative: {r:?}");
        assert!(r.2 > 0.0 && r.3 > 0.0, "empty rect: {r:?}");
        assert!(r.0 + r.2 <= W + 0.01, "exceeds panel width {W}: {r:?}");
        assert!(
            r.1 + r.3 <= height + 0.01,
            "exceeds panel height {height}: {r:?}"
        );
    }

    fn assert_layout_sound(l: &Layout) {
        assert_inside_panel(l.tab_track, l.height);
        for &(_, r) in &l.tabs {
            assert_inside_panel(r, l.height);
        }
        assert_inside_panel(l.header, l.height);
        for &r in &l.gpu_pills {
            assert_inside_panel(r, l.height);
        }
        for r in [
            l.hero,
            l.progress_bar,
            l.memory_legend,
            l.chart_card,
            l.chart_plot,
            l.cores_card,
            l.cores_bars,
            l.details_card,
            l.since_boot_card,
            l.unavailable_card,
        ]
        .into_iter()
        .flatten()
        {
            assert_inside_panel(r, l.height);
        }
        for &r in &l.detail_rows {
            assert_inside_panel(r, l.height);
        }
        for &r in &l.process_rows {
            assert_inside_panel(r, l.height);
        }
        assert_inside_panel(l.footer, l.height);
        assert!(
            (l.footer.1 + l.footer.3 + PB - l.height).abs() < 0.01,
            "footer must anchor panel bottom"
        );
    }

    #[test]
    fn chart_ceiling_snaps_to_clean_human_steps() {
        assert_eq!(nice_ceiling(0.0, 10_000.0), 10_000.0);
        assert_eq!(nice_ceiling(f64::NAN, 10_000.0), 10_000.0);
        assert_eq!(nice_ceiling(5_000.0, 10_000.0), 10_000.0);
        assert_eq!(nice_ceiling(8_400_000.0, 10_000.0), 10_000_000.0);
        assert_eq!(nice_ceiling(1_200_000.0, 10_000.0), 2_000_000.0);
        assert_eq!(nice_ceiling(2_100_000.0, 10_000.0), 2_500_000.0);
        assert_eq!(nice_ceiling(4_000_000.0, 10_000.0), 5_000_000.0);
        assert_eq!(network_ceiling(&[], &[]), 10_000.0);
        assert_eq!(
            network_ceiling(&[120_000.0, 240_000.0], &[80_000.0]),
            500_000.0
        );
    }

    #[test]
    fn chart_projection_maps_bounds_and_right_aligns_partial_history() {
        let plot = (26.0, 100.0, 276.0, 66.0);

        // Full 60-sample window spans left edge to right edge.
        let full: Vec<f64> = (0..60).map(|i| if i == 0 { 0.0 } else if i == 59 { 100.0 } else { 50.0 }).collect();
        let pts = project_series(&full, 100.0, plot, 60);
        assert_eq!(pts.len(), 60);
        assert!((pts[0].0 - plot.0).abs() < 0.01);
        assert!((pts[0].1 - (plot.1 + plot.3 - 1.0)).abs() < 0.01);
        assert!((pts[59].0 - (plot.0 + plot.2)).abs() < 0.01);
        assert!((pts[59].1 - (plot.1 + 1.0)).abs() < 0.01);

        // Partial 10-sample history right-aligns to "Now" instead of stretching over -60 s.
        let partial = vec![25.0; 10];
        let pts_p = project_series(&partial, 100.0, plot, 60);
        assert_eq!(pts_p.len(), 10);
        assert!((pts_p[9].0 - (plot.0 + plot.2)).abs() < 0.01);
        assert!(pts_p[0].0 > plot.0 + plot.2 * 0.75);

        // Non-finite and out-of-range values clamp safely inside the plot.
        let messy = vec![f64::NAN, -50.0, 250.0, f64::INFINITY];
        let pts_m = project_series(&messy, 100.0, plot, 60);
        for &(x, y) in &pts_m {
            assert!(x.is_finite() && y.is_finite());
            assert!(y >= plot.1 && y <= plot.1 + plot.3);
        }
    }

    #[test]
    fn hover_scrub_index_mapping_matches_projection() {
        let plot = (26.0, 100.0, 276.0, 66.0);

        // Empty history never returns a scrub index.
        assert_eq!(scrub_index_at(plot.0 + 100.0, plot, 0), None);

        // Full 60-sample timeline maps ends and middle accurately.
        assert_eq!(scrub_index_at(plot.0, plot, 60), Some(0));
        assert_eq!(scrub_index_at(plot.0 + plot.2, plot, 60), Some(59));
        for idx in [0usize, 15, 30, 45, 59] {
            let x = sample_x(idx, 60, plot, 60);
            assert_eq!(scrub_index_at(x, plot, 60), Some(idx));
        }

        // Partial 10-sample timeline returns None in the empty left area, and valid index on the right.
        assert_eq!(scrub_index_at(plot.0 + 5.0, plot, 10), None);
        assert_eq!(scrub_index_at(plot.0 + plot.2, plot, 10), Some(9));
        let first_x = sample_x(0, 10, plot, 60);
        assert_eq!(scrub_index_at(first_x, plot, 10), Some(0));
    }

    #[test]
    fn layout_heights_across_all_kinds_and_edge_states() {
        // Empty default Data across all 4 kinds stays valid and non-overlapping.
        let empty = Data::default();
        for kind in KINDS {
            let l = compute_layout(kind, &empty, 0);
            assert_layout_sound(&l);
        }

        // GPU empty state uses unavailable card and omits chart/hero/processes.
        let gpu_empty = compute_layout(Kind::Gpu, &empty, 0);
        assert!(gpu_empty.unavailable_card.is_some());
        assert!(gpu_empty.chart_card.is_none());
        assert!(gpu_empty.hero.is_none());
        assert!(gpu_empty.gpu_pills.is_empty());

        // CPU core counts: 0 cores omits cores card; 4..48 uses 1 row; 64 uses 2 rows.
        let mut cpu_data = Data::default();
        let cpu_0 = compute_layout(Kind::Cpu, &cpu_data, 0);
        assert!(cpu_0.cores_card.is_none());

        cpu_data.cpu.per_core = vec![20.0; 8];
        let cpu_8 = compute_layout(Kind::Cpu, &cpu_data, 0);
        assert!(cpu_8.cores_card.is_some());
        assert!(cpu_8.height > cpu_0.height);

        cpu_data.cpu.per_core = vec![35.0; 32];
        let cpu_32 = compute_layout(Kind::Cpu, &cpu_data, 0);
        assert_eq!(cpu_32.height, cpu_8.height);

        cpu_data.cpu.per_core = vec![50.0; 64];
        let cpu_64 = compute_layout(Kind::Cpu, &cpu_data, 0);
        assert!(cpu_64.height > cpu_32.height);
        assert_layout_sound(&cpu_64);

        // Long process names and > 5 processes cap at MAX_PROCESSES without altering width.
        cpu_data.cpu.top_processes = (0..8)
            .map(|i| ProcessRow {
                name: format!("VeryLongApplicationProcessNameNumber{i}_ReleaseBuild.exe"),
                value_label: "12.4%".into(),
                share: 0.5,
            })
            .collect();
        let cpu_procs = compute_layout(Kind::Cpu, &cpu_data, 0);
        assert_eq!(cpu_procs.process_rows.len(), MAX_PROCESSES);
        assert_layout_sound(&cpu_procs);

        // Multi-GPU switches heights when cards have different sensor sets.
        let demo = demo_data();
        let gpu_discrete = compute_layout(Kind::Gpu, &demo, 0);
        let gpu_integrated = compute_layout(Kind::Gpu, &demo, 1);
        assert_eq!(gpu_discrete.gpu_pills.len(), 2);
        assert_eq!(gpu_discrete.detail_rows.len(), 4);
        assert_eq!(gpu_integrated.detail_rows.len(), 0);
        assert!(gpu_discrete.height > gpu_integrated.height);
        assert_layout_sound(&gpu_discrete);
        assert_layout_sound(&gpu_integrated);

        // Memory with cached bytes adds the segmented bar legend and detail row.
        let mem_full = compute_layout(Kind::Memory, &demo, 0);
        assert!(mem_full.progress_bar.is_some());
        assert!(mem_full.memory_legend.is_some());
        assert_eq!(mem_full.detail_rows.len(), 3);
        assert_layout_sound(&mem_full);

        // Network with vs without link speed.
        let net_full = compute_layout(Kind::Network, &demo, 0);
        assert_eq!(net_full.detail_rows.len(), 1);
        assert!(net_full.since_boot_card.is_some());
        assert_layout_sound(&net_full);

        let mut net_no_link = demo.clone();
        net_no_link.network.link_speed_bps = 0;
        let net_short = compute_layout(Kind::Network, &net_no_link, 0);
        assert!(net_short.detail_rows.is_empty());
        assert!(net_short.height < net_full.height);
        assert_layout_sound(&net_short);
    }

    #[test]
    fn hit_testing_covers_tabs_gpu_cards_chart_and_footer() {
        let data = demo_data();
        let l = compute_layout(Kind::Gpu, &data, 0);

        // Every segmented tab hits its own Kind.
        for &(kind, r) in &l.tabs {
            assert_eq!(
                l.hit_test(r.0 + r.2 / 2.0, r.1 + r.3 / 2.0),
                Some(Hit::Tab(kind))
            );
        }

        // Every GPU switcher pill hits its card index.
        assert_eq!(l.gpu_pills.len(), 2);
        for (i, &r) in l.gpu_pills.iter().enumerate() {
            assert_eq!(
                l.hit_test(r.0 + r.2 / 2.0, r.1 + r.3 / 2.0),
                Some(Hit::GpuCard(i))
            );
        }

        // Chart plot area hits Hit::Chart and maps scrub index.
        let plot = l.chart_plot.expect("GPU chart plot");
        assert_eq!(
            l.hit_test(plot.0 + plot.2 / 2.0, plot.1 + plot.3 / 2.0),
            Some(Hit::Chart)
        );
        assert!(l.scrub_at(plot.0 + plot.2 / 2.0, plot.1 + plot.3 / 2.0, &data, 0).is_some());

        // Footer button hits Hit::Footer.
        let fr = l.footer;
        assert_eq!(
            l.hit_test(fr.0 + fr.2 / 2.0, fr.1 + fr.3 / 2.0),
            Some(Hit::Footer)
        );

        // Outside the panel hits None.
        assert_eq!(l.hit_test(-10.0, 50.0), None);
        assert_eq!(l.hit_test(W + 5.0, 50.0), None);
        assert_eq!(l.hit_test(100.0, l.height + 5.0), None);
    }

    #[test]
    fn kind_stepping_wraps_cleanly() {
        assert_eq!(Kind::Cpu.step(1), Kind::Gpu);
        assert_eq!(Kind::Gpu.step(1), Kind::Memory);
        assert_eq!(Kind::Memory.step(1), Kind::Network);
        assert_eq!(Kind::Network.step(1), Kind::Cpu);
        assert_eq!(Kind::Cpu.step(-1), Kind::Network);
        assert_eq!(Kind::Network.step(-1), Kind::Memory);
    }

    #[test]
    fn formatting_respects_locale_and_units() {
        assert_eq!(fmt_freq(4850.0, Lang::Fr), "4,85 GHz");
        assert_eq!(fmt_freq(4850.0, Lang::En), "4.85 GHz");
        assert_eq!(fmt_freq(850.0, Lang::En), "850 MHz");
        assert_eq!(fmt_rate(8_400_000.0, Lang::Fr, false), "8,4 Mo/s");
        assert_eq!(fmt_rate(8_400_000.0, Lang::En, false), "8.4 MB/s");
        assert_eq!(fmt_rate(10_000_000.0, Lang::Fr, true), "10 Mo/s");
        assert_eq!(fmt_link_speed(1_000_000_000, Lang::Fr), "1 Gbit/s");
        assert_eq!(fmt_link_speed(2_500_000_000, Lang::En), "2.5 Gbps");
        assert_eq!(fmt_link_speed(100_000_000, Lang::Fr), "100 Mbit/s");
        assert_eq!(
            short_gpu_label(
                &GpuCard {
                    name: "NVIDIA GeForce RTX 4080".into(),
                    ..Default::default()
                },
                0
            ),
            "RTX 4080"
        );
        assert_eq!(
            short_gpu_label(&GpuCard::default(), 1),
            "GPU 2"
        );
    }

    #[test]
    fn placement_clamps_panel_within_work_area() {
        let work = RECT {
            left: 0,
            top: 38,
            right: 1920,
            bottom: 1080,
        };
        // Anchor near right edge clamps panel inside work area.
        let (_, x, y) = place_window(POINT { x: 1910, y: 38 }, work, 400.0, 1.0);
        assert!(x + W as i32 <= work.right - 8);
        assert_eq!(y, 38 + GAP as i32);

        // Anchor near bottom clamps upward so panel stays visible.
        let (_, _, y_bot) = place_window(POINT { x: 500, y: 1050 }, work, 400.0, 1.0);
        assert!(y_bot + 400 <= work.bottom - 8);
    }
}
