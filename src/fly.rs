//! Windows minimizing pour into their dock icon, and come back out of it
//! when opened from the dock, as macOS's genie does.
//!
//! Windows 11 does not aim its own minimize animation at the dock:
//! Taskless answers `HSHELL_GETMINRECT`, but the window still shrinks in
//! place. So Taskless plays its own:
//!
//! - The pixels: a minimized window can be neither printed nor captured,
//!   but its DWM thumbnail (the copy Alt+Tab shows) keeps its content. A
//!   small helper window off screen shows that thumbnail at its real size
//!   and Windows.Graphics.Capture takes one frame of it (about 12 ms for
//!   a small window, 24 ms for a maximized one, measured with
//!   examples/pixels_spike.rs), copied into a composition surface.
//! - The genie: that surface cut into horizontal strips, each a sprite
//!   whose 4x4 transform maps it exactly onto its slice of the funnel
//!   (a perspective transform, so neighbouring strips share their edges
//!   and the outline is a smooth antialiased curve). The edges' places
//!   are keyframes computed by `genie`; the compositor plays them at the
//!   screen's rate. Nothing runs in Taskless during the flight.
//! - Minimizing: Windows has already hidden the window when Taskless hears
//!   of it, so the thumbnail is shown in place at once and stays until the
//!   genie covers it. Opening (a dock click): the window is restored only
//!   once the genie has landed, and the genie stays a moment on top while
//!   the window appears beneath it.
//!
//! Windows' own minimize animation starts before Taskless hears of the
//! minimize (about 40 ms, recorded), so turning it off then is too late:
//! it is off for the window in front while it is in front (where nearly
//! every minimize happens), and back on when another comes forward.

use crate::gfx::{Gfx, v2};
use crate::motion::Motion;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const STAGE_CLASS: PCWSTR = w!("TasklessFlight");
const SOURCE_CLASS: PCWSTR = w!("TasklessFlightSource");
/// About half a second, as macOS's genie; coming out a little less.
const MINIMIZE: Duration = Duration::from_millis(500);
const OPEN: Duration = Duration::from_millis(420);
/// Strips the window is cut into (fewer for a short window).
const STRIPS: usize = 64;
/// Keyframes per edge (linear between them: every 10 ms or so).
const KEYS: usize = 48;
/// More at once (Win+M) are let go without one.
const MAX_FLIGHTS: usize = 3;
/// The genie waits a frame or so before moving, while the in-place
/// thumbnail hands over to it.
const HANDOVER: Duration = Duration::from_millis(16);

/// Timers on the app's host window, handed to `Flights::on_timer`.
pub const TIMER_WAIT: usize = 30;
pub const TIMER_HANDOVER: usize = 31;
pub const TIMER_LANDED: usize = 32;
/// A capture that has not delivered by then is given up.
const CAPTURE_WAIT: Duration = Duration::from_millis(250);
/// After an opening lands and the window is restored, the genie's last
/// frame stays on top that long, while the window appears beneath it.
const LANDED_HOLD: Duration = Duration::from_millis(60);
/// Hold the copy in place before fading it over SETTLE_FADE. Restored apps
/// can take 130 ms to repaint, so allow a small margin. This delay follows
/// the app's redraw time independently of animation speed.
const SETTLE_WAIT: Duration = Duration::from_millis(150);
const SETTLE_FADE: Duration = Duration::from_millis(120);
/// How long the landed copy waits for its window to be back in place.
const LANDED_WAIT: Duration = Duration::from_secs(1);
/// Scale the whole window uniformly as it lands or takes off, in sync with
/// the icon bounce. Shrinking below the original size would expose the
/// window behind the copy.
const SWELL: f32 = 0.025;
/// A minimizing copy fades from here to the end of its pour; an opening one
/// is all there by this much of it.
const FADES_FROM: f32 = 0.88;
const SHOWN_BY: f32 = 0.05;
/// How long the swell lasts (animation time) as an opening lands, and as
/// a minimizing window sets off, and where it is at its largest (0 to 1).
const LANDING_SWELL: Duration = Duration::from_millis(360);
const LANDING_PEAK: f32 = 0.28;
const SETTING_OFF_SWELL: Duration = Duration::from_millis(300);
const SETTING_OFF_PEAK: f32 = 0.35;
/// The swell's shape is sampled that finely, straight between samples.
const SWELL_STEPS: usize = 24;

/// The edges between the genie's strips: each spans `left..right` at
/// height `y` (screen pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub left: f32,
    pub right: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl From<RECT> for Area {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left as f32,
            top: r.top as f32,
            right: r.right as f32,
            bottom: r.bottom as f32,
        }
    }
}

enum Stage {
    /// Waiting for the captured frame.
    Capturing,
    /// The compositor plays it.
    Flying,
    /// An opening landed: the window is being restored beneath.
    Landed(Instant),
    /// The window is in place under the landed copy, which waits for it
    /// to draw, then fades.
    Settling(Instant),
}

struct Source {
    window: HWND,
    thumb: isize,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    hdr_white: Option<f32>,
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumb);
            let _ = DestroyWindow(self.window);
        }
    }
}

struct Flight {
    id: usize,
    window: HWND,
    opening: bool,
    /// The window's visible frame's size, and the icon (screen px).
    size: SIZE,
    icon: Area,
    /// Where the window lands (screen px), to check against where it is
    /// once restored.
    place: RECT,
    /// A launched window, kept out of sight during the flight: its own
    /// rectangle, to put it back.
    put_back: Option<RECT>,
    /// Its app moved it elsewhere during the flight (where it keeps its
    /// window) and the genie could not follow: it fades at its landing.
    moved: bool,
    /// How far the genie is shifted to land where the app moved the window
    /// (screen px), and the container that slides it (see `retarget`).
    shift: (f32, f32),
    content: Option<ContainerVisual>,
    /// When the compositor started playing it.
    flying_since: Option<Instant>,
    stage: Stage,
    started: Instant,
    /// How long the copy in place took to show.
    in_place: Duration,
    /// An opening of an always-on-top window: its landed copy is kept
    /// above it (see `raise_landed`).
    on_top: bool,
    host: HWND,
    origin: (f32, f32),
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    /// The copy shown in place until the genie covers it.
    hold: Option<Hold>,
    source: Option<Source>,
    /// The pour's keyframes (stage pixels), its length and its delay.
    keys: Vec<Vec<Edge>>,
    duration: Duration,
    delay: Duration,
    /// What the flight's animations need alive: the window's pixels, the
    /// edges' property set, and the batch whose end lands it.
    kept: Option<(
        CompositionDrawingSurface,
        CompositionPropertySet,
        CompositionScopedBatch,
    )>,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.source = None;
        self.hold = None;
        if self.on_top {
            let host = self.host.0 as isize;
            ON_TOP.with(|o| o.borrow_mut().retain(|&(_, h)| h != host));
        }
        unsafe {
            let _ = DestroyWindow(self.host);
        }
        if !self.opening {
            set_transitions(self.window, true);
        }
    }
}

/// What to do with the window when a flight out of the dock lands.
pub enum Arrival {
    /// It was minimized: restore it.
    Restore(HWND),
    /// It was just launched and kept out of sight: put it back here.
    PutBack(HWND, RECT),
}

/// When a flight that just started meets the dock (from now).
pub struct Landing {
    pub id: usize,
    pub window: HWND,
    pub opening: bool,
    /// The stream's head reaches the icon (a minimize).
    pub head: Duration,
    /// The flight ends.
    pub end: Duration,
}

/// The flights in the air. Lives on the UI thread; the capture's frames
/// and the animations' end arrive as `message` on `notify` (wParam: the
/// flight, lParam: 0 for the frame, 1 for the end).
pub struct Flights {
    notify: HWND,
    message: u32,
    list: Vec<Flight>,
    next: usize,
}

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn timespan(d: Duration) -> TimeSpan {
    Motion::Windows.length(d)
}

impl Flights {
    pub fn new(notify: HWND, message: u32) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            for class in [STAGE_CLASS, SOURCE_CLASS] {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(plain_proc),
                    hInstance: instance.into(),
                    lpszClassName: class,
                    ..Default::default()
                });
            }
        }
        Ok(Self {
            notify,
            message,
            list: Vec::new(),
            next: 1,
        })
    }

    /// Loads what a first flight would otherwise load while the window
    /// waits in place (the first one took 170 ms more than the next).
    pub fn warm(&self) {
        let start = Instant::now();
        let ready = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().is_ok()
            && GraphicsCaptureSession::IsSupported().unwrap_or(false);
        crate::log!(
            "fly: capture {} in {} ms",
            if ready { "ready" } else { "unavailable" },
            start.elapsed().as_millis()
        );
    }

    /// Something is flying or about to.
    pub fn busy(&self) -> bool {
        !self.list.is_empty()
    }

    /// `window` is coming out of the dock already.
    pub fn opening(&self, window: HWND) -> bool {
        self.list.iter().any(|f| f.opening && f.window == window)
    }

    /// Starts a genie: `window` (minimized, or minimizing) pours into
    /// `icon` (screen px), or comes out of it if `opening`. False if it
    /// could not start (then an opening must restore the window itself).
    /// `frame`: the window's visible frame when last seen, if known;
    /// `hold`: its copy prepared in place, shown already; `launch`: a
    /// window just launched, moved out of sight, with its own rectangle
    /// and its visible frame (it comes out of the dock to there).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        gfx: &Gfx,
        window: HWND,
        icon: RECT,
        frame: Option<RECT>,
        hold: Option<Hold>,
        opening: bool,
        launch: Option<(RECT, RECT)>,
    ) -> Option<usize> {
        if self.list.len() >= MAX_FLIGHTS {
            return None;
        }
        match self.prepare(gfx, window, icon, frame, hold, opening, launch) {
            Ok(flight) => {
                let id = flight.id;
                self.list.push(flight);
                unsafe {
                    SetTimer(
                        Some(self.notify),
                        TIMER_WAIT,
                        CAPTURE_WAIT.as_millis() as u32,
                        None,
                    );
                }
                Some(id)
            }
            Err(e) => {
                crate::log!("fly: could not start ({e})");
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &mut self,
        gfx: &Gfx,
        window: HWND,
        icon: RECT,
        frame: Option<RECT>,
        hold: Option<Hold>,
        opening: bool,
        launch: Option<(RECT, RECT)>,
    ) -> Result<Flight> {
        let begun = Instant::now();
        let (placed, frame, restoring_maximized) = match launch {
            Some((rect, visible)) => (rect, Some(visible), false),
            None => {
                let target = RestoreTarget::read(window).ok_or_else(|| Error::from(E_FAIL))?;
                let frame = if opening { target.frame(frame) } else { frame };
                (target.place, frame, opening && target.maximized)
            }
        };
        // The stage first, with the window's copy in place: Windows has
        // already hidden a minimizing window (setting up the capture first
        // left the screen without it for 30 ms, recorded).
        let host = overlay(w!("Taskless flight"))?;
        // The window's size as its thumbnail has it (its visible frame).
        let thumbnail = match &hold {
            Some(h) => h.size(),
            None => source_size(host, window),
        };
        let size = flight_size(placed, thumbnail, restoring_maximized);
        // Its place: the prepared copy's, or where it was last seen if that
        // frame has this size (a snapped window's place is not in its
        // placement), else from the placement, whose rectangle has
        // invisible borders left, right and below (8 px each at 100 %),
        // not on top.
        let matches = |f: &RECT| {
            ((f.right - f.left) - size.cx).abs() <= 2 && ((f.bottom - f.top) - size.cy).abs() <= 2
        };
        // A frame a little larger than the thumbnail (File Explorer's has a
        // margin the thumbnail leaves out): the thumbnail centred in it.
        let place = match hold.as_ref().map(|h| h.frame).filter(matches).or(frame.filter(matches)) {
            Some(f) => Area::from(rect(f.left, f.top, f.left + size.cx, f.top + size.cy)),
            None if hold.as_ref().map(|h| h.frame).or(frame).is_some_and(|f| fits_frame(f, size)) => {
                let f = hold.as_ref().map(|h| h.frame).or(frame).expect("a frame");
                Area::from(centred_in(f, size))
            }
            None => {
                let dx = (placed.right - placed.left - size.cx).max(0) / 2;
                Area::from(rect(
                    placed.left + dx,
                    placed.top,
                    placed.left + dx + size.cx,
                    placed.top + size.cy,
                ))
            }
        };
        let at = rect(
            place.left as i32,
            place.top as i32,
            place.right as i32,
            place.bottom as i32,
        );
        // Minimizing: the copy in place at once (Windows has already hidden
        // the window); a prepared one is up already.
        let hold = if opening {
            None
        } else {
            let mut h = match hold {
                Some(h) => h,
                None => match Hold::new(window, at) {
                    Ok(h) => h,
                    Err(e) => {
                        unsafe {
                            let _ = DestroyWindow(host);
                        }
                        return Err(e);
                    }
                },
            };
            if h.frame != at {
                h.place(at);
            }
            h.show();
            Some(h)
        };
        let icon = Area::from(icon);
        let (duration, delay) = if opening {
            (OPEN, Duration::ZERO)
        } else {
            // It takes a breath before it pours: it sets off as its swell
            // turns back.
            (
                MINIMIZE,
                HANDOVER.max(SETTING_OFF_SWELL.mul_f32(SETTING_OFF_PEAK)),
            )
        };
        let duration = duration.mul_f32(time_scale());
        let n = strip_count(size.cy as usize);
        let mouth = mouth(icon);
        let mut keys = if STRAIGHT.load(Ordering::Relaxed) {
            scale_keys(place, icon, opening, n, KEYS)
        } else {
            pour_keys(place, mouth, opening, n, KEYS)
        };
        // The stage covers the flight's path only (a window over a whole
        // screen passes for a full-screen app): every key's extent.
        let (mut l, mut t, mut r, mut b) = (place.left, place.top, place.right, place.bottom);
        for e in keys.iter().flatten() {
            l = l.min(e.left);
            r = r.max(e.right);
            t = t.min(e.y);
            b = b.max(e.y);
        }
        // Room for the swell around the window.
        let m = swell_margin(at);
        let bounds = rect(
            l.min(icon.left).floor() as i32 - m,
            t.min(icon.top).floor() as i32 - m,
            r.max(icon.right).ceil() as i32 + m,
            b.max(icon.bottom).ceil() as i32 + m,
        );
        let (ox, oy) = (bounds.left as f32, bounds.top as f32);
        for e in keys.iter_mut().flatten() {
            e.left -= ox;
            e.right -= ox;
            e.y -= oy;
        }
        unsafe {
            let _ = SetWindowPos(
                host,
                Some(floor()),
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        let in_place = begun.elapsed();
        let (target, root) = match gfx.target(host) {
            Ok(t) => t,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(host);
                }
                return Err(e);
            }
        };
        let id = self.next;
        self.next += 1;
        let mut flight = Flight {
            id,
            window,
            opening,
            size,
            icon,
            place: rect(
                place.left as i32,
                place.top as i32,
                place.right as i32,
                place.bottom as i32,
            ),
            put_back: launch.map(|l| l.0),
            moved: false,
            shift: (0.0, 0.0),
            content: None,
            flying_since: None,
            stage: Stage::Capturing,
            started: begun,
            in_place,
            on_top: false,
            host,
            origin: (bounds.left as f32, bounds.top as f32),
            _target: target,
            root,
            hold,
            source: None,
            keys,
            duration,
            delay,
            kept: None,
        };
        // Then the pixels (the flight cleans up if this fails).
        flight.source = Some(self.capture(gfx, window, size, id)?);
        Ok(flight)
    }

    /// Shows `window`'s thumbnail at its real size in a helper window off
    /// screen, and starts capturing that window.
    fn capture(&self, gfx: &Gfx, window: HWND, size: SIZE, id: usize) -> Result<Source> {
        let instance = unsafe { GetModuleHandleW(None)? };
        let plan = crate::snapshot::capture_plan(window, size);
        let helper = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                SOURCE_CLASS,
                w!("Taskless flight source"),
                WS_POPUP,
                plan.origin.x,
                plan.origin.y,
                size.cx,
                size.cy,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let thumb = match unsafe { DwmRegisterThumbnail(helper, window) } {
            Ok(t) => t,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(helper);
                }
                return Err(e);
            }
        };
        let started = (|| -> Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession)> {
            show_thumbnail(thumb, rect(0, 0, size.cx, size.cy))?;
            unsafe {
                let _ = ShowWindow(helper, SW_SHOWNOACTIVATE);
            }
            let item = unsafe {
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?
                    .CreateForWindow::<GraphicsCaptureItem>(helper)?
            };
            // On the UI thread's dispatcher: frames arrive there.
            let pool = Direct3D11CaptureFramePool::Create(
                &gfx.rt,
                plan.pixel_format(),
                1,
                item.Size()?,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(false);
            let (notify, message) = (self.notify.0 as isize, self.message);
            pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |_, _| {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(notify as _)),
                            message,
                            WPARAM(id),
                            LPARAM(0),
                        );
                    }
                    Ok(())
                },
            ))?;
            session.StartCapture()?;
            Ok((pool, session))
        })();
        match started {
            Ok((pool, session)) => Ok(Source {
                window: helper,
                thumb,
                pool,
                session,
                hdr_white: plan.hdr_white,
            }),
            Err(e) => {
                unsafe {
                    let _ = DwmUnregisterThumbnail(thumb);
                    let _ = DestroyWindow(helper);
                }
                Err(e)
            }
        }
    }

    /// A captured frame arrived for flight `id`: copy it and fly. Says
    /// when it reaches the dock, for the dock to answer in time.
    pub fn on_frame(&mut self, gfx: &Gfx, id: usize) -> Option<Landing> {
        let i = self.list.iter().position(|f| f.id == id)?;
        if !matches!(self.list[i].stage, Stage::Capturing) {
            return None;
        }
        let (frame, hdr_white) = match self.list[i].source.as_ref().map(|s| (s.pool.TryGetNextFrame(), s.hdr_white)) {
            Some((Ok(f), white)) => (f, white),
            _ => return None,
        };
        let (notify, message) = (self.notify, self.message);
        let flight = &mut self.list[i];
        let captured = flight.started.elapsed();
        let built = Instant::now();
        let result = fly(gfx, flight, &frame, hdr_white, notify, message);
        let _ = frame.Close();
        flight.source = None;
        match result {
            Ok(()) => {
                crate::log!(
                    "fly: {} {}x{}, in place after {} ms, captured after {} ms, set up in {} ms",
                    if flight.opening { "opening" } else { "minimizing" },
                    flight.size.cx,
                    flight.size.cy,
                    flight.in_place.as_millis(),
                    captured.as_millis(),
                    built.elapsed().as_millis()
                );
                flight.stage = Stage::Flying;
                flight.flying_since = Some(Instant::now());
                // It swells as it sets off, or as it lands: timed with the
                // pour itself, as the landing is heard a moment late.
                let swelled = if flight.opening {
                    let pour = flight.delay + flight.duration;
                    swell(gfx, flight, pour, LANDING_SWELL, LANDING_PEAK, true)
                } else {
                    swell(gfx, flight, Duration::ZERO, SETTING_OFF_SWELL, SETTING_OFF_PEAK, false)
                };
                if let Err(e) = swelled {
                    crate::log!("fly: {e}");
                }
                if flight.shift != (0.0, 0.0)
                    && let Err(e) = slide(gfx, flight)
                {
                    crate::log!("fly: {e}");
                    flight.moved = true;
                }
                if flight.hold.is_some() {
                    unsafe {
                        SetTimer(
                            Some(notify),
                            TIMER_HANDOVER,
                            Motion::Windows.wait(HANDOVER.as_millis() as u64) + 8,
                            None,
                        );
                    }
                }
                let (ox, oy) = flight.origin;
                let icon = Area {
                    left: flight.icon.left - ox,
                    top: flight.icon.top - oy,
                    right: flight.icon.right - ox,
                    bottom: flight.icon.bottom - oy,
                };
                let head = if flight.opening {
                    0.0
                } else {
                    head_arrives(&flight.keys, icon)
                };
                Some(Landing {
                    id,
                    window: flight.window,
                    opening: flight.opening,
                    head: flight.delay + flight.duration.mul_f32(head),
                    end: flight.delay + flight.duration,
                })
            }
            Err(e) => {
                crate::log!("fly: {e}");
                let f = self.list.remove(i);
                if f.opening {
                    match f.put_back {
                        Some(rect) => put_back(f.window, rect),
                        None => crate::shell::apps::activate(f.window),
                    }
                }
                None
            }
        }
    }

    /// The animations of flight `id` ended. Returns the window to restore
    /// for an opening (the genie's last frame stays a moment on top).
    pub fn on_done(&mut self, gfx: &Gfx, id: usize) -> Option<Arrival> {
        let i = self.list.iter().position(|f| f.id == id)?;
        let flight = &mut self.list[i];
        crate::log!("fly: landed after {} ms", flight.started.elapsed().as_millis());
        if flight.opening {
            flight.stage = Stage::Landed(Instant::now());
            if crate::shell::apps::always_on_top(flight.window) {
                // Restored, it comes above every window, the landed copy
                // included (it showed itself drawing for 70 ms): the copy
                // goes on top, and back over it each time it rises.
                flight.on_top = true;
                let pair = (flight.window.0 as isize, flight.host.0 as isize);
                ON_TOP.with(|o| o.borrow_mut().push(pair));
                raise(flight.host);
                // Owned by the window, the copy rises with it, in the same
                // move. Only raised after it, the window's first frames
                // still showed (2 frames at 240 Hz, recorded).
                let owned = unsafe {
                    SetWindowLongPtrW(flight.host, GWLP_HWNDPARENT, flight.window.0 as isize);
                    GetWindow(flight.host, GW_OWNER).ok() == Some(flight.window)
                };
                if !owned {
                    crate::log!("fly: the landed copy could not be owned by its window");
                }
            }
            // Cover the landed strips with a single sharp copy before the
            // swell. Even at rest the strip transforms resample text and
            // edges, introducing blur. The copy scales smoothly during the
            // swell and maps pixel for pixel at its original size.
            if flight.moved {
                // The window shows elsewhere: the copy fades as it does.
                if let Err(e) = fade_out(gfx, &flight.root) {
                    crate::log!("fly: {e}");
                }
            } else if let Err(e) = sharp_copy(gfx, flight) {
                crate::log!("fly: {e}");
            }
            unsafe {
                SetTimer(
                    Some(self.notify),
                    TIMER_LANDED,
                    LANDED_HOLD.as_millis() as u32,
                    None,
                );
            }
            Some(match flight.put_back {
                Some(rect) => Arrival::PutBack(flight.window, rect),
                None => Arrival::Restore(flight.window),
            })
        } else {
            self.list.remove(i);
            None
        }
    }

    /// A launched window's app moved it while it flew, to where it keeps
    /// its window (Task Manager does, a moment after showing): it is put
    /// there at the landing. True if it was flying.
    pub fn retarget(&mut self, gfx: &Gfx, window: HWND, rect: RECT, visible: RECT) -> bool {
        let Some(f) = self.list.iter_mut().find(|f| {
            f.window == window
                && f.put_back.is_some()
                && !matches!(f.stage, Stage::Landed(_) | Stage::Settling(_))
        }) else {
            return false;
        };
        f.put_back = Some(rect);
        // The genie slides over the rest of its flight to land there.
        f.shift = (
            (visible.left - f.place.left) as f32,
            (visible.top - f.place.top) as f32,
        );
        if matches!(f.stage, Stage::Flying)
            && let Err(e) = slide(gfx, f)
        {
            crate::log!("fly: {e}");
            f.moved = true;
        }
        true
    }

    /// Taskless is quitting: what to do with the windows of the openings
    /// still under way (a launched window waits below the screens).
    pub fn abandon(&mut self) -> Vec<Arrival> {
        self.list
            .drain(..)
            .filter(|f| f.opening)
            .map(|f| match f.put_back {
                Some(rect) => Arrival::PutBack(f.window, rect),
                None => Arrival::Restore(f.window),
            })
            .collect()
    }

    /// Returns what to do at once with the windows of openings that could
    /// not fly.
    pub fn on_timer(&mut self, timer: usize) -> Vec<Arrival> {
        unsafe {
            let _ = KillTimer(Some(self.notify), timer);
        }
        let mut restore = Vec::new();
        match timer {
            TIMER_WAIT => {
                let mut i = 0;
                while i < self.list.len() {
                    let f = &self.list[i];
                    if matches!(f.stage, Stage::Capturing) && f.started.elapsed() >= CAPTURE_WAIT {
                        crate::log!("fly: no frame captured, flight dropped");
                        let f = self.list.remove(i);
                        if f.opening {
                            restore.push(match f.put_back {
                                Some(rect) => Arrival::PutBack(f.window, rect),
                                None => Arrival::Restore(f.window),
                            });
                        }
                    } else {
                        i += 1;
                    }
                }
                if self.list.iter().any(|f| matches!(f.stage, Stage::Capturing)) {
                    unsafe {
                        SetTimer(Some(self.notify), TIMER_WAIT, 50, None);
                    }
                }
            }
            TIMER_HANDOVER => {
                for f in &mut self.list {
                    if matches!(f.stage, Stage::Flying) {
                        f.hold = None;
                    }
                }
            }
            TIMER_LANDED => {
                let swelled = Duration::from_millis(
                    Motion::Windows.wait(LANDING_SWELL.as_millis() as u64) as u64,
                );
                let settled = SETTLE_WAIT.max(swelled)
                    + Duration::from_millis(
                        Motion::Windows.wait(SETTLE_FADE.as_millis() as u64 + 20) as u64,
                    );
                for f in self.list.iter().filter(|f| f.on_top) {
                    // In case the window rose again without an event.
                    if is_above(f.window, f.host) {
                        raise(f.host);
                    }
                }
                self.list.retain_mut(|f| match f.stage {
                    Stage::Settling(at) => at.elapsed() < settled,
                    Stage::Landed(at) if at.elapsed() >= LANDED_HOLD => {
                        // The landed copy stays on top until the window is
                        // in place (it is moved back asynchronously), a
                        // second at most.
                        let mut r = RECT::default();
                        let read = unsafe {
                            DwmGetWindowAttribute(
                                f.window,
                                DWMWA_EXTENDED_FRAME_BOUNDS,
                                (&mut r as *mut RECT).cast(),
                                size_of::<RECT>() as u32,
                            )
                        };
                        let (dx, dy) = (f.shift.0 as i32, f.shift.1 as i32);
                        let place = rect(
                            f.place.left + dx,
                            f.place.top + dy,
                            f.place.right + dx,
                            f.place.bottom + dy,
                        );
                        let away = read.is_ok() && !copy_in_place(r, place);
                        // Only a launch has a pending asynchronous move.
                        // A restored window can legitimately be elsewhere
                        // after a display change. Release the old image.
                        if away && at.elapsed() < LANDED_WAIT
                            && (f.put_back.is_some() || unsafe { IsIconic(f.window).as_bool() })
                        {
                            return true;
                        }
                        if away {
                            crate::log!(
                                "fly: landed at {:?} but the window is at {:?}",
                                (place.left, place.top, place.right, place.bottom),
                                (r.left, r.top, r.right, r.bottom)
                            );
                        }
                        if f.on_top {
                            crate::log!(
                                "fly: 0x{:x} is always on top, {} its landed copy",
                                f.window.0 as usize,
                                if is_above(f.window, f.host) { "above" } else { "under" }
                            );
                        }
                        // In place: the copy waits for the window to draw,
                        // then fades into it.
                        match settle(gfx_compositor(&f.root), &f.root) {
                            Ok(()) => {
                                f.stage = Stage::Settling(Instant::now());
                                true
                            }
                            Err(_) => false,
                        }
                    }
                    _ => true,
                });
                if self
                    .list
                    .iter()
                    .any(|f| matches!(f.stage, Stage::Landed(_) | Stage::Settling(_)))
                {
                    unsafe {
                        SetTimer(Some(self.notify), TIMER_LANDED, 20, None);
                    }
                }
            }
            _ => {}
        }
        restore
    }
}

/// How many strips a copy `height` pixels tall is cut into: of 6 px at
/// least.
fn strip_count(height: usize) -> usize {
    STRIPS.min((height / 6).max(8))
}

/// The small area at the icon's centre where the genie starts or ends.
fn mouth(icon: Area) -> Area {
    let (mx, my) = ((icon.left + icon.right) / 2.0, (icon.top + icon.bottom) / 2.0);
    // A pinpoint made the strips there sample the whole window in a
    // couple of pixels, which sparkled; a fifth of the icon reads
    // as a point and stays calm.
    let r = ((icon.right - icon.left) * 0.1).max(2.0);
    Area {
        left: mx - r,
        top: my - r,
        right: mx + r,
        bottom: my + r,
    }
}

fn edge_vector(e: &Edge) -> windows_numerics::Vector3 {
    windows_numerics::Vector3 {
        X: e.left,
        Y: e.right,
        Z: e.y,
    }
}

/// Cuts `surface` (`w` by `h` pixels) into strips in `children`, each
/// following its two edges, which start at `first`. Returns the edges'
/// places (left, right, y each) and their names, to animate and to keep.
///
/// The strips go top to bottom, each above the one before: a strip
/// reaches 2 px into the next, under it, so their soft (antialiased)
/// edges never show a seam.
fn strips(
    c: &Compositor,
    children: &VisualCollection,
    surface: &CompositionDrawingSurface,
    w: f32,
    h: usize,
    first: &[Edge],
) -> Result<(CompositionPropertySet, Vec<HSTRING>)> {
    let n = first.len() - 1;
    let edges = c.CreatePropertySet()?;
    let names: Vec<HSTRING> = (0..=n).map(|k| HSTRING::from(format!("Edge{k}"))).collect();
    for (name, edge) in names.iter().zip(first) {
        edges.InsertVector3(name, edge_vector(edge))?;
    }
    for i in 0..n {
        let top = h * i / n;
        let bottom = h * (i + 1) / n;
        let band = (bottom - top) as f32;
        let reach = if i + 1 < n { 2.0 } else { 0.0 };
        let brush = c.CreateSurfaceBrushWithSurface(surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        brush.SetOffset(v2(0.0, -(top as f32)))?;
        let strip = c.CreateSpriteVisual()?;
        strip.SetBrush(&brush)?;
        strip.SetSize(v2(w, band + reach))?;
        strip.SetBorderMode(CompositionBorderMode::Soft)?;
        // Maps the strip's (0..w, 0..band) onto the slice between edges a
        // (top) and b (bottom): a perspective transform whose w grows
        // down the strip by g, the ratio of the two widths. (Literals are
        // written as floats.)
        let (a, b) = (format!("edges.Edge{i}"), format!("edges.Edge{}", i + 1));
        let g = format!("(({a}.Y - {a}.X) / ({b}.Y - {b}.X))");
        let expression = format!(
            "Matrix4x4(({a}.Y - {a}.X) / {w:.1}, 0.0, 0.0, 0.0, \
             ({b}.X * {g} - {a}.X) / {band:.1}, ({b}.Z * {g} - {a}.Z) / {band:.1}, 0.0, ({g} - 1.0) / {band:.1}, \
             0.0, 0.0, 1.0, 0.0, \
             {a}.X, {a}.Z, 0.0, 1.0)"
        );
        let follow = c.CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
        follow.SetReferenceParameter(h!("edges"), &edges)?;
        strip.StartAnimation(h!("TransformMatrix"), &follow)?;
        children.InsertAtTop(&strip)?;
    }
    Ok((edges, names))
}

/// A copy flying into an icon and back out of it, over and over
/// (`play_round`).
pub(crate) struct Round {
    /// Kept for the strips' expressions.
    _edges: CompositionPropertySet,
    /// When the stream's head reaches the icon and when the last of it is
    /// in (ms from the start of the round).
    pub head: f32,
    pub end: f32,
}

/// The first-run preview uses the same strips, keyframes, swells and fades
/// as the live animations. A round lasts `total` ms, with flights at
/// `leaves` and `returns`. The duration multiplier `slow` is the inverse
/// animation speed. `place` and `icon` use `root` pixels.
#[allow(clippy::too_many_arguments)]
pub(crate) fn play_round(
    gfx: &Gfx,
    root: &ContainerVisual,
    surface: &CompositionDrawingSurface,
    place: Area,
    icon: Area,
    straight: bool,
    slow: f32,
    (total, leaves, returns): (f32, f32, f32),
) -> Result<Round> {
    let c = &gfx.compositor;
    let ms = |d: Duration| d.as_secs_f32() * 1000.0 * slow;
    let at = |t: f32| (t / total).clamp(0.0, 1.0);
    let (w, h) = (place.right - place.left, place.bottom - place.top);
    let n = strip_count(h as usize);
    let keys = |opening: bool| {
        if straight {
            scale_keys(place, icon, opening, n, KEYS)
        } else {
            pour_keys(place, mouth(icon), opening, n, KEYS)
        }
    };
    let (out, back) = (keys(false), keys(true));
    let pours = leaves + ms(HANDOVER.max(SETTING_OFF_SWELL.mul_f32(SETTING_OFF_PEAK)));
    let end = pours + ms(MINIMIZE);
    let lands = returns + ms(OPEN);
    let linear = c.CreateLinearEasingFunction()?;
    let forever = |a: &KeyFrameAnimation| -> Result<()> {
        a.SetDuration(timespan(Duration::from_secs_f32(total / 1000.0)))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)
    };

    let children = root.Children()?;
    let pouring = c.CreateContainerVisual()?;
    children.InsertAtTop(&pouring)?;
    let (edges, names) = strips(c, &pouring.Children()?, surface, w, h as usize, &out[0])?;
    for (k, name) in names.iter().enumerate() {
        let anim = c.CreateVector3KeyFrameAnimation()?;
        anim.InsertKeyFrame(0.0, edge_vector(&out[0][k]))?;
        for (start, length, frames) in [(pours, end - pours, &out), (returns, lands - returns, &back)] {
            for (j, edges_at) in frames.iter().enumerate() {
                let t = at(start + length * j as f32 / KEYS as f32);
                anim.InsertKeyFrameWithEasingFunction(t, edge_vector(&edges_at[k]), &linear)?;
            }
        }
        anim.InsertKeyFrameWithEasingFunction(1.0, edge_vector(&out[0][k]), &linear)?;
        forever(&anim.cast()?)?;
        edges.StartAnimation(name, &anim)?;
    }

    // The window itself while it does not pour: its pixels untouched.
    let brush = c.CreateSurfaceBrushWithSurface(surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    let window = c.CreateSpriteVisual()?;
    window.SetBrush(&brush)?;
    window.SetSize(v2(w, h))?;
    window.SetOffset(windows_numerics::Vector3 { X: place.left, Y: place.top, Z: 0.0 })?;
    children.InsertAtTop(&window)?;
    let shown = |visual: &Visual, steps: &[(f32, f32)]| -> Result<()> {
        let anim = c.CreateScalarKeyFrameAnimation()?;
        for &(t, v) in steps {
            anim.InsertKeyFrameWithEasingFunction(at(t), v, &linear)?;
        }
        forever(&anim.cast()?)?;
        visual.StartAnimation(h!("Opacity"), &anim)
    };
    shown(&window.cast()?, &[(0.0, 1.0), (pours, 1.0), (pours + 1.0, 0.0), (lands, 0.0), (lands + 1.0, 1.0), (total, 1.0)])?;
    // The strips only while it does: under the window as it swells, their
    // overlaps showed as dashes along its sides.
    shown(
        &pouring.cast()?,
        &[(0.0, 0.0), (pours - 1.0, 0.0), (pours, 1.0), (lands + 1.0, 1.0), (lands + 2.0, 0.0), (total, 0.0)],
    )?;
    shown(
        &root.cast()?,
        &[
            (0.0, 1.0),
            (pours + (end - pours) * FADES_FROM, 1.0),
            (end, 0.0),
            (returns, 0.0),
            (returns + (lands - returns) * SHOWN_BY, 1.0),
            (total, 1.0),
        ],
    )?;

    // It swells as it sets off and as it lands.
    root.SetCenterPoint(windows_numerics::Vector3 {
        X: (place.left + place.right) / 2.0,
        Y: (place.top + place.bottom) / 2.0,
        Z: 0.0,
    })?;
    let scale = |s: f32| windows_numerics::Vector3 { X: s, Y: s, Z: 1.0 };
    let anim = c.CreateVector3KeyFrameAnimation()?;
    anim.InsertKeyFrame(0.0, scale(1.0))?;
    for (start, length, peak, kick) in [
        (leaves, ms(SETTING_OFF_SWELL), SETTING_OFF_PEAK, false),
        (lands, ms(LANDING_SWELL), LANDING_PEAK, true),
    ] {
        for k in 0..=SWELL_STEPS {
            let t = k as f32 / SWELL_STEPS as f32;
            let s = 1.0 + SWELL * swell_shape(t, peak, kick);
            anim.InsertKeyFrameWithEasingFunction(at(start + length * t), scale(s), &linear)?;
        }
    }
    anim.InsertKeyFrameWithEasingFunction(1.0, scale(1.0), &linear)?;
    forever(&anim.cast()?)?;
    root.StartAnimation(h!("Scale"), &anim)?;
    let head = pours + (end - pours) * head_arrives(&out, icon);
    Ok(Round { _edges: edges, head, end })
}

/// Copies the frame into a surface and starts the genie.
fn fly(
    gfx: &Gfx,
    flight: &mut Flight,
    frame: &Direct3D11CaptureFrame,
    hdr_white: Option<f32>,
    notify: HWND,
    message: u32,
) -> Result<()> {
    let c = &gfx.compositor;
    let w = flight.size.cx as f32;
    let surface = gfx.surface(w, flight.size.cy as f32)?;
    let captured: IDXGISurface = unsafe {
        frame
            .Surface()?
            .cast::<IDirect3DDxgiInterfaceAccess>()?
            .GetInterface()?
    };
    let zoomed = unsafe { IsZoomed(flight.window) }.as_bool();
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(flight.window) }.max(96) as f32;
    let rim = if zoomed { 0.0 } else { 1.0 };
    let radius = if zoomed { 0.0 } else { 8.0 * dpi / 96.0 };
    gfx.draw(&surface, 1.0, |ctx| unsafe {
        if hdr_white.is_some() {
            return crate::snapshot::draw_captured(
                ctx,
                &captured,
                flight.size,
                hdr_white,
                rim,
                radius,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            );
        }
        let bitmap = ctx.CreateBitmapFromDxgiSurface(
            &captured,
            Some(&D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            }),
        )?;
        ctx.DrawBitmap(
            &bitmap,
            None,
            1.0,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
            None,
        );
        Ok(())
    })?;

    let frames = &flight.keys;
    let opening = flight.opening;
    let (duration, delay) = (flight.duration, flight.delay);
    let linear = c.CreateLinearEasingFunction()?;
    let children = flight.root.Children()?;
    // A pane over the whole stage, all but transparent, its opacity moving
    // a hair every frame, so the compositor redraws the whole stage each
    // frame: without it, the outermost pixels of the strips (the window's
    // left and top edges) were left on screen wherever the window had
    // been as it shrank straight into the icon (recorded, with soft or
    // hard edges alike).
    let sweep = c.CreateSpriteVisual()?;
    sweep.SetBrush(&c.CreateColorBrushWithColor(windows::UI::Color {
        A: 1,
        R: 0,
        G: 0,
        B: 0,
    })?)?;
    sweep.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
    children.InsertAtBottom(&sweep)?;
    let stir = c.CreateScalarKeyFrameAnimation()?;
    stir.InsertKeyFrame(0.0, 1.0)?;
    stir.InsertKeyFrameWithEasingFunction(1.0, 0.98, &linear)?;
    stir.SetDuration(timespan(duration + delay))?;
    sweep.StartAnimation(h!("Opacity"), &stir)?;
    // Kept by the flight: an expression does not keep what it refers to
    // alive.
    let (edges, names) = strips(c, &children, &surface, w, flight.size.cy as usize, &frames[0])?;

    let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
    for (k, name) in names.iter().enumerate() {
        let anim = c.CreateVector3KeyFrameAnimation()?;
        for (j, edges_at) in frames.iter().enumerate().skip(1) {
            anim.InsertKeyFrameWithEasingFunction(
                j as f32 / KEYS as f32,
                edge_vector(&edges_at[k]),
                &linear,
            )?;
        }
        anim.SetDuration(timespan(duration))?;
        anim.SetDelayTime(timespan(delay))?;
        edges.StartAnimation(name, &anim)?;
    }
    // Faded into the icon at the very end, out of it at the start.
    let fade = c.CreateScalarKeyFrameAnimation()?;
    let (first, keys): (f32, [(f32, f32); 2]) = if opening {
        (0.0, [(SHOWN_BY, 1.0), (1.0, 1.0)])
    } else {
        (1.0, [(FADES_FROM, 1.0), (1.0, 0.0)])
    };
    flight.root.SetOpacity(first)?;
    for (t, v) in keys {
        fade.InsertKeyFrameWithEasingFunction(t, v, &linear)?;
    }
    fade.SetDuration(timespan(duration))?;
    fade.SetDelayTime(timespan(delay))?;
    flight.root.StartAnimation(h!("Opacity"), &fade)?;
    batch.End()?;
    let (raw, id) = (notify.0 as isize, flight.id);
    batch.Completed(&TypedEventHandler::<IInspectable, CompositionBatchCompletedEventArgs>::new(
        move |_, _| {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as _)), message, WPARAM(id), LPARAM(1));
            }
            Ok(())
        },
    ))?;
    flight.kept = Some((surface, edges, batch));
    Ok(())
}

/// A click-through, never-activated window above the others, for a
/// flight (hidden until placed).
pub(crate) fn overlay(title: PCWSTR) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let host = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP,
            STAGE_CLASS,
            title,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        if let Err(e) = SetLayeredWindowAttributes(host, COLORREF(0), 255, LWA_ALPHA) {
            let _ = DestroyWindow(host);
            return Err(e);
        }
        Ok(host)
    }
}

/// The size of `window` as its thumbnail has it (its visible frame).
pub(crate) fn source_size(dest: HWND, window: HWND) -> Option<SIZE> {
    unsafe {
        let thumb = DwmRegisterThumbnail(dest, window).ok()?;
        let size = DwmQueryThumbnailSourceSize(thumb).ok();
        let _ = DwmUnregisterThumbnail(thumb);
        size
    }
}

/// Windows shrink straight into their icon instead of pouring into it
/// (`dock.minimize_effect = "scale"`).
static STRAIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_straight(on: bool) {
    STRAIGHT.store(on, Ordering::Relaxed);
}

/// The lowest of Taskless's bars and docks in the stacking order (0: none
/// known), set by the app before a flight or a copy is placed.
static FLOOR: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Keep flight windows below the bars and docks so a maximized copy never
/// covers the dock. The genie passes behind the glass on its way to and
/// from the icon.
pub fn set_floor(window: Option<HWND>) {
    FLOOR.store(window.map_or(0, |w| w.0 as isize), Ordering::SeqCst);
}

pub(crate) fn floor() -> HWND {
    match FLOOR.load(Ordering::SeqCst) {
        0 => HWND_TOPMOST,
        w => HWND(w as _),
    }
}

/// The window a prepared copy belongs to, and the copy's window, for the
/// window-event callback (see `show_prepared`).
static PREPARED: [std::sync::atomic::AtomicIsize; 2] =
    [std::sync::atomic::AtomicIsize::new(0), std::sync::atomic::AtomicIsize::new(0)];

/// Shows the copy prepared for `window`, if any, the moment it starts
/// minimizing: called from the window-event callback, before anything
/// else (creating the copy then left the screen without the window for
/// 10 to 20 ms, a visible flicker).
pub fn show_prepared(window: HWND) {
    if PREPARED[0].load(Ordering::SeqCst) == window.0 as isize {
        let host = PREPARED[1].load(Ordering::SeqCst);
        if host != 0 {
            unsafe {
                let _ = SetWindowPos(
                    HWND(host as _),
                    Some(floor()),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }
}

/// Hides `window`'s prepared copy again: shown at its minimize click, the
/// window did not minimize.
pub fn hide_prepared(window: HWND) {
    if PREPARED[0].load(Ordering::SeqCst) == window.0 as isize {
        let host = PREPARED[1].load(Ordering::SeqCst);
        if host != 0 {
            unsafe {
                let _ = ShowWindow(HWND(host as _), SW_HIDE);
            }
        }
    }
}

/// A copy of a window in its place: its DWM thumbnail in a click-through
/// window exactly over its visible frame. Prepared (hidden) while the
/// window is in front, shown the moment it minimizes, dropped once the
/// genie covers it.
pub struct Hold {
    pub window: HWND,
    host: HWND,
    thumb: isize,
    pub frame: RECT,
}

impl Hold {
    /// Needs `Flights::new` first (the window class).
    pub fn new(window: HWND, frame: RECT) -> Result<Self> {
        let host = overlay(w!("Taskless flight copy"))?;
        let thumb = match unsafe { DwmRegisterThumbnail(host, window) } {
            Ok(t) => t,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(host);
                }
                return Err(e);
            }
        };
        let mut hold = Self {
            window,
            host,
            thumb,
            frame: RECT::default(),
        };
        hold.place(frame);
        PREPARED[1].store(host.0 as isize, Ordering::SeqCst);
        PREPARED[0].store(window.0 as isize, Ordering::SeqCst);
        Ok(hold)
    }

    /// Follow the visible frame while preserving the thumbnail's native
    /// size. A slightly wider frame would stretch the copy during the swap.
    pub fn place(&mut self, frame: RECT) {
        // Where the window is now, if Windows says (not minimized).
        let mut now = RECT::default();
        let frame = if unsafe { !IsIconic(self.window).as_bool() }
            && unsafe {
                DwmGetWindowAttribute(
                    self.window,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut now as *mut RECT).cast(),
                    size_of::<RECT>() as u32,
                )
            }
            .is_ok()
            && now.right > now.left
        {
            now
        } else {
            frame
        };
        self.frame = frame;
        let (w, h) = match self.size() {
            Some(s) if s.cx > 0 && s.cy > 0 => (s.cx, s.cy),
            _ => (frame.right - frame.left, frame.bottom - frame.top),
        };
        // Centred in the frame: what the thumbnail leaves out is an even
        // margin around it (measured on File Explorer's: 10 px each side,
        // 6 top and bottom).
        let at = centred_in(frame, SIZE { cx: w, cy: h });
        unsafe {
            let _ = SetWindowPos(self.host, Some(floor()), at.left, at.top, w, h, SWP_NOACTIVATE);
        }
        let _ = show_thumbnail(self.thumb, rect(0, 0, w, h));
    }

    pub fn show(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.host,
                Some(floor()),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn size(&self) -> Option<SIZE> {
        unsafe { DwmQueryThumbnailSourceSize(self.thumb).ok() }
    }

    /// Taken by a flight: the callback no longer shows it.
    pub fn taken(self) -> Self {
        if PREPARED[1].load(Ordering::SeqCst) == self.host.0 as isize {
            PREPARED[0].store(0, Ordering::SeqCst);
            PREPARED[1].store(0, Ordering::SeqCst);
        }
        self
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if PREPARED[1].load(Ordering::SeqCst) == self.host.0 as isize {
            PREPARED[0].store(0, Ordering::SeqCst);
            PREPARED[1].store(0, Ordering::SeqCst);
        }
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumb);
            let _ = DestroyWindow(self.host);
        }
    }
}

/// Puts a launched window back where it opened (it was kept out of sight
/// while it came out of the dock).
pub fn put_back(window: HWND, rect: RECT) {
    // Asynchronous: moving another app's window waits for its thread,
    // and an app busy (or hung) would hold Taskless up as long. The
    // landed copy stays on top until the window is back (see
    // TIMER_LANDED).
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    if crate::shell::apps::is_elevated(window)
        && crate::shell::elevated::move_window(window, rect.left, rect.top, 0, 0, flags)
    {
        return;
    }
    unsafe {
        let _ = SetWindowPos(window, None, rect.left, rect.top, 0, 0, flags);
    }
}

thread_local! {
    /// The landed copies of always-on-top windows: (window, copy's window).
    static ON_TOP: std::cell::RefCell<Vec<(isize, isize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Raise the landed copy if an always-on-top window could cover it while
/// repainting. This also handles windows that refuse ownership of the copy.
/// Called first in the window-event callback and again after restoration.
/// Returns true if `window` has a landed copy.
pub fn raise_landed(window: HWND) -> bool {
    let raw = window.0 as isize;
    let hosts: Vec<isize> = ON_TOP.with(|o| {
        o.borrow()
            .iter()
            .filter(|&&(w, _)| w == raw)
            .map(|&(_, h)| h)
            .collect()
    });
    for &h in &hosts {
        raise(HWND(h as _));
    }
    !hosts.is_empty()
}

/// Puts a flight's window at the very top, over the bars and docks too.
fn raise(host: HWND) {
    unsafe {
        let _ = SetWindowPos(
            host,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// True if `window` is above `other` in the stacking order.
fn is_above(window: HWND, other: HWND) -> bool {
    let mut w = other;
    for _ in 0..4096 {
        w = match unsafe { GetWindow(w, GW_HWNDPREV) } {
            Ok(w) if !w.is_invalid() => w,
            _ => return false,
        };
        if w == window {
            return true;
        }
    }
    false
}

fn gfx_compositor(root: &ContainerVisual) -> Result<Compositor> {
    root.Compositor()
}

/// The landed copy waits SETTLE_WAIT for the window under it to draw, then
/// fades over SETTLE_FADE.
fn settle(compositor: Result<Compositor>, root: &ContainerVisual) -> Result<()> {
    let c = compositor?;
    let ease = c.CreateCubicBezierEasingFunction(v2(0.2, 0.8), v2(0.2, 1.0))?;
    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
    // Not before the landing swell is over.
    fade.SetDelayTime(timespan(Motion::Windows.unscaled(SETTLE_WAIT).max(LANDING_SWELL)))?;
    fade.SetDuration(timespan(SETTLE_FADE))?;
    root.StartAnimation(h!("Opacity"), &fade)
}

fn fade_out(gfx: &Gfx, root: &ContainerVisual) -> Result<()> {
    let fade = gfx.compositor.CreateScalarKeyFrameAnimation()?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &gfx.ease()?)?;
    fade.SetDuration(timespan(Duration::from_millis(150)))?;
    root.StartAnimation(h!("Opacity"), &fade)
}

/// The swell's centre: the window's, where it lands.
fn swell_centre(flight: &Flight) -> Result<()> {
    let (ox, oy) = flight.origin;
    let p = flight.place;
    flight.root.SetCenterPoint(windows_numerics::Vector3 {
        X: (p.left + p.right) as f32 / 2.0 + flight.shift.0 - ox,
        Y: (p.top + p.bottom) as f32 / 2.0 + flight.shift.1 - oy,
        Z: 0.0,
    })
}

/// The swell's room around a window (screen px), and the stage's margin.
fn swell_margin(place: RECT) -> i32 {
    let size = (place.right - place.left).max(place.bottom - place.top) as f32;
    (size * SWELL / 2.0).ceil() as i32 + 2
}

/// The swell's shape over its length (0 to 1): from nothing up to all of
/// it at `peak`, and back, each way smooth, with no corner at the top or
/// at the end. `kick`: it starts moving at once (a landing's impact)
/// rather than from rest (a breath before setting off).
fn swell_shape(t: f32, peak: f32, kick: bool) -> f32 {
    use std::f32::consts::PI;
    let t = t.clamp(0.0, 1.0);
    if t <= peak {
        let up = (t / peak * PI / 2.0).sin();
        if kick { up } else { up * up }
    } else {
        0.5 * (1.0 + ((t - peak) / (1.0 - peak) * PI).cos())
    }
}

/// The whole copy swells around the window's centre after `delay` and
/// comes back to its size over `length`, at its largest at `peak`.
fn swell(
    gfx: &Gfx,
    flight: &Flight,
    delay: Duration,
    length: Duration,
    peak: f32,
    kick: bool,
) -> Result<()> {
    let c = &gfx.compositor;
    swell_centre(flight)?;
    let scale = |s: f32| windows_numerics::Vector3 { X: s, Y: s, Z: 1.0 };
    // The shape sampled finely, straight between samples.
    let linear = c.CreateLinearEasingFunction()?;
    let anim = c.CreateVector3KeyFrameAnimation()?;
    anim.InsertKeyFrame(0.0, scale(1.0))?;
    for k in 1..=SWELL_STEPS {
        let t = k as f32 / SWELL_STEPS as f32;
        let s = 1.0 + SWELL * swell_shape(t, peak, kick);
        anim.InsertKeyFrameWithEasingFunction(t, scale(s), &linear)?;
    }
    anim.SetDuration(timespan(length))?;
    anim.SetDelayTime(timespan(delay))?;
    flight.root.StartAnimation(h!("Scale"), &anim)
}

/// The window's pixels unchanged at its place, over the strips.
fn sharp_copy(gfx: &Gfx, flight: &Flight) -> Result<()> {
    let Some((surface, _, _)) = &flight.kept else {
        return Ok(());
    };
    let c = &gfx.compositor;
    let brush = c.CreateSurfaceBrushWithSurface(surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    // Smoothed as it swells; at its size, on whole pixels, linear sampling
    // gives the pixels back exactly.
    brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::Linear)?;
    let sprite = c.CreateSpriteVisual()?;
    sprite.SetBrush(&brush)?;
    sprite.SetSize(v2(flight.size.cx as f32, flight.size.cy as f32))?;
    let (ox, oy) = flight.origin;
    sprite.SetOffset(windows_numerics::Vector3 {
        X: flight.place.left as f32 - ox,
        Y: flight.place.top as f32 - oy,
        Z: 0.0,
    })?;
    // Into the sliding container if the genie was shifted: it lands there.
    flight
        .content
        .as_ref()
        .unwrap_or(&flight.root)
        .Children()?
        .InsertAtTop(&sprite)?;
    Ok(())
}

/// Slides the genie by `flight.shift` over the rest of its flight, so it
/// lands where its window's app put the window. Its stage window grows to
/// cover the new place; everything in it moves into one container, which
/// the compositor slides.
fn slide(gfx: &Gfx, flight: &mut Flight) -> Result<()> {
    let c = &gfx.compositor;
    let content = match &flight.content {
        Some(c) => c.clone(),
        None => {
            let mover = c.CreateContainerVisual()?;
            mover.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
            let children = flight.root.Children()?;
            let mut all = Vec::new();
            for v in &children {
                all.push(v);
            }
            children.RemoveAll()?;
            for v in &all {
                mover.Children()?.InsertAtTop(v)?;
            }
            children.InsertAtTop(&mover)?;
            flight.content = Some(mover.clone());
            mover
        }
    };
    // The stage window covers its path and the new place.
    let mut stage = RECT::default();
    unsafe { GetWindowRect(flight.host, &mut stage)? };
    let (dx, dy) = (flight.shift.0 as i32, flight.shift.1 as i32);
    let m = swell_margin(flight.place);
    let target = rect(
        flight.place.left + dx - m,
        flight.place.top + dy - m,
        flight.place.right + dx + m,
        flight.place.bottom + dy + m,
    );
    let grown = rect(
        stage.left.min(target.left),
        stage.top.min(target.top),
        stage.right.max(target.right),
        stage.bottom.max(target.bottom),
    );
    if grown != stage {
        unsafe {
            SetWindowPos(
                flight.host,
                None,
                grown.left,
                grown.top,
                grown.right - grown.left,
                grown.bottom - grown.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )?;
        }
        // What was drawn stays put on screen as the window's corner moves.
        flight.root.SetOffset(windows_numerics::Vector3 {
            X: (flight.origin.0 - grown.left as f32),
            Y: (flight.origin.1 - grown.top as f32),
            Z: 0.0,
        })?;
    }
    // It swells where it now lands.
    swell_centre(flight)?;
    let total = flight.delay + flight.duration;
    let left = flight
        .flying_since
        .map(|t| total.saturating_sub(Motion::Windows.unscaled(t.elapsed())))
        .unwrap_or(total)
        .max(Duration::from_millis(60));
    let anim = c.CreateVector3KeyFrameAnimation()?;
    anim.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
    anim.InsertKeyFrameWithEasingFunction(
        1.0,
        windows_numerics::Vector3 {
            X: flight.shift.0,
            Y: flight.shift.1,
            Z: 0.0,
        },
        &gfx.ease()?,
    )?;
    anim.SetDuration(timespan(left))?;
    content.StartAnimation(h!("Offset"), &anim)
}

/// `size` centred in `frame`.
pub(crate) fn centred_in(frame: RECT, size: SIZE) -> RECT {
    let left = frame.left + ((frame.right - frame.left) - size.cx) / 2;
    let top = frame.top + ((frame.bottom - frame.top) - size.cy) / 2;
    rect(left, top, left + size.cx, top + size.cy)
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn show_thumbnail(thumb: isize, at: RECT) -> Result<()> {
    let props = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
        rcDestination: at,
        opacity: 255,
        fVisible: TRUE,
        ..Default::default()
    };
    unsafe { DwmUpdateThumbnailProperties(thumb, &props) }
}

/// Toggle DWM minimize, restore and maximize animations, including for
/// windows in other processes.
///
/// Changing this setting mid-animation can leave a maximized window blurry
/// and scaled to its restored size. Log each change with its call site.
#[track_caller]
pub fn set_transitions(window: HWND, on: bool) {
    let caller = std::panic::Location::caller();
    thread_local! {
        static LAST: std::cell::RefCell<std::collections::HashMap<isize, bool>> = Default::default();
    }
    let changed = LAST.with(|l| l.borrow_mut().insert(window.0 as isize, on) != Some(on));
    if changed {
        crate::log!(
            "transitions {} for {:?} ({}:{}){}",
            if on { "on" } else { "off" },
            window.0,
            caller.file(),
            caller.line(),
            if unsafe { windows::Win32::UI::WindowsAndMessaging::IsZoomed(window) }.as_bool() { ", maximized" } else { "" }
        );
    }
    if crate::shell::apps::is_elevated(window)
        && crate::shell::elevated::set_transitions(window, on)
    {
        return;
    }
    let off: BOOL = (!on).into();
    unsafe {
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&off as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The genie at progress `p` (0 to 1): the `n + 1` edges of `n`
/// horizontal strips of the window, top to bottom, as the window `from`
/// pours into `to` (below it).
///
/// - A funnel forms over the first 40 %: below the window's upper third
///   its sides curve in towards `to`'s sides.
/// - From 15 % of the way, the strips slide down the funnel into `to`,
///   the lower ones first, each edge as wide as the funnel where it is.
pub fn genie(from: Area, to: Area, p: f32, n: usize) -> Vec<Edge> {
    let (x0, x1, y0, y1) = (from.left, from.right, from.top, from.bottom);
    let (ix0, ix1, iy0, iy1) = (to.left, to.right, to.top, to.bottom);
    let (h, ih) = (y1 - y0, iy1 - iy0);
    let funnel = smooth(p / 0.4);
    // The pour takes most of the time, so it never looks like a jump.
    let slide = smooth((p - 0.15) / 0.85);
    // The funnel's top: a third of the way down the window.
    let neck = y0 + h / 3.0;
    let span = |y: f32| {
        let u = if iy0 > neck {
            ((y - neck) / (iy0 - neck)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let s = smooth(u);
        (
            lerp(x0, lerp(x0, ix0, s), funnel),
            lerp(x1, lerp(x1, ix1, s), funnel),
        )
    };
    // The lower edges lead.
    let lag = 0.5;
    let mut last = f32::MIN;
    (0..=n)
        .map(|k| {
            let v = k as f32 / n as f32;
            let q = (slide * (1.0 + lag) - lag * (1.0 - v)).clamp(0.0, 1.0);
            // Never above the edge before (a window reaching below the
            // icon's top would fold its strips over).
            let y = lerp(y0 + v * h, iy0 + v * ih, smooth(q)).max(last);
            last = y;
            let (left, right) = span(y);
            Edge { left, right, y }
        })
        .collect()
}

/// The simpler effect's keyframes: the window shrinks straight into the
/// icon, keeping its proportions (it ends as big as the icon, centred on
/// it), or grows out of it for an opening.
pub fn scale_keys(place: Area, icon: Area, opening: bool, n: usize, keys: usize) -> Vec<Vec<Edge>> {
    let (w, h) = (place.right - place.left, place.bottom - place.top);
    let (iw, ih) = (icon.right - icon.left, icon.bottom - icon.top);
    let k = (iw / w.max(1.0)).min(ih / h.max(1.0));
    let (cx, cy) = ((icon.left + icon.right) / 2.0, (icon.top + icon.bottom) / 2.0);
    let small = Area {
        left: cx - w * k / 2.0,
        top: cy - h * k / 2.0,
        right: cx + w * k / 2.0,
        bottom: cy + h * k / 2.0,
    };
    (0..=keys)
        .map(|j| {
            let t = j as f32 / keys as f32;
            let s = smooth(if opening { 1.0 - t } else { t });
            let (left, right) = (lerp(place.left, small.left, s), lerp(place.right, small.right, s));
            let (top, bottom) = (lerp(place.top, small.top, s), lerp(place.bottom, small.bottom, s));
            (0..=n)
                .map(|e| Edge {
                    left,
                    right,
                    y: lerp(top, bottom, e as f32 / n as f32),
                })
                .collect()
        })
        .collect()
}

/// The genie's keyframes, `keys + 1` of them, for a minimize, or the same
/// played backwards for an opening.
pub fn pour_keys(place: Area, icon: Area, opening: bool, n: usize, keys: usize) -> Vec<Vec<Edge>> {
    (0..=keys)
        .map(|j| {
            let t = j as f32 / keys as f32;
            genie(place, icon, if opening { 1.0 - t } else { t }, n)
        })
        .collect()
}

/// When the stream's head reaches the icon, as a fraction of the flight
/// (a minimize), from its keyframes.
fn head_arrives(keys: &[Vec<Edge>], icon: Area) -> f32 {
    let mark = icon.top + (icon.bottom - icon.top) * 0.3;
    let j = keys
        .iter()
        .position(|edges| edges.last().is_some_and(|e| e.y >= mark))
        .unwrap_or(keys.len().saturating_sub(1));
    j as f32 / (keys.len().max(2) - 1) as f32
}

/// Debug builds: `TASKLESS_DEMO_FLIGHT_SLOW=<factor>` plays the flights
/// and the dock's answers that much slower (to look at them, or measure
/// their colours on screen).
pub fn time_scale() -> f32 {
    if cfg!(debug_assertions) {
        std::env::var("TASKLESS_DEMO_FLIGHT_SLOW")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0)
    } else {
        1.0
    }
}

/// A DWM thumbnail can omit a small border around a visible frame.
fn fits_frame(frame: RECT, size: SIZE) -> bool {
    let (dw, dh) = (
        frame.right - frame.left - size.cx,
        frame.bottom - frame.top - size.cy,
    );
    (0..=48).contains(&dw) && (0..=48).contains(&dh)
}

fn copy_in_place(frame: RECT, copy: RECT) -> bool {
    let size = SIZE {
        cx: copy.right - copy.left,
        cy: copy.bottom - copy.top,
    };
    fits_frame(frame, size) && centred_in(frame, size) == copy
}

fn flight_size(place: RECT, thumbnail: Option<SIZE>, restoring_maximized: bool) -> SIZE {
    // A minimized window can retain its previous monitor's pixels.
    // Use the new work area for the copy if those pixels no longer fit.
    thumbnail
        .filter(|s| s.cx > 0 && s.cy > 0 && (!restoring_maximized || fits_frame(place, *s)))
        .unwrap_or(SIZE {
            cx: place.right - place.left,
            cy: place.bottom - place.top,
        })
}

struct RestoreTarget {
    place: RECT,
    screen: RECT,
    maximized: bool,
}

impl RestoreTarget {
    fn read(window: HWND) -> Option<Self> {
        use windows::Win32::Graphics::Gdi::*;
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetWindowPlacement(window, &mut placement).ok()?;
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).ok().ok()?;
            let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            Some(Self::new(&placement, info.rcMonitor, info.rcWork, tool))
        }
    }

    fn new(placement: &WINDOWPLACEMENT, screen: RECT, work: RECT, tool: bool) -> Self {
        // Workspace coordinates include the screen's virtual origin.
        // Add only that screen's reserved left/top strips. Tool windows
        // already give screen coordinates.
        let maximized = placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0
            || placement.showCmd == SW_SHOWMAXIMIZED.0 as u32;
        let mut place = placement.rcNormalPosition;
        if maximized {
            place = work;
        } else if !tool {
            let (dx, dy) = (work.left - screen.left, work.top - screen.top);
            place = rect(
                place.left + dx,
                place.top + dy,
                place.right + dx,
                place.bottom + dy,
            );
        }
        Self {
            place,
            screen,
            maximized,
        }
    }

    /// Keep a snapped frame, but never fly back to a monitor the window
    /// left while minimized, even if its thumbnail still fits exactly.
    fn frame(&self, remembered: Option<RECT>) -> Option<RECT> {
        if self.maximized {
            return Some(self.place);
        }
        remembered.filter(|f| {
            f.left < self.screen.right
                && f.right > self.screen.left
                && f.top < self.screen.bottom
                && f.bottom > self.screen.top
        })
    }
}

/// Where a window was before minimizing, in desktop pixels.
pub fn place_before_minimize(window: HWND) -> Option<RECT> {
    Some(RestoreTarget::read(window)?.place)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_origin_uses_each_screens_own_reserved_strips() {
        let primary = rect(0, 0, 2560, 1440);
        let secondary = rect(-1920, 270, 0, 1350);
        let mut p = WINDOWPLACEMENT {
            rcNormalPosition: rect(160, 80, 960, 680),
            ..Default::default()
        };
        let work = rect(0, 38, 2560, 1440);
        assert_eq!(
            RestoreTarget::new(&p, primary, work, false).place,
            rect(160, 118, 960, 718)
        );
        assert_eq!(
            RestoreTarget::new(&p, primary, work, true).place,
            p.rcNormalPosition
        );
        p.rcNormalPosition = rect(-1810, 360, -1010, 960);
        let target = RestoreTarget::new(&p, secondary, secondary, false);
        assert_eq!(target.place, p.rcNormalPosition);
        let inset = rect(-1880, 300, 0, 1350);
        assert_eq!(
            RestoreTarget::new(&p, secondary, inset, false).place,
            rect(-1770, 390, -970, 990)
        );
    }

    #[test]
    fn obsolete_frames_do_not_override_the_restore_monitor() {
        let screen = rect(-1920, 270, 0, 1350);
        let mut p = WINDOWPLACEMENT {
            rcNormalPosition: rect(-1810, 360, -1010, 960),
            ..Default::default()
        };
        let target = RestoreTarget::new(&p, screen, screen, false);
        let snapped = rect(-960, 270, 0, 1350);
        assert_eq!(target.frame(Some(snapped)), Some(snapped));
        assert_eq!(target.frame(Some(rect(0, 38, 960, 1118))), None);
        p.flags = WPF_RESTORETOMAXIMIZED;
        let maximized = RestoreTarget::new(&p, screen, screen, false);
        assert_eq!(maximized.place, screen);
        assert_eq!(maximized.frame(Some(snapped)), Some(screen));
        let old = SIZE { cx: 2560, cy: 1402 };
        assert_eq!(
            flight_size(screen, Some(old), true),
            SIZE { cx: 1920, cy: 1080 }
        );
        assert_eq!(flight_size(snapped, Some(old), false), old);
    }

    #[test]
    fn a_centred_thumbnail_with_a_smaller_border_has_landed() {
        let frame = rect(-1920, 270, 0, 1350);
        let size = SIZE { cx: 1900, cy: 1068 };
        assert_eq!(flight_size(frame, Some(size), true), size);
        assert!(copy_in_place(frame, frame));
        assert!(copy_in_place(frame, rect(-1910, 276, -10, 1344)));
        assert!(!copy_in_place(frame, rect(-1910, 314, -10, 1382)));
        assert!(!copy_in_place(frame, rect(-1800, 390, -120, 1230)));
    }

    #[test]
    fn the_swell_rises_and_comes_back_smoothly() {
        for kick in [true, false] {
            assert_eq!(swell_shape(0.0, 0.3, kick), 0.0);
            assert!((swell_shape(0.3, 0.3, kick) - 1.0).abs() < 1e-6);
            assert!(swell_shape(1.0, 0.3, kick).abs() < 1e-6);
            let mut last = 0.0;
            for k in 1..=300 {
                let t = k as f32 / 1000.0;
                let v = swell_shape(t, 0.3, kick);
                assert!(v >= last - 1e-6, "rises up to the peak");
                last = v;
            }
            for k in 301..=1000 {
                let t = k as f32 / 1000.0;
                let v = swell_shape(t, 0.3, kick);
                assert!(v <= last + 1e-6 && v >= 0.0, "comes back, never below");
                last = v;
            }
            // No corner at the top: just past it, still almost all of it.
            assert!(swell_shape(0.31, 0.3, kick) > 0.99);
        }
        // A landing starts moving at once; a breath from rest.
        assert!(swell_shape(0.01, 0.3, true) > 0.04);
        assert!(swell_shape(0.01, 0.3, false) < 0.01);
    }

    #[test]
    fn the_genie_starts_as_the_window_and_ends_in_the_icon() {
        let window = Area {
            left: 100.0,
            top: 100.0,
            right: 900.0,
            bottom: 700.0,
        };
        let icon = Area {
            left: 1200.0,
            top: 1300.0,
            right: 1250.0,
            bottom: 1350.0,
        };
        let start = genie(window, icon, 0.0, 40);
        assert_eq!(start.len(), 41);
        assert_eq!(start[0].y, 100.0);
        assert_eq!(start[40].y, 700.0);
        assert!(start.iter().all(|e| e.left == 100.0 && e.right == 900.0));
        // Edges never cross, and every edge has some width.
        for p in [0.0, 0.2, 0.4, 0.6, 0.8, 1.0] {
            let edges = genie(window, icon, p, 40);
            for pair in edges.windows(2) {
                assert!(pair[0].y <= pair[1].y, "p {p}");
            }
            assert!(edges.iter().all(|e| e.right - e.left >= 49.0), "p {p}");
        }
        let end = genie(window, icon, 1.0, 40);
        assert_eq!(end[0].y, 1300.0);
        assert_eq!(end[40].y, 1350.0);
        assert!(end.iter().all(|e| e.left == 1200.0 && e.right == 1250.0));
        // Midway, the bottom has narrowed more than the top.
        let mid = genie(window, icon, 0.5, 40);
        let width = |e: &Edge| e.right - e.left;
        assert!(width(&mid[40]) < width(&mid[0]));
    }

    #[test]
    fn the_scale_effect_shrinks_straight_into_the_icon() {
        let window = Area {
            left: 100.0,
            top: 100.0,
            right: 1100.0,
            bottom: 700.0,
        };
        let icon = Area {
            left: 1200.0,
            top: 1300.0,
            right: 1264.0,
            bottom: 1364.0,
        };
        let keys = scale_keys(window, icon, false, 16, 48);
        // Every frame a rectangle, its strips evenly stacked.
        for edges in &keys {
            assert!(edges.windows(2).all(|p| p[0].left == p[1].left && p[1].y > p[0].y));
        }
        // Starts as the window, ends inside the icon in its proportions.
        let (first, last) = (&keys[0], &keys[48]);
        assert_eq!((first[0].left, first[0].y, first[16].y), (100.0, 100.0, 700.0));
        let (w, h) = (last[0].right - last[0].left, last[16].y - last[0].y);
        assert!((w - 64.0).abs() < 0.01 && (w / h - 1000.0 / 600.0).abs() < 0.01);
        assert!(last[0].left >= icon.left && last[0].right <= icon.right);
        assert!(last[0].y >= icon.top && last[16].y <= icon.bottom);
        // An opening is the same played backwards.
        let open = scale_keys(window, icon, true, 16, 48);
        assert_eq!(open[0][3].y, keys[48][3].y);
        assert_eq!(open[48][3].y, keys[0][3].y);
    }

    #[test]
    fn the_pour_keys_stay_sound_both_ways_and_sideways() {
        let window = Area {
            left: -1700.0,
            top: 400.0,
            right: -600.0,
            bottom: 1100.0,
        };
        // A dock on the other screen: the icon is not below the window.
        let icon = Area {
            left: 1200.0,
            top: 1370.0,
            right: 1250.0,
            bottom: 1420.0,
        };
        for opening in [false, true] {
            let keys = pour_keys(window, icon, opening, 64, 48);
            for edges in &keys {
                for pair in edges.windows(2) {
                    assert!(pair[0].y <= pair[1].y);
                }
                assert!(edges.iter().all(|e| e.right - e.left > 1.0));
            }
            let (first, last) = (&keys[0], &keys[48]);
            let (at_window, at_icon) = if opening { (last, first) } else { (first, last) };
            assert!(at_window.iter().all(|e| (e.left - window.left).abs() < 0.01));
            assert!((at_window[64].y - window.bottom).abs() < 0.01);
            assert!(at_icon.iter().all(|e| (e.left - icon.left).abs() < 0.01));
        }
        // The head reaches the icon before the end.
        let keys = pour_keys(window, icon, false, 64, 48);
        let head = head_arrives(&keys, icon);
        assert!(head > 0.3 && head < 1.0, "{head}");
    }

    #[test]
    fn a_window_over_the_icon_does_not_fold() {
        let window = Area {
            left: 0.0,
            top: 40.0,
            right: 2560.0,
            bottom: 1440.0,
        };
        let icon = Area {
            left: 1200.0,
            top: 1370.0,
            right: 1250.0,
            bottom: 1420.0,
        };
        for p in [0.1, 0.3, 0.5, 0.7, 0.9] {
            let edges = genie(window, icon, p, 64);
            for pair in edges.windows(2) {
                assert!(pair[0].y <= pair[1].y, "p {p}");
            }
        }
    }
}
