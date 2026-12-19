//! Animate a window closing. Disabling native transitions for the minimize
//! effect also disables Windows' close animation. Keep a still of the
//! foreground window ready in a hidden window above it. Refresh the still
//! after activation and on title or size changes (src/snapshot.rs). When
//! the source hides, the window-event callback shows the still and lets it
//! shrink and fade.
//!
//! A live DWM thumbnail turns a solid color when its source hides and
//! disappears when the source is destroyed (examples/thumb_close_test.rs).

use crate::config::Color;
use crate::gfx::{self, Gfx, v2};
use crate::snapshot::Snapshot;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_APP, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// How long the still takes to fade (animation time), and how small it
/// ends.
pub const FADE: Duration = Duration::from_millis(180);
const END_SCALE: f32 = 0.94;
/// How long past its fade a still is dropped if the compositor never said
/// the fade was over.
pub const FADE_SAFETY: Duration = Duration::from_millis(1500);
/// The radius of Windows 11's window corners at 96 dpi.
const CORNER: f32 = 8.0;

/// The window whose ghost is ready, and the ghost's window, for the
/// window-event callback (see `show_armed`).
static ARMED: [AtomicIsize; 2] = [AtomicIsize::new(0), AtomicIsize::new(0)];

/// Ids for the stills, so that a late one is known.
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

/// `window` hid or was destroyed: its ghost shows, if it has one ready.
/// Called from the window-event callback before anything else (the window
/// is already off the screen). Once only: a close sends a hide, then a
/// destroy.
pub fn show_armed(window: HWND) -> bool {
    if window.is_invalid() || ARMED[0].load(Ordering::SeqCst) != window.0 as isize {
        return false;
    }
    ARMED[0].store(0, Ordering::SeqCst);
    let host = ARMED[1].swap(0, Ordering::SeqCst);
    // Minimized first (an app that then hides it in the notification
    // area): it has left already.
    if host == 0 || unsafe { IsIconic(window) }.as_bool() {
        return false;
    }
    unsafe {
        let _ = SetWindowPos(
            HWND(host as _),
            Some(crate::fly::floor()),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    true
}

/// Treat an app cloaking its own window, for example to minimize to the
/// tray, as a close. Disarm the ghost when the shell cloaks a window during
/// a virtual desktop switch or app suspension.
pub fn show_if_closed_by_cloak(window: HWND) -> bool {
    if window.is_invalid() || ARMED[0].load(Ordering::SeqCst) != window.0 as isize {
        return false;
    }
    let cloaked = cloak_of(window);
    if cloaked == Some(DWM_CLOAKED_APP) {
        show_armed(window)
    } else {
        // Rare (the armed window only), and the one clue if a close is
        // missed again.
        crate::log!(
            "ghost: 0x{:x} cloaked ({cloaked:?}), not by its app: no fade",
            window.0 as usize
        );
        disarm(window);
        false
    }
}

/// How `window` is cloaked (DWM_CLOAKED_*, 0 if not).
pub fn cloak_of(window: HWND) -> Option<u32> {
    let mut cloaked = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .ok()
    .map(|_| cloaked)
}

/// `window` minimizes or is cloaked by the shell: its ghost must not
/// show if it then hides.
pub fn disarm(window: HWND) {
    if ARMED[0].load(Ordering::SeqCst) == window.0 as isize {
        ARMED[0].store(0, Ordering::SeqCst);
        ARMED[1].store(0, Ordering::SeqCst);
    }
}

pub struct Ghost {
    pub window: HWND,
    /// The window's name for the log (gone with it once closed).
    pub label: String,
    host: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    sprite: SpriteVisual,
    /// Where the ghost stands: the window's visible frame, as its still
    /// shows it.
    pub frame: RECT,
    /// The still being taken, and the frame it is taken for.
    taking: Option<(Snapshot, RECT)>,
    /// The still's size: the window's thumbnail's, which can be a little
    /// smaller than its frame (File Explorer's, Windows Terminal's leave a
    /// margin out); the still is centred in the frame.
    still: SIZE,
    /// The id of the last still asked for, and when.
    id: usize,
    asked: Instant,
    has_still: bool,
    /// When it began to fade, and the batch that says when it is over.
    pub played: Option<Instant>,
    fade: Option<CompositionScopedBatch>,
    faded: Arc<AtomicBool>,
}

fn timespan(d: Duration) -> TimeSpan {
    TimeSpan {
        Duration: (d.as_nanos() / 100) as i64,
    }
}

fn size_of(r: RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

impl Ghost {
    /// A ghost for `window`, whose visible frame is `frame`; its still is
    /// asked for at once and arrives as `message` to `notify` (then
    /// `on_still`). Needs `Flights::new` first (the window class).
    pub fn new(
        gfx: &Gfx,
        window: HWND,
        label: String,
        frame: RECT,
        notify: HWND,
        message: u32,
    ) -> Result<Self> {
        let host = crate::fly::overlay(w!("Taskless closing copy"))?;
        let made = (|| -> Result<(DesktopWindowTarget, ContainerVisual, SpriteVisual)> {
            let (target, root) = gfx.target(host)?;
            let sprite = gfx.compositor.CreateSpriteVisual()?;
            root.Children()?.InsertAtTop(&sprite)?;
            Ok((target, root, sprite))
        })();
        let (target, root, sprite) = match made {
            Ok(m) => m,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(host);
                }
                return Err(e);
            }
        };
        let mut ghost = Self {
            window,
            label,
            host,
            _target: target,
            root,
            sprite,
            frame,
            taking: None,
            still: SIZE { cx: size_of(frame).0, cy: size_of(frame).1 },
            id: 0,
            asked: Instant::now(),
            has_still: false,
            played: None,
            fade: None,
            faded: Arc::new(AtomicBool::new(false)),
        };
        ghost.place(frame);
        ghost.retake(gfx, frame, notify, message)?;
        Ok(ghost)
    }

    /// Asks for a new still of the window at `frame`. The one there stays
    /// ready meanwhile, unless the window's size changed: it no longer
    /// fits.
    pub fn retake(&mut self, gfx: &Gfx, frame: RECT, notify: HWND, message: u32) -> Result<()> {
        let (w, h) = size_of(frame);
        if w <= 0 || h <= 0 {
            return Err(Error::from(E_INVALIDARG));
        }
        if size_of(frame) != size_of(self.frame) {
            self.disarm();
        }
        self.taking = None;
        // Use the source size when possible to avoid stretching the still
        // at the swap.
        let size = crate::fly::source_size(self.host, self.window)
            .filter(|s| {
                let (dw, dh) = (w - s.cx, h - s.cy);
                (0..=48).contains(&dw) && (0..=48).contains(&dh)
            })
            .unwrap_or(SIZE { cx: w, cy: h });
        self.still = size;
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let snapshot = Snapshot::start(gfx, self.window, size, notify, message, id)?;
        self.id = id;
        self.asked = Instant::now();
        self.taking = Some((snapshot, frame));
        Ok(())
    }

    /// A still is there, or on its way, for a window of `frame`'s size.
    pub fn covers(&self, frame: RECT) -> bool {
        match &self.taking {
            Some((_, f)) => size_of(*f) == size_of(frame),
            None => self.has_still && size_of(self.frame) == size_of(frame),
        }
    }

    /// The still `id` has come: shown, and the ghost made ready. How long
    /// it took since it was asked for; None if it is not this ghost's last
    /// one.
    pub fn on_still(&mut self, gfx: &Gfx, id: usize) -> Result<Option<Duration>> {
        if id != self.id || self.played.is_some() {
            return Ok(None);
        }
        let Some((snapshot, frame)) = self.taking.take() else {
            return Ok(None);
        };
        // Windows rounds the corners of a window that is not maximized
        // and draws a fine border around it; the still comes square.
        let zoomed = unsafe { IsZoomed(self.window) }.as_bool();
        let dpi = unsafe { GetDpiForWindow(self.window) }.max(96) as f32;
        let radius = if zoomed { 0.0 } else { CORNER * dpi / 96.0 };
        let rim = if zoomed { 0.0 } else { 1.0 };
        let Some(surface) = snapshot.surface(gfx, rim, radius)? else {
            self.taking = Some((snapshot, frame));
            return Ok(None);
        };
        drop(snapshot);
        let c = &gfx.compositor;
        let (w, h) = (self.still.cx, self.still.cy);
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        // The window's pixels unchanged at its place (as the genie's sharp
        // copy): smoothed only as it shrinks.
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::Linear)?;
        if zoomed {
            self.sprite.SetBrush(&brush)?;
        } else {
            self.sprite.SetBrush(&rounded(gfx, &brush, radius)?)?;
        }
        self.sprite.SetSize(v2(w as f32, h as f32))?;
        // Moved meanwhile at the same size, the ghost followed already.
        self.place(frame);
        self.has_still = true;
        self.arm();
        Ok(Some(self.asked.elapsed()))
    }

    /// Follows the window's moves (same size): the still centred in its
    /// frame.
    pub fn place(&mut self, frame: RECT) {
        self.frame = frame;
        let at = crate::fly::centred_in(frame, self.still);
        unsafe {
            let _ = SetWindowPos(
                self.host,
                Some(crate::fly::floor()),
                at.left,
                at.top,
                self.still.cx,
                self.still.cy,
                SWP_NOACTIVATE,
            );
        }
    }

    /// Ready to show the moment the window hides.
    pub fn arm(&self) {
        if self.has_still && self.played.is_none() && self.taking.is_none() {
            ARMED[1].store(self.host.0 as isize, Ordering::SeqCst);
            ARMED[0].store(self.window.0 as isize, Ordering::SeqCst);
        }
    }

    pub fn disarm(&self) {
        if ARMED[1].load(Ordering::SeqCst) == self.host.0 as isize {
            ARMED[0].store(0, Ordering::SeqCst);
            ARMED[1].store(0, Ordering::SeqCst);
        }
    }

    pub fn is_armed(&self) -> bool {
        ARMED[1].load(Ordering::SeqCst) == self.host.0 as isize
    }

    /// Show the still on a close click or Alt+F4 before the window
    /// disappears. Waiting for the hide event can expose the background for
    /// a frame. Return false if no unused still is ready.
    pub fn show_now(&self) -> bool {
        if !self.has_still || self.played.is_some() {
            return false;
        }
        self.disarm();
        unsafe {
            SetWindowPos(
                self.host,
                Some(crate::fly::floor()),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .is_ok()
        }
    }

    /// The window stayed after all (a "save?" question, a click let go
    /// elsewhere): the still hides and waits again.
    pub fn hide_again(&self) {
        unsafe {
            let _ = ShowWindow(self.host, SW_HIDE);
        }
        self.arm();
    }

    /// Shown (by `show_armed` or `show_now`), waiting to fade.
    pub fn is_shown(&self) -> bool {
        unsafe { IsWindowVisible(self.host) }.as_bool()
    }

    /// The still shrinks a little around its middle as it fades. Once the
    /// fade is over, `message` comes to `notify` with an lParam of 1.
    pub fn play(&mut self, notify: HWND, message: u32) -> Result<()> {
        self.disarm();
        // A still still being taken goes at once: its DWM thumbnail must
        // not outlive the window it shows.
        self.taking = None;
        self.played = Some(Instant::now());
        let c = self.root.Compositor()?;
        let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        let (w, h) = (self.still.cx, self.still.cy);
        self.root.SetCenterPoint(windows_numerics::Vector3 {
            X: w as f32 / 2.0,
            Y: h as f32 / 2.0,
            Z: 0.0,
        })?;
        let out = c.CreateCubicBezierEasingFunction(v2(0.2, 0.0), v2(0.0, 1.0))?;
        let scale = c.CreateVector3KeyFrameAnimation()?;
        scale.InsertKeyFrameWithEasingFunction(
            1.0,
            windows_numerics::Vector3 {
                X: END_SCALE,
                Y: END_SCALE,
                Z: 1.0,
            },
            &out,
        )?;
        scale.SetDuration(timespan(FADE))?;
        self.root.StartAnimation(h!("Scale"), &scale)?;
        let soft = c.CreateCubicBezierEasingFunction(v2(0.3, 0.0), v2(0.6, 1.0))?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &soft)?;
        fade.SetDuration(timespan(FADE))?;
        self.root.StartAnimation(h!("Opacity"), &fade)?;
        batch.End()?;
        // Over when the compositor says so: it starts the fade once this
        // thread is free again, which may be well after now (the next
        // window's still, the dock's update). Dropped on a clock, the
        // still went in the middle of its fade (measured: a third of it
        // played).
        let (faded, raw, id) = (self.faded.clone(), notify.0 as isize, self.id);
        batch.Completed(&TypedEventHandler::<IInspectable, CompositionBatchCompletedEventArgs>::new(
            move |_, _| {
                faded.store(true, Ordering::SeqCst);
                unsafe {
                    let _ = PostMessageW(Some(HWND(raw as _)), message, WPARAM(id), LPARAM(1));
                }
                Ok(())
            },
        ))?;
        self.fade = Some(batch);
        Ok(())
    }

    /// Its fade is over (or should have been long ago).
    pub fn done(&self) -> bool {
        self.faded.load(Ordering::SeqCst)
            || self.played.is_some_and(|t| {
                t.elapsed() >= Duration::from_millis(gfx::anim_ms(FADE.as_millis() as u64) as u64) + FADE_SAFETY
            })
    }
}

impl Drop for Ghost {
    fn drop(&mut self) {
        self.disarm();
        self.taking = None;
        unsafe {
            let _ = DestroyWindow(self.host);
        }
    }
}

/// `source` with its corners rounded by `radius` pixels: a small rounded
/// square, stretched by a nine-grid, as its mask (a clip's edge is not
/// smoothed).
fn rounded(gfx: &Gfx, source: &CompositionSurfaceBrush, radius: f32) -> Result<CompositionBrush> {
    let c = &gfx.compositor;
    let r = radius.ceil();
    let side = 2.0 * r + 2.0;
    let surface = gfx.surface(side, side)?;
    gfx.draw(&surface, 1.0, |ctx| {
        gfx::fill_rounded(
            ctx,
            gfx::rect(0.0, 0.0, side, side),
            radius,
            Color::rgba(255, 255, 255, 255),
        )
    })?;
    let corners = c.CreateSurfaceBrushWithSurface(&surface)?;
    corners.SetStretch(CompositionStretch::Fill)?;
    let grid = c.CreateNineGridBrush()?;
    grid.SetSource(&corners)?;
    grid.SetInsets(r)?;
    let mask = c.CreateMaskBrush()?;
    mask.SetSource(source)?;
    mask.SetMask(&grid)?;
    mask.cast()
}
