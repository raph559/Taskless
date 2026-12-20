//! Taskless: a lightweight, native replacement for the Windows 11 taskbar.

#![windows_subsystem = "windows"]

mod app;
mod bar_preview;
mod calendar;
mod config;
mod control;
mod dock;
mod dock_layout;
mod dock_model;
mod effects;
mod fade;
mod fly;
mod format;
mod ghost;
mod gfx;
mod hardware;
mod hdr;
mod icon;
mod menu;
mod menu_preview;
mod motion;
mod osd;
mod peek;
mod preview;
mod refraction;
mod search;
mod settings;
mod settings_model;
mod snapshot;
mod start;
mod switch_mockup;
mod switcher;
mod switcher_model;
mod switcher_stills;
mod shell;
#[cfg(debug_assertions)]
mod shot;
mod state;
mod topbar;
mod tray;
mod updater;
mod welcome;
mod win;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MB_ICONERROR, MB_OK, MessageBoxW, PostMessageW, WM_CLOSE,
};
use windows::core::{HSTRING, w};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The tray host helper (see shell::trayhost), started by Taskless
    // itself: nothing else of the app runs in it.
    if let Some(i) = args.iter().position(|a| a == "--tray-host") {
        let arg = |n: usize| args.get(i + n).and_then(|s| s.parse::<i64>().ok());
        let code = shell::trayhost::run(
            arg(1).unwrap_or(0) as isize,
            arg(2).unwrap_or(0) as u32,
            arg(3).unwrap_or(20) as u32,
        );
        std::process::exit(code);
    }
    // `--find-files <query>`: the Start panel's file search alone, its
    // results and time on the console (a check of the search index).
    if let Some(i) = args.iter().position(|a| a == "--find-files") {
        let query = args.get(i + 1).cloned().unwrap_or_default();
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let started = std::time::Instant::now();
        let found = shell::files::search(&query, 8);
        println!("{} found in {} ms", found.len(), started.elapsed().as_millis());
        for f in found {
            println!("{}{}  |  {}", f.name, if f.dir { "\\" } else { "" }, f.folder);
        }
        std::process::exit(0);
    }
    // The outputs and the apps' volumes, read only (`taskless
    // --sound-report`).
    if args.iter().any(|a| a == "--sound-report") {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for d in shell::mixer::outputs() {
            println!("output {}{} ({:?})", if d.default { "* " } else { "  " }, d.name, d.kind);
        }
        if let Some(m) = shell::mixer::Mixer::open(windows::Win32::Foundation::HWND::default(), 0) {
            // How loud each plays now, three reads apart.
            for _ in 0..3 {
                let peaks: Vec<String> = m.peaks().iter().map(|(k, p)| format!("{} {:.2}", k.rsplit('\\').next().unwrap_or(k), p)).collect();
                println!("peaks: {}", peaks.join(", "));
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            for a in m.apps("System sounds") {
                println!(
                    "app {:<28} {:>3} %{}{}  {}",
                    a.name,
                    (a.level * 100.0).round(),
                    if a.muted { " muted" } else { "" },
                    if a.active { " playing" } else { "" },
                    a.exe
                );
            }
        }
        std::process::exit(0);
    }
    // The screens' brightness, read only (`taskless --brightness-report`).
    if args.iter().any(|a| a == "--brightness-report") {
        let b = shell::brightness::Brightness::start(windows::Win32::Foundation::HWND::default(), 0);
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if let Some(screens) = b.latest() {
                for s in screens {
                    println!("{}{}: {:.0} %", s.name, if s.primary { " (primary)" } else { "" }, s.level * 100.0);
                }
                break;
            }
        }
        std::process::exit(0);
    }
    // The screens, Explorer's taskbars and the desktop's icons, read only
    // (`taskless --desktop-report`).
    if args.iter().any(|a| a == "--desktop-report") {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        for m in win::monitors() {
            println!("screen {} {:?} work {:?} scale {}", m.name, m.rect, m.work, m.scale);
        }
        for h in shell::taskbar::windows() {
            let shown = unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h) }.as_bool();
            println!("taskbar {} {}", shell::taskbar::class_of(h), if shown { "shown" } else { "hidden" });
        }
        match shell::desktop::report() {
            Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
            Err(e) => println!("no desktop view: {e}"),
        }
        std::process::exit(0);
    }
    // The Bluetooth audio devices, read only (`taskless --bluetooth-report`).
    if args.iter().any(|a| a == "--bluetooth-report") {
        let _ = unsafe { CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        for line in shell::bluetooth::report() {
            println!("  {line}");
        }
        for d in shell::bluetooth::audio_devices() {
            println!("{}{}", d.name, if d.connected { "  (connected)" } else { "" });
        }
        std::process::exit(0);
    }
    // The context menu the Start panel would show for a target, read only
    // (`taskless --context-report <path or shell:AppsFolder\\...>`).
    if let Some(i) = args.iter().position(|a| a == "--context-report") {
        let target = args.get(i + 1).cloned().unwrap_or_default();
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        match shell::context::open(&target, windows::Win32::Foundation::HWND::default()) {
            Some(m) => {
                let (main, more) = shell::context::split(&m.items);
                for (title, items) in [("main", main), ("more options", more)] {
                    println!("== {title}");
                    for item in &items {
                        if item.id == 0 {
                            println!("----");
                        } else {
                            println!("{:>5}  {:<28} {} {}", item.id, item.label, item.verb, item.image.as_ref().map(|(s, _)| format!("[{s} px]")).unwrap_or_default());
                        }
                    }
                }
            }
            None => println!("no context menu for {target}"),
        }
        std::process::exit(0);
    }
    // The admin helper (see shell::elevated), started as administrator by
    // its scheduled task: nothing else of the app runs in it.
    if args.iter().any(|a| a == "--elevated-helper") {
        std::process::exit(shell::elevated::run_helper());
    }
    // When the user enables the admin helper, Windows prompts for
    // elevation. The elevated process installs the helper and exits.
    if args.iter().any(|a| a == "--install-admin-helper") {
        std::process::exit(shell::elevated::run_install());
    }
    #[cfg(debug_assertions)]
    if let Some(i) = args.iter().position(|a| a == "--helper-probe") {
        let hwnd = args.get(i + 1).and_then(|s| s.parse::<isize>().ok()).unwrap_or(0);
        std::process::exit(shell::elevated::probe(hwnd));
    }
    if args.iter().any(|a| a == "--quit" || a == "--restart") {
        quit_running_instance();
        if args.iter().any(|a| a == "--quit") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    // Opens the running Taskless's settings window (or starts Taskless
    // when it is not running).
    if args.iter().any(|a| a == "--settings") && open_running_settings() {
        return;
    }
    if args.iter().any(|a| a == "--restore-taskbar") {
        quit_running_instance();
        let mut state = state::State::load();
        shell::taskbar::restore(!state.taskbar_hidden || state.taskbar_autohide_before);
        state.taskbar_hidden = false;
        state.save();
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // A look at the glass over light and dark pages; runs beside a
        // running Taskless without touching it.
        if let Some(i) = args.iter().position(|a| a == "--glass-preview") {
            let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = preview::run(seconds) {
                win::log(&format!("glass preview: {e}"));
            }
            return;
        }
        // The top bar's capsule styles side by side (same conditions).
        if let Some(i) = args.iter().position(|a| a == "--bar-preview") {
            let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = bar_preview::run(seconds) {
                win::log(&format!("bar preview: {e}"));
            }
            return;
        }
        // The Control Center with made-up data (same conditions).
        if let Some(i) = args.iter().position(|a| a == "--control-preview") {
            let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = control::preview(seconds) {
                win::log(&format!("control preview: {e}"));
            }
            return;
        }
        // The Alt+Tab styles' pictures of the settings window (same
        // conditions).
        if let Some(i) = args.iter().position(|a| a == "--switch-preview") {
            let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = switch_mockup::preview(seconds) {
                win::log(&format!("switch preview: {e}"));
            }
            return;
        }
        // The volume indicator (same conditions).
        if let Some(i) = args.iter().position(|a| a == "--osd-preview") {
            let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = osd::preview(seconds) {
                win::log(&format!("osd preview: {e}"));
            }
            return;
        }
        // Taskless's menus over a dark and a light page (same conditions).
        if let Some(i) = args.iter().position(|a| a == "--menu-preview") {
            let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = menu_preview::run(seconds) {
                win::log(&format!("menu preview: {e}"));
            }
            return;
        }
        // The release preview has no configuration path to write to.
        // Debug builds can also exercise the real save on a scratch file.
        if args.iter().any(|a| a == "--welcome-preview") {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            let result = if cfg!(debug_assertions) && std::env::var_os("TASKLESS_CONFIG").is_some() {
                welcome::first_run(&config::config_path(), false)
            } else {
                welcome::preview()
            };
            if let Err(e) = result {
                win::log(&format!("welcome preview: {e}"));
            }
            return;
        }
        // Debug builds: pictures of a panel, taken out of sight.
        #[cfg(debug_assertions)]
        if let Some(i) = args.iter().position(|a| a == "--shot") {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            });
            if let Err(e) = shot::run(&args[i + 1..]) {
                println!("shot: {e}");
                std::process::exit(1);
            }
            return;
        }
        let _mutex = CreateMutexW(None, true, w!("Local\\Taskless.Instance"));
        let mut running = GetLastError() == ERROR_ALREADY_EXISTS && !args.iter().any(|a| a == "--diagnose");
        // One that is quitting (no window left, or asked to by --restart)
        // still puts the desktop's icons back: wait for it.
        let restarting = args.iter().any(|a| a == "--restart");
        if running
            && (restarting || (FindWindowW(app::HOST_CLASS, None).is_err() && FindWindowW(welcome::CLASS, None).is_err()))
            && let Ok(mutex) = &_mutex
        {
            running = WaitForSingleObject(*mutex, 8000) == WAIT_TIMEOUT;
        }
        if running {
            if let Ok(dialog) = FindWindowW(welcome::CLASS, None) {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(dialog);
            }
            return;
        }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if args.iter().any(|a| a == "--diagnose") {
            app::diagnose();
            return;
        }
        // Windows.UI.Composition needs a dispatcher queue on the UI thread.
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        });

        win::rotate_log();
        // Apps launched from the dock inherit this folder as their working
        // directory; start them in the user's home, as Explorer does, not
        // wherever Taskless happened to be started from.
        if let Some(home) = std::env::var_os("USERPROFILE") {
            let _ = std::env::set_current_dir(home);
        }
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            fade::show_all();
            app::restore_taskbar_if_hidden();
            win::log(&format!("panic: {info}"));
            default_hook(info);
        }));

        if let Err(e) = app::run() {
            app::restore_taskbar_if_hidden();
            log!("fatal: {e}");
            MessageBoxW(
                None,
                &HSTRING::from(format!("Taskless could not start:\n{e}")),
                w!("Taskless"),
                MB_OK | MB_ICONERROR,
            );
        }
        drop(_queue);
        drop(_mutex);
    }
}

/// Asks a running Taskless to open its settings window, and lets it take
/// the focus (this process was just started by the user, so it may). False
/// if Taskless is not running.
fn open_running_settings() -> bool {
    unsafe {
        let Ok(host) = FindWindowW(app::HOST_CLASS, None) else {
            return false;
        };
        let mut pid = 0;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(host, Some(&mut pid));
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        PostMessageW(Some(host), app::WM_APP_SETTINGS, WPARAM(0), LPARAM(0)).is_ok()
    }
}

fn quit_running_instance() {
    unsafe {
        if let Ok(host) = FindWindowW(app::HOST_CLASS, None).or_else(|_| FindWindowW(welcome::CLASS, None)) {
            let _ = PostMessageW(Some(host), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}
