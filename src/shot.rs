//! Debug builds: pictures of a panel driven by a script, in a window far
//! from every screen, beside a running Taskless and without its data.
//!
//! `taskless --shot start <step>...`, `--shot settings[:<section>]`
//! (`general-update` shows a simulated available release),
//! `--shot hardware[:cpu|gpu|ram|net]`, or `--shot calendar`.
//! `--shot speeds` times an animation at several speeds. `--shot icons`
//! checks the icon keeper on the real desktop, for five seconds.
//! Steps: `text:<typed>`, `key:[ctrl+][shift+]<name>`, `press:x,y`,
//! `drag:x,y`, `release:x,y`, `move:x,y` (DIPs in the panel), `wheel:<n>`,
//! `wait:<ms>`, `save:<file.bmp>` and `snap:<file.bmp>` (at once, with
//! `TASKLESS_SHOT_SLOW=<speed>` to catch an animation midway). `TASKLESS_PREVIEW_LANG=en` for
//! English.

use crate::config::{Color, Config};
use crate::format::Lang;
use crate::gfx::Gfx;
use crate::shell::apps::StartApp;
use std::time::{Duration, Instant};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const CLASS: PCWSTR = w!("TasklessShot");
const SETTINGS_CLASS: PCWSTR = w!("TasklessShotSettings");

unsafe extern "system" fn plain(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn settings_plain(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE => LRESULT(0),
        WM_NCHITTEST => LRESULT(crate::settings::hit_test(hwnd, lp) as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn pump(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

/// The window as the compositor draws it, over a plain dark blue, or
/// `TASKLESS_SHOT_BG=r,g,b`.
fn save(gfx: &Gfx, window: HWND, path: &str) -> Result<()> {
    let bg: Vec<u32> = std::env::var("TASKLESS_SHOT_BG")
        .ok()
        .map(|v| v.split(',').filter_map(|c| c.trim().parse().ok()).collect())
        .filter(|c: &Vec<u32>| c.len() == 3)
        .unwrap_or_else(|| vec![40, 58, 92]);
    let item: GraphicsCaptureItem = unsafe {
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(window)?
    };
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &gfx.rt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        item.Size()?,
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsBorderRequired(false);
    let _ = session.SetIsCursorCaptureEnabled(false);
    session.StartCapture()?;
    let until = Instant::now() + Duration::from_secs(3);
    let frame = loop {
        pump(30);
        match pool.TryGetNextFrame() {
            Ok(f) => break f,
            Err(e) if Instant::now() > until => return Err(e),
            Err(_) => {}
        }
    };
    let pixels = unsafe {
        let texture: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
        let device = texture.GetDevice()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let mut staging = None;
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                ..desc
            },
            None,
            Some(&mut staging),
        )?;
        let staging = staging.ok_or_else(|| Error::from(E_FAIL))?;
        let context = device.GetImmediateContext()?;
        context.CopyResource(&staging, &texture);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let (w, h) = (desc.Width as usize, desc.Height as usize);
        let mut out = Vec::with_capacity(w * h * 4 + 54);
        let size = (w * h * 4) as u32;
        out.extend_from_slice(b"BM");
        for v in [54 + size, 0, 54, 40, w as u32, (-(h as i32)) as u32, 1 | 32 << 16, 0, size, 0, 0, 0, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for y in 0..h {
            let row = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), w * 4);
            for p in row.as_chunks::<4>().0 {
                let under = 255 - p[3] as u32;
                let over = |c: u8, b: u32| (c as u32 + b * under / 255).min(255) as u8;
                out.extend_from_slice(&[over(p[0], bg[2]), over(p[1], bg[1]), over(p[2], bg[0]), 255]);
            }
        }
        context.Unmap(&staging, 0);
        out
    };
    session.Close()?;
    pool.Close()?;
    std::fs::write(path, pixels).map_err(|_| Error::from(E_FAIL))
}

enum Panel {
    Start(Box<crate::start::StartPanel>),
    Settings(Box<crate::settings::Settings>),
    Hardware(Box<crate::hardware::HardwarePanel>, Box<crate::hardware::Data>),
    Calendar(Box<crate::calendar::CalendarPanel>),
}

pub fn run(args: &[String]) -> Result<()> {
    let what = args.first().map(String::as_str).unwrap_or("start");
    crate::win::OUT_OF_SIGHT.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::win::register_class(CLASS, Some(plain))?;
    crate::win::register_class(SETTINGS_CLASS, Some(settings_plain))?;
    let gfx = Gfx::new(false)?;
    let mut config = Config::default();
    let en = std::env::var("TASKLESS_PREVIEW_LANG").is_ok_and(|l| l.eq_ignore_ascii_case("en"));
    let lang = if en { Lang::En } else { Lang::Fr };
    let app = |name: &str| StartApp {
        name: name.into(),
        target: name.into(),
        icon: String::new(),
    };
    if what == "icons" {
        return icons();
    }
    if what == "speeds" {
        return speeds(&gfx);
    }
    let mut panel = match what.split_once(':').unwrap_or((what, "")) {
        ("start", _) => {
            config.theme.bar_tint = Color::rgba(18, 20, 30, 110);
            let apps = ["Bloc-notes", "Barre de jeu", "Base de données", "Calculatrice", "Calendrier", "Dessin", "Horloge", "Musique", "Photos", "Terminal"];
            Panel::Start(Box::new(crate::start::StartPanel::open(
                &gfx,
                CLASS,
                &config,
                lang,
                POINT { x: 1200, y: 1300 },
                vec![app("Calendrier"), app("Musique")],
                vec![],
                apps.iter().map(|n| app(n)).collect(),
                Default::default(),
                false,
                false,
            )?))
        }
        ("settings", section) => {
            let lower = section.trim().to_ascii_lowercase();
            let (sec, status, focus_updates) = if lower == "general-update" {
                (
                    crate::settings_model::Section::General,
                    crate::updater::UpdateStatus::Available(crate::updater::demo_release(lang)),
                    true,
                )
            } else {
                (
                    crate::settings_model::Section::parse(section)
                        .unwrap_or(crate::settings_model::Section::General),
                    crate::updater::UpdateStatus::Idle,
                    false,
                )
            };
            let mut win = crate::settings::Settings::open(
                &gfx,
                SETTINGS_CLASS,
                &config,
                lang,
                crate::settings::OpenOptions {
                    section: sec,
                    error: None,
                    update_status: status,
                    activate: false,
                },
            )?;
            if focus_updates {
                win.focus_updates(&gfx);
            }
            Panel::Settings(Box::new(win))
        }
        ("hardware", tab) => {
            let kind = match tab.to_ascii_lowercase().as_str() {
                "" | "cpu" => crate::hardware::Kind::Cpu,
                "gpu" => crate::hardware::Kind::Gpu,
                "ram" | "mem" | "memory" => crate::hardware::Kind::Memory,
                "net" | "network" => crate::hardware::Kind::Network,
                _ => return Err(Error::new(E_INVALIDARG, "cpu, gpu, ram, or net")),
            };
            let data = crate::hardware::demo_data(lang);
            let panel = crate::hardware::HardwarePanel::open(
                &gfx,
                CLASS,
                &config,
                lang,
                POINT { x: 600, y: 38 },
                kind,
                &data,
            )?;
            Panel::Hardware(Box::new(panel), Box::new(data))
        }
        ("calendar", _) => {
            let data = crate::calendar::demo_data(lang);
            let panel = crate::calendar::CalendarPanel::open(
                &gfx,
                CLASS,
                &config,
                lang,
                POINT { x: 1840, y: 38 },
                &data,
            )?;
            Panel::Calendar(Box::new(panel))
        }
        _ => return Err(Error::new(E_INVALIDARG, "start, settings, hardware, or calendar")),
    };
    pump(600);
    // `TASKLESS_SHOT_SLOW=<speed>`: animations played that fast, to see
    // them midway with `snap`.
    if let Some(speed) = std::env::var("TASKLESS_SHOT_SLOW").ok().and_then(|v| v.parse().ok()) {
        gfx.set_animation_speed(speed)?;
    }
    for step in &args[1..] {
        let (verb, value) = step.split_once(':').unwrap_or((step, ""));
        let pair = || -> (f32, f32) {
            let mut n = value.split(',').map(|v| v.parse().unwrap_or(0.0));
            (n.next().unwrap_or(0.0), n.next().unwrap_or(0.0))
        };
        match verb {
            "wait" => pump(value.parse().unwrap_or(300)),
            "save" | "snap" => {
                // `snap`: at once, to catch an animation midway.
                if verb == "save" {
                    pump(350);
                }
                let hwnd = match &panel {
                    Panel::Start(p) => p.hwnd,
                    Panel::Settings(p) => p.hwnd,
                    Panel::Hardware(p, _) => p.hwnd,
                    Panel::Calendar(p) => p.hwnd,
                };
                save(&gfx, hwnd, value)?;
                println!("saved {value}");
            }
            "text" => {
                for unit in value.encode_utf16() {
                    match &mut panel {
                        Panel::Start(p) => p.on_char(&gfx, unit)?,
                        Panel::Settings(p) => send(&gfx, (p, &mut config, lang), WM_CHAR, unit as usize, (0.0, 0.0)),
                        Panel::Hardware(..) | Panel::Calendar(..) => {}
                    }
                }
            }
            "key" => {
                let (mut ctrl, mut shift, mut vk) = (false, false, VIRTUAL_KEY(0));
                for part in value.split('+') {
                    match part {
                        "ctrl" => ctrl = true,
                        "shift" => shift = true,
                        "left" => vk = VK_LEFT,
                        "right" => vk = VK_RIGHT,
                        "up" => vk = VK_UP,
                        "down" => vk = VK_DOWN,
                        "home" => vk = VK_HOME,
                        "end" => vk = VK_END,
                        "pgup" | "pageup" => vk = VK_PRIOR,
                        "pgdn" | "pagedown" => vk = VK_NEXT,
                        "back" => vk = VK_BACK,
                        "tab" => vk = VK_TAB,
                        "enter" => vk = VK_RETURN,
                        "space" => vk = VK_SPACE,
                        "esc" => vk = VK_ESCAPE,
                        letter => vk = VIRTUAL_KEY(letter.to_uppercase().bytes().next().unwrap_or(0) as u16),
                    }
                }
                match &mut panel {
                    Panel::Start(p) => {
                        p.on_key(&gfx, vk, ctrl, shift)?;
                    }
                    Panel::Settings(p) => {
                        // The modifiers are read from the keyboard's state.
                        let mut keys = [0u8; 256];
                        keys[VK_CONTROL.0 as usize] = if ctrl { 0x80 } else { 0 };
                        keys[VK_SHIFT.0 as usize] = if shift { 0x80 } else { 0 };
                        unsafe { SetKeyboardState(&keys)? };
                        send(&gfx, (p, &mut config, lang), WM_KEYDOWN, vk.0 as usize, (0.0, 0.0));
                        unsafe { SetKeyboardState(&[0u8; 256])? };
                    }
                    Panel::Hardware(p, data) => {
                        let _ = p.on_key(&gfx, vk, data)?;
                    }
                    Panel::Calendar(p) => {
                        let mut keys = [0u8; 256];
                        keys[VK_SHIFT.0 as usize] = if shift { 0x80 } else { 0 };
                        unsafe { SetKeyboardState(&keys)? };
                        let _ = p.on_key(&gfx, vk)?;
                        unsafe { SetKeyboardState(&[0u8; 256])? };
                    }
                }
            }
            "press" | "drag" | "release" | "move" | "wheel" => match &mut panel {
                Panel::Start(p) => {
                    let (x, _) = p.window_point(pair());
                    match verb {
                        "press" => p.place_caret(&gfx, x, false)?,
                        "drag" => p.place_caret(&gfx, x, true)?,
                        _ => {
                            p.end_selecting();
                        }
                    }
                }
                Panel::Settings(p) => {
                    if verb == "wheel" {
                        let notches = -120 * value.parse::<i32>().unwrap_or(1);
                        send(&gfx, (p, &mut config, lang), WM_MOUSEWHEEL, ((notches as u32) << 16) as usize, (0.0, 0.0));
                    } else {
                        let msg = match verb {
                            "press" => WM_LBUTTONDOWN,
                            "release" => WM_LBUTTONUP,
                            _ => WM_MOUSEMOVE,
                        };
                        send(&gfx, (p, &mut config, lang), msg, 0, pair());
                    }
                }
                Panel::Hardware(p, data) => {
                    if verb != "wheel" {
                        let (x, y) = p.window_point(pair());
                        match verb {
                            "release" => {
                                let _ = p.on_click(&gfx, x, y, data)?;
                            }
                            _ => p.on_mouse_move(&gfx, x, y, data)?,
                        }
                    }
                }
                Panel::Calendar(p) => {
                    if verb == "wheel" {
                        let notches = value.parse::<i32>().unwrap_or(1);
                        let delta: i16 = if notches >= 0 { -120 } else { 120 };
                        for _ in 0..notches.unsigned_abs().min(24) {
                            p.on_wheel(&gfx, delta)?;
                        }
                    } else {
                        let (dx, dy) = pair();
                        let (x, y) = p.window_point(dx, dy);
                        match verb {
                            "release" => {
                                let _ = p.on_click(&gfx, x, y)?;
                            }
                            _ => p.on_mouse_move(&gfx, x, y)?,
                        }
                    }
                }
            },
            _ => println!("unknown step {step}"),
        }
    }
    match panel {
        Panel::Hardware(mut p, _) => p.destroy(),
        Panel::Calendar(mut p) => p.destroy(),
        _ => {}
    }
    Ok(())
}

/// A message as the app would hand it over, its point in DIPs.
/// The icon keeper on the real desktop: a strip is reserved at the top of
/// the last screen, `TASKLESS_SHOT_STRIP` pixels high, then given back.
/// Prints where the icons are at each step. Moves icons for a moment.
fn icons() -> Result<()> {
    use crate::shell::{appbar, desktop};
    let print = |step: &str| {
        println!("== {step}");
        for line in desktop::report().unwrap_or_default() {
            println!("{line}");
        }
    };
    let px = std::env::var("TASKLESS_SHOT_STRIP").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    let monitor = crate::win::monitors().pop().ok_or_else(|| Error::from(E_FAIL))?;
    print("before");
    let mut keeper = desktop::Desktop::start();
    let bar = crate::win::create_host_window(CLASS)?;
    appbar::register(bar, WM_APP);
    appbar::reserve(bar, monitor.rect, appbar::Side::Top, px);
    pump(700);
    print("reserved");
    keeper.check();
    pump(2200);
    print("put back");
    appbar::unregister(bar);
    keeper.hand_back();
    keeper.finish();
    print("given back");
    Ok(())
}

/// How long the compositor takes over a 300 ms animation of a kind, with
/// the general speed and one of its own.
fn speeds(gfx: &Gfx) -> Result<()> {
    use crate::config::Speed;
    use crate::motion::Motion;
    use windows::UI::Composition::CompositionBatchTypes;
    let c = &gfx.compositor;
    for (general, own) in [
        (1.0, Speed::General),
        (2.0, Speed::General),
        (2.0, Speed::Times(0.5)),
        (0.5, Speed::Times(2.0)),
        (1.5, Speed::Times(0.0)),
        (0.0, Speed::Times(1.0)),
    ] {
        let mut config = Config::default();
        config.animations.dock = own;
        let rate = gfx.set_animation_speed(general)?;
        crate::motion::apply(&config, rate);
        let (tx, rx) = std::sync::mpsc::channel();
        let set = c.CreatePropertySet()?;
        set.InsertScalar(h!("X"), 0.0)?;
        let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        let anim = c.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrame(1.0, 1.0)?;
        anim.SetDuration(Motion::Dock.span(300))?;
        let begun = Instant::now();
        set.StartAnimation(h!("X"), &anim)?;
        batch.End()?;
        batch.Completed(&windows::Foundation::TypedEventHandler::new(move |_, _| {
            let _ = tx.send(begun.elapsed());
            Ok(())
        }))?;
        let mut took = None;
        while took.is_none() && begun.elapsed() < Duration::from_secs(4) {
            pump(4);
            took = rx.try_recv().ok();
        }
        println!("general {general}, own {own:?}: {took:?}, timer {} ms", Motion::Dock.wait(300));
    }
    Ok(())
}

/// What it writes goes to `config` and back to the window, not to a file.
fn send(gfx: &Gfx, (p, config, lang): (&mut crate::settings::Settings, &mut Config, Lang), msg: u32, wp: usize, (x, y): (f32, f32)) {
    let s = p.scale();
    let at = ((y * s) as u32) << 16 | (x * s) as u32 & 0xFFFF;
    let (_, action) = p.handle(gfx, msg, WPARAM(wp), LPARAM(at as isize));
    use crate::settings::Action::{CheckUpdates, OpenUpdateUrl, Preview, Reset, Write};
    let (table, key, value) = match action {
        Some(Write { table, key, value } | Preview { table, key, value }) => (table, key, Some(value)),
        Some(Reset { table, key }) => (table, key, None),
        Some(CheckUpdates) => {
            println!("check_updates");
            return;
        }
        Some(OpenUpdateUrl(url)) => {
            println!("open_url = {url}");
            return;
        }
        _ => return,
    };
    println!("{table}.{key} = {value:?}");
    let mut all = toml::Table::try_from(&*config).unwrap_or_default();
    if let Some(section) = all.get_mut(table).and_then(|t| t.as_table_mut()) {
        section.remove(key);
        if let Some(v) = value.and_then(|v| format!("v = {v}").parse::<toml::Table>().ok()).and_then(|mut t| t.remove("v")) {
            section.insert(key.into(), v);
        }
    }
    let (changed, error) = crate::config::parse(&all.to_string());
    *config = changed;
    p.sync(gfx, config, lang, error);
}
