//! Alt+Space belongs to Windows again as soon as the switch is turned off.
use super::{App, Outcome, SURFACE_CLASS, TIMER_START_GONE, apps, win, x_lparam, y_lparam};
use crate::search::{Command, Item, Panel};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

pub(super) const HOTKEY: usize = 0x5453;

impl App {
    pub(super) fn set_search_shortcut(&mut self, enabled: bool) {
        if enabled == self.search_hotkey {
            return;
        }
        if enabled {
            self.search_hotkey = unsafe {
                RegisterHotKey(
                    Some(self.host),
                    HOTKEY as i32,
                    MOD_ALT | MOD_NOREPEAT,
                    VK_SPACE.0 as u32,
                )
            }
            .is_ok();
            if self.search_hotkey {
                crate::log!("search: Alt+Space registered");
            } else {
                crate::log!("search: Alt+Space unavailable, keeping Start menu command");
            }
        } else {
            unsafe {
                let _ = UnregisterHotKey(Some(self.host), HOTKEY as i32);
            }
            self.search_hotkey = false;
        }
    }

    pub(super) fn toggle_search(&mut self) {
        if self.search.is_some() {
            self.close_search(true);
            return;
        }
        // A Start submenu can itself have Start as its return window.
        // Keep the original application across the whole chain.
        let mut previous = unsafe { GetForegroundWindow() };
        if let Some((menu, _)) = &self.menu
            && menu.hwnd == previous
        {
            previous = menu.previous;
        }
        if let Some(start) = &self.start
            && start.hwnd == previous
        {
            previous = start.previous;
        }
        if let Some(hw) = &self.hardware
            && hw.hwnd == previous
        {
            previous = hw.previous;
        }
        if let Some(cal) = &self.calendar
            && cal.hwnd == previous
        {
            previous = cal.previous;
        }
        self.close_menu(false);
        self.close_control();
        self.close_hardware(false);
        self.close_calendar(false);
        self.close_peek();
        self.close_start(false);
        if let Err(e) = self.open_search(previous) {
            crate::log!("search: unable to open ({e})");
        }
    }

    fn open_search(&mut self, previous: HWND) -> Result<()> {
        let mut at = POINT::default();
        unsafe {
            GetCursorPos(&mut at)?;
        }
        let screens = win::monitors();
        let here = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
        let mut monitor = screens
            .iter()
            .find(|m| m.handle == here)
            .or(screens.first());
        let mut focus = true;
        if cfg!(debug_assertions)
            && let Ok(screen) = std::env::var("TASKLESS_DEMO_SEARCH")
        {
            focus = false;
            monitor = screens
                .iter()
                .find(|m| m.primary == (screen == "0"))
                .or(monitor);
            if let Some(m) = monitor {
                at = POINT {
                    x: m.work.left + 5,
                    y: m.work.top + 5,
                };
            }
        }
        let Some(monitor) = monitor else {
            return Ok(());
        };
        let mut panel = Panel::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            self.lang,
            monitor,
            previous,
            self.start_icons.clone(),
        )?;
        let preferred = self
            .start_recent()
            .into_iter()
            .chain(self.start_pinned())
            .collect();
        panel.set_apps(&self.gfx, preferred, &self.start_apps)?;
        panel.show(&self.gfx, focus)?;
        if crate::gfx::GlassStyle::parse(&self.config.dock.glass)
            == crate::gfx::GlassStyle::Refraction
            && let Err(e) = panel.refract(&self.gfx, monitor)
        {
            crate::log!("search: frosted backdrop fallback ({e})");
        }
        self.start_files_query.clear();
        self.search = Some(panel);
        self.load_start_apps(at);
        Ok(())
    }

    pub(super) fn close_search(&mut self, restore: bool) {
        let Some(mut panel) = self.search.take() else {
            return;
        };
        if restore && !panel.previous.is_invalid() && unsafe { GetForegroundWindow() } == panel.hwnd
        {
            unsafe {
                let _ = SetForegroundWindow(panel.previous);
            }
        }
        if panel.begin_close(&self.gfx).is_ok() {
            self.closing_searches.push(panel);
            unsafe {
                SetTimer(
                    Some(self.host),
                    TIMER_START_GONE,
                    crate::motion::Motion::Start.wait(crate::start::CLOSE_MS as u64) + 30,
                    None,
                );
            }
        }
    }

    fn run_result(&mut self, item: Item, location: bool) {
        if let Item::Answer(value) = &item {
            if self
                .search
                .as_mut()
                .is_some_and(|p| p.copy(&self.gfx, value))
            {
                self.close_search(true);
            }
            return;
        }
        self.close_search(false);
        match item {
            Item::App(app) => self.start_action(crate::start::Action::Launch(app)),
            Item::File(file) if location => {
                let path = file.path.replace('/', "\\");
                let _ = apps::try_launch_with("explorer.exe", &format!("/select,\"{path}\""));
            }
            Item::File(file) => {
                self.launch_in_background(file.name, String::new(), file.path, false)
            }
            Item::Command(_, _, Command::Settings) => self.open_settings(
                crate::settings_model::Section::General,
                !(cfg!(debug_assertions) && std::env::var_os("TASKLESS_DEMO_SEARCH").is_some()),
            ),
            Item::Command(name, _, Command::Launch(target)) => {
                self.launch_in_background(name.into(), String::new(), target.into(), false)
            }
            Item::Answer(_) => unreachable!(),
        }
    }

    pub(super) fn handle_search(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let panel = self.search.as_mut()?;
        let point = (x_lparam(lp), y_lparam(lp));
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
        let ctrl = || down(VK_CONTROL) && !down(VK_MENU);
        let done = Some(Outcome::Done(LRESULT(0)));
        let result = match msg {
            WM_TIMER if wp.0 == crate::search::TIMER_REGION => {
                panel.trim_region();
                return done;
            }
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_ACTIVATE as isize))),
            WM_CHAR => panel.character(&self.gfx, wp.0 as u16),
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(wp.0 as u16);
                match key {
                    VK_ESCAPE => {
                        self.close_search(true);
                        return done;
                    }
                    VK_RETURN => {
                        if let Some(item) = panel.selected() {
                            self.run_result(item, ctrl());
                        }
                        return done;
                    }
                    _ => panel.key(&self.gfx, key, ctrl(), down(VK_SHIFT)),
                }
            }
            WM_MOUSEMOVE => panel.mouse_move(&self.gfx, point),
            WM_MOUSEWHEEL => panel.wheel(&self.gfx, (wp.0 >> 16) as i16),
            WM_LBUTTONDOWN => panel.mouse_down(&self.gfx, point, down(VK_SHIFT)),
            WM_LBUTTONUP => {
                if let Some(item) = panel.mouse_up(point) {
                    self.run_result(item, ctrl());
                }
                return done;
            }
            WM_CAPTURECHANGED => {
                panel.cancel_drag();
                return done;
            }
            WM_ACTIVATE if wp.0 & 0xffff == WA_INACTIVE as usize => {
                self.close_search(false);
                return done;
            }
            WM_CLOSE => {
                self.close_search(true);
                return done;
            }
            _ => return None,
        };
        if let Err(e) = result {
            crate::log!("search: {e}");
        }
        if matches!(msg, WM_KEYDOWN | WM_CHAR | WM_LBUTTONDOWN) {
            self.search_start_files();
        }
        done
    }
}
