//! A still of each app window, kept ready for the Alt+Tab switcher so it
//! opens at once (taking one costs 8 to 27 ms, and a dozen would show).
//! A window's still is taken when it leaves the front, its content then
//! fresh, and the selected window's again while the switcher is open.
//!
//! Taking a still keeps a DWM thumbnail of the window being captured: one
//! taken as a Store app's frame (ApplicationFrameWindow) cloaked crashed
//! DWM (see STATUS). Cloaked windows, and those frames unless plainly
//! shown, are never taken, and a capture in progress is dropped the moment
//! its window goes.

use crate::gfx::Gfx;
use crate::snapshot::Snapshot;
use std::collections::HashMap;
use windows::UI::Composition::CompositionDrawingSurface;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

/// The widest a still is taken (pixels): enough for the stage's middle.
pub const MAX_W: i32 = 640;

/// The size a still is shown at, in pixels: its box's width and height,
/// and whether it covers the box (a card, cropped) or fits in it (the
/// stage, whole).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    pub w: i32,
    pub h: i32,
    pub cover: bool,
}

impl Need {
    pub const NONE: Need = Need { w: 0, h: 0, cover: true };

    /// The width to take a window of `source` pixels at: as large as it
    /// shows, never larger than the window.
    pub fn width(&self, source: SIZE) -> i32 {
        let aspect = source.cx as f32 / source.cy.max(1) as f32;
        let by_height = (self.h as f32 * aspect).ceil() as i32;
        let w = if self.cover { self.w.max(by_height) } else { self.w.min(by_height) };
        source.cx.min(w.max(1))
    }
}

/// Size each preview for the largest supported display scale (`scale`,
/// pixels per DIP) and work area (`work`, pixels). Avoid upscaling blur
/// while limiting the cost of up to 40 previews at four bytes per pixel.
/// The icons layout needs no previews.
pub fn needed(style: crate::switcher_model::Style, scale: f32, work: (f32, f32)) -> Need {
    use crate::switcher_model::{Style, size};
    match style {
        Style::Icons => Need::NONE,
        Style::Cards => {
            let k = size::CARD_LIFT * scale;
            Need {
                w: (size::CARD_W * k).ceil() as i32,
                h: (size::CARD_H * k).ceil() as i32,
                cover: true,
            }
        }
        Style::Stage => Need {
            w: (work.0 * size::STAGE_W).ceil() as i32,
            h: (work.1 * size::STAGE_H).ceil() as i32,
            cover: false,
        },
    }
}
/// Windows kept, the most recently left first.
pub const CAP: usize = 40;

/// Which windows keep a still: the most recent ones, `cap` at most.
#[derive(Debug, Default)]
pub struct Policy {
    order: Vec<isize>,
    cap: usize,
}

impl Policy {
    pub fn new(cap: usize) -> Self {
        Self { order: Vec::new(), cap }
    }

    /// `hwnd` has a fresh still: first in line. Returns the window that
    /// no longer fits, if one.
    pub fn touch(&mut self, hwnd: isize) -> Option<isize> {
        self.forget(hwnd);
        self.order.insert(0, hwnd);
        if self.order.len() > self.cap { self.order.pop() } else { None }
    }

    pub fn forget(&mut self, hwnd: isize) {
        self.order.retain(|h| *h != hwnd);
    }
}

pub struct Still {
    pub surface: CompositionDrawingSurface,
    /// Width over height.
    pub aspect: f32,
}

pub struct Stills {
    policy: Policy,
    /// The size stills are taken at (see `needed`); width 0: none.
    need: Need,
    kept: HashMap<isize, Still>,
    /// Captures in progress, by the id their message carries.
    taking: HashMap<usize, (isize, Snapshot)>,
    next: usize,
}

impl Stills {
    pub fn new(cap: usize) -> Self {
        Self {
            policy: Policy::new(cap),
            need: Need { w: MAX_W, h: 0, cover: true },
            kept: HashMap::new(),
            taking: HashMap::new(),
            next: 0,
        }
    }

    /// The size stills are taken at from now on; those kept go if it
    /// changed (too small, or memory held for nothing). Whether it did.
    pub fn set_need(&mut self, need: Need) -> bool {
        if need == self.need {
            return false;
        }
        self.clear();
        self.need = need;
        true
    }

    /// Starts taking a still of `hwnd` (one at a time per window); its
    /// frame comes as `message` to `notify` (wParam: the id for
    /// `on_ready`).
    pub fn take(&mut self, gfx: &Gfx, hwnd: HWND, notify: HWND, message: u32) {
        let key = hwnd.0 as isize;
        if self.taking.values().any(|(h, _)| *h == key) || !safe_to_take(hwnd) {
            return;
        }
        let Some(source) = crate::fly::source_size(notify, hwnd) else {
            return;
        };
        if source.cx <= 0 || source.cy <= 0 {
            return;
        }
        if self.need.w <= 0 {
            return;
        }
        let w = self.need.width(source);
        let size = SIZE {
            cx: w,
            cy: ((w as f32 * source.cy as f32 / source.cx as f32).round() as i32).max(1),
        };
        self.next = self.next.wrapping_add(1);
        match Snapshot::start(gfx, hwnd, size, notify, message, self.next) {
            Ok(s) => {
                self.taking.insert(self.next, (key, s));
            }
            Err(e) => crate::log!("switch: no still of 0x{:x} ({e})", key as usize),
        }
    }

    /// A capture's frame came: kept. Returns its window.
    pub fn on_ready(&mut self, gfx: &Gfx, id: usize) -> Option<isize> {
        let (hwnd, snapshot) = self.taking.remove(&id)?;
        match snapshot.surface(gfx, 0.0, 0.0) {
            Ok(Some(surface)) => {
                let aspect = snapshot.size.cx as f32 / snapshot.size.cy.max(1) as f32;
                self.kept.insert(hwnd, Still { surface, aspect });
                if let Some(out) = self.policy.touch(hwnd) {
                    self.kept.remove(&out);
                }
                Some(hwnd)
            }
            Ok(None) => {
                // Not there yet after all: wait for the next.
                self.taking.insert(id, (hwnd, snapshot));
                None
            }
            Err(e) => {
                crate::log!("switch: still of 0x{:x}: {e}", hwnd as usize);
                None
            }
        }
    }

    pub fn get(&self, hwnd: isize) -> Option<&Still> {
        self.kept.get(&hwnd)
    }

    /// The window went (closed, hidden, cloaked): its still and any
    /// capture of it go now.
    pub fn drop_window(&mut self, hwnd: isize) {
        self.kept.remove(&hwnd);
        self.policy.forget(hwnd);
        self.taking.retain(|_, (h, _)| *h != hwnd);
    }

    /// Drops the captures in progress (a window is coming forward).
    pub fn cancel_taking(&mut self) {
        self.taking.clear();
    }

    pub fn clear(&mut self) {
        self.kept.clear();
        self.taking.clear();
        self.policy = Policy::new(self.policy.cap);
    }
}

/// Whether windows of this class may be captured at all.
fn class_allowed(class: &str) -> bool {
    // Store apps' frames: captures of them as they cloaked crashed DWM
    // twice (STATUS); their item shows the app's icon instead.
    class != "ApplicationFrameWindow"
}

/// Whether a still of `hwnd` can be taken without risk to DWM.
fn safe_to_take(hwnd: HWND) -> bool {
    if crate::shell::tracker::is_cloaked(hwnd) || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return false;
    }
    class_allowed(&crate::shell::taskbar::class_of(hwnd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stills_taken_as_large_as_shown() {
        let window = SIZE { cx: 2560, cy: 1400 };
        // The stage shows it whole in its box: the box's narrower side rules.
        let stage = Need { w: 1180, h: 830, cover: false };
        assert_eq!(stage.width(window), 1180);
        // A card shows it cropped: covering the card's height too.
        let card = Need { w: 292, h: 183, cover: true };
        assert_eq!(card.width(window), 335);
        // Never larger than the window.
        assert_eq!(Need { w: 4000, h: 3000, cover: false }.width(window), 2560);
    }

    #[test]
    fn store_frames_never_taken() {
        assert!(!class_allowed("ApplicationFrameWindow"));
        assert!(class_allowed("Chrome_WidgetWin_1"));
        assert!(class_allowed("CabinetWClass"));
    }

    #[test]
    fn touch_evicts_oldest_beyond_cap() {
        let mut p = Policy::new(3);
        assert_eq!(p.touch(1), None);
        assert_eq!(p.touch(2), None);
        assert_eq!(p.touch(3), None);
        assert_eq!(p.touch(4), Some(1));
    }

    #[test]
    fn touch_existing_moves_to_front() {
        let mut p = Policy::new(3);
        p.touch(1);
        p.touch(2);
        p.touch(3);
        assert_eq!(p.touch(1), None);
        assert_eq!(p.touch(4), Some(2));
    }

    #[test]
    fn forget_removes() {
        let mut p = Policy::new(2);
        p.touch(1);
        p.touch(2);
        p.forget(1);
        assert_eq!(p.touch(3), None);
        assert_eq!(p.touch(4), Some(2));
    }
}
