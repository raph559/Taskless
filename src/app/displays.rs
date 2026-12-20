//! Window placement follows the shell's window events. Only explicit app
//! preferences survive a restart. Positions belong to live windows only.
use super::{
    App, CMD_DISPLAY, CMD_GATHER, TIMER_PLACEMENT, apps, dock_model, placement::Snapshot, win,
};
use crate::{format::Lang, menu::Item, shell::tracker::TrackedWindow};
use std::collections::{BTreeMap, HashMap, HashSet};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) const GATHER_HOTKEY: usize = 0x544c;

struct Screen {
    monitor: win::Monitor,
    id: String,
    model: String,
}

impl Screen {
    fn new(monitor: win::Monitor) -> Self {
        let (id, model) = monitor.display_info();
        Self { monitor, id, model }
    }

    fn label(&self, lang: Lang) -> String {
        let number = self.monitor.number();
        let kind = if lang == Lang::Fr {
            "écran"
        } else {
            "display"
        };
        if self.model == format!("DISPLAY{number}") {
            format!("{kind} {number}")
        } else {
            format!("{kind} {number} · {}", self.model)
        }
    }
}

#[derive(Clone)]
pub(super) struct Command {
    app: String,
    started: u64,
    action: Action,
}

#[derive(Clone)]
enum Action {
    Move(String),
    Prefer(Option<String>),
}

fn saved_key<'a>(prefs: &'a BTreeMap<String, String>, app: &str) -> Option<&'a str> {
    if let Some((key, _)) = prefs.get_key_value(app) {
        return Some(key);
    }
    // Discord and other auto-updating apps can change version directories.
    let path = app.strip_prefix("path:")?;
    prefs
        .keys()
        .find(|k| {
            k.strip_prefix("path:")
                .is_some_and(|p| apps::same_program(p, path))
        })
        .map(String::as_str)
}

#[derive(Debug, PartialEq)]
enum Request<F> {
    Once(String),
    Preferred(String),
    Return(String, F),
}

impl<F> Request<F> {
    fn target(&self) -> &str {
        match self {
            Self::Once(id) | Self::Preferred(id) | Self::Return(id, _) => id,
        }
    }
}

struct History<F> {
    last: Option<(String, F)>,
    request: Option<Request<F>>,
}

impl<F> History<F> {
    fn new(preference: Option<String>) -> Self {
        Self {
            last: None,
            request: preference.map(Request::Preferred),
        }
    }

    fn disconnected(&mut self, present: impl Fn(&str) -> bool) {
        if let Some((id, _)) = &self.last
            && !present(id)
        {
            let (id, frame) = self.last.take().unwrap();
            // The loss of a fallback display must not replace the first
            // destination during a sequence of disconnects.
            self.request.get_or_insert(Request::Return(id, frame));
        }
    }

    fn observe(&mut self, id: &str, frame: F, settling: bool, same: impl Fn(&F, &F) -> bool) {
        if self.request.as_ref().is_some_and(|r| r.target() == id)
            || (!settling
                && self
                    .last
                    .as_ref()
                    .is_some_and(|(prev, old)| prev != id || !same(old, &frame))
                && matches!(
                    self.request,
                    Some(Request::Return(..) | Request::Preferred(_))
                ))
        {
            // Windows has already put it back, or the user has since
            // repositioned it, including with Win+Shift+Arrow.
            self.request = None;
        }
        self.last = Some((id.to_owned(), frame));
    }
}

struct Window {
    app: String,
    started: u64,
    history: History<Snapshot>,
    check_title: bool,
}

impl Window {
    fn matches(&self, w: &TrackedWindow) -> bool {
        self.app == w.key && self.started == w.started
    }
}

#[derive(Default)]
pub(super) struct Workspace {
    screens: Vec<Screen>,
    // Keyed by HWND. A destroy event drops both the old coordinates and
    // any pending move. Recheck the app and process start before use.
    windows: HashMap<isize, Window>,
    dirty: HashSet<isize>,
    dragging: HashSet<isize>,
    settling: bool,
    pub(super) hotkey: bool,
}

impl Workspace {
    /// Two changes less than 600 ms apart produce a single UI rebuild.
    /// Remember a disappearing screen even if it is back by that time.
    pub(super) fn note_disconnect(&mut self) {
        let monitors = win::monitors();
        if !monitors.is_empty() && monitors.len() < self.screens.len() {
            let present: Vec<_> = monitors.iter().map(win::Monitor::display_id).collect();
            for window in self.windows.values_mut() {
                window
                    .history
                    .disconnected(|id| present.iter().any(|s| s == id));
            }
        }
    }

    pub(super) fn update_work_areas(&mut self) {
        for m in win::monitors() {
            if let Some(screen) = self.screens.iter_mut().find(|s| {
                s.monitor.handle == m.handle && s.monitor.rect == m.rect && s.monitor.name == m.name
            }) {
                screen.monitor.work = m.work;
            }
        }
    }

    pub(super) fn unregister(&mut self, host: HWND) {
        if std::mem::take(&mut self.hotkey) {
            unsafe {
                let _ = UnregisterHotKey(Some(host), GATHER_HOTKEY as i32);
            }
        }
    }

    pub(super) fn changed(&mut self, host: HWND) {
        let screens: Vec<_> = win::monitors().into_iter().map(Screen::new).collect();
        if screens.is_empty() {
            return;
        }
        if screens.len() < 2 {
            self.unregister(host);
        } else if !self.hotkey {
            let modifiers = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
            self.hotkey = unsafe {
                RegisterHotKey(
                    Some(host),
                    GATHER_HOTKEY as i32,
                    modifiers,
                    VK_HOME.0 as u32,
                )
            }
            .is_ok();
            if !self.hotkey {
                crate::log!("displays: gather shortcut unavailable, keeping Start menu command");
            }
        }
        for window in self.windows.values_mut() {
            window.check_title = true;
            window
                .history
                .disconnected(|id| screens.iter().any(|s| s.id == id));
        }
        self.screens = screens;
        self.settling = true;
    }

    pub(super) fn changed_layout(&self) -> bool {
        self.settling
    }

    pub(super) fn forget(&mut self, hwnd: HWND) {
        let key = hwnd.0 as isize;
        self.windows.remove(&key);
        self.dirty.remove(&key);
        self.dragging.remove(&key);
    }

    fn screen(&self, hwnd: HWND) -> Option<&Screen> {
        let handle = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        self.screens.iter().find(|s| s.monitor.handle == handle)
    }

    pub(super) fn schedule(&self, host: HWND) {
        if !self.dirty.is_empty() {
            // Let DWM publish the final frame after the app sizes itself.
            unsafe {
                SetTimer(Some(host), TIMER_PLACEMENT, 180, None);
            }
        }
    }

    fn enqueue(&mut self, hwnd: HWND, host: HWND) {
        if self.dirty.insert(hwnd.0 as isize) {
            self.schedule(host);
        }
    }

    fn register(&mut self, w: &TrackedWindow, preference: Option<String>, opening: bool) {
        self.windows.insert(
            w.hwnd.0 as isize,
            Window {
                app: w.key.clone(),
                started: w.started,
                history: History::new(preference),
                check_title: opening,
            },
        );
    }
}

impl App {
    pub(super) fn init_placements(&mut self) {
        self.displays.changed(self.host);
        // Existing windows belong to the desktop as we found it. Starting
        // or updating Taskless must never rearrange them.
        for w in &self.tracker.windows {
            self.displays.register(w, None, false);
        }
        self.settle_placements();
    }

    pub(super) fn settle_placements(&mut self) {
        self.displays
            .dirty
            .extend(self.tracker.windows.iter().map(|w| w.hwnd.0 as isize));
        self.place_pending();
        self.displays.settling = false;
    }

    pub(super) fn placement_event(&mut self, hwnd: HWND, event: u32) {
        let Some(w) = self.tracker.windows.iter().find(|w| w.hwnd == hwnd) else {
            return;
        };
        let key = hwnd.0 as isize;
        match event {
            EVENT_SYSTEM_MOVESIZESTART => {
                self.displays.dragging.insert(key);
                return;
            }
            EVENT_SYSTEM_MOVESIZEEND => {
                self.displays.dragging.remove(&key);
                self.displays.dirty.remove(&key);
            }
            _ => {}
        }
        if !self
            .displays
            .windows
            .get(&key)
            .is_some_and(|known| known.matches(w))
        {
            let prefs = &self.state.preferred_displays;
            let preference = saved_key(prefs, &w.key).map(|key| prefs[key].clone());
            self.displays.register(w, preference, true);
        } else if event == EVENT_SYSTEM_MOVESIZEEND {
            let current = self.displays.windows.get_mut(&key).unwrap();
            current.history.request = None;
            current.check_title = false;
        } else if !matches!(
            event,
            EVENT_SYSTEM_MINIMIZEEND | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED
        ) {
            return;
        }
        self.displays.enqueue(hwnd, self.host);
    }

    fn frozen(&self) -> bool {
        self.pending_rebuild.is_some() || self.scaling.is_some()
    }

    fn in_motion(&self, hwnd: HWND) -> bool {
        self.displays.dragging.contains(&(hwnd.0 as isize))
            || matches!(self.drag, Some(super::Drag::Own { window, .. }) if window == hwnd)
            || self.pre_hidden.contains_key(&(hwnd.0 as isize))
            || self.launch_pending.iter().any(|p| p.window == hwnd)
            || self.flights.as_ref().is_some_and(|f| f.opening(hwnd))
    }

    pub(super) fn observe_foreground(&mut self) {
        let hwnd = unsafe { GetForegroundWindow() };
        let raw = hwnd.0 as isize;
        if self.frozen()
            || self.displays.settling
            || self.displays.dirty.contains(&raw)
            || !self.displays.windows.contains_key(&raw)
            || self.in_motion(hwnd)
        {
            return;
        }
        self.place_window(hwnd, false);
    }

    pub(super) fn place_pending(&mut self) {
        if self.frozen() {
            return;
        }
        for raw in std::mem::take(&mut self.displays.dirty) {
            let hwnd = HWND(raw as _);
            if self.in_motion(hwnd) {
                // Completion of a move, launch or flight schedules another pass.
                self.displays.dirty.insert(raw);
                continue;
            }
            self.place_window(hwnd, true);
            self.remember_frame(hwnd);
        }
    }

    fn place_window(&mut self, hwnd: HWND, allow_move: bool) {
        let raw = hwnd.0 as isize;
        let Some(window) = self.displays.windows.get(&raw) else {
            return;
        };
        if !self
            .tracker
            .windows
            .iter()
            .any(|w| w.hwnd == hwnd && window.matches(w))
        {
            return;
        }
        let Some(screen) = self.displays.screen(hwnd) else {
            return;
        };
        let Some(frame) = Snapshot::capture(hwnd, &screen.monitor) else {
            if allow_move {
                self.move_full_screen(hwnd);
            }
            return;
        };
        if allow_move {
            super::scaling::trace(self.host, hwnd, &screen.monitor);
        }
        let id = screen.id.clone();
        let entry = self.displays.windows.get_mut(&raw).unwrap();
        let history = &mut entry.history;
        let check_title = allow_move && std::mem::take(&mut entry.check_title);
        history.observe(&id, frame, self.displays.settling, Snapshot::same_frame);
        if !allow_move {
            return;
        }
        let destination = history.request.as_ref().and_then(|request| {
            self.displays
                .screens
                .iter()
                .find(|s| s.id == request.target())
                .map(|screen| (request, screen))
        });
        let Some((request, target)) = destination else {
            if check_title && self.clear_landed_title(hwnd) {
                crate::log!("displays: moved {:?} below reserved top bar", hwnd.0);
                // Our own nudge on the fallback display isn't a manual
                // reposition. Keep the saved destination on reconnect.
                if let Some(window) = self.displays.windows.get_mut(&raw)
                    && window.history.request.is_some()
                {
                    window.history.last = None;
                }
                self.displays.enqueue(hwnd, self.host);
            }
            return;
        };
        let current = &history.last.as_ref().unwrap().1;
        let source = match request {
            Request::Return(_, original) if original.same_window_state(current) => original,
            _ => current,
        };
        if source.apply(hwnd, &target.monitor) {
            crate::log!("displays: move {:?} to {}", hwnd.0, target.monitor.name);
            history.request = None;
            // SetWindowPos on another UI thread completes asynchronously.
            // Observe it once, including windows that aren't in front.
            self.displays.enqueue(hwnd, self.host);
        }
    }

    /// A window covering its screen (a borderless game) is no frame to
    /// carry over: it covers the screen asked for instead. The move used
    /// to wait for a frame that never came.
    fn move_full_screen(&mut self, hwnd: HWND) {
        let raw = hwnd.0 as isize;
        let target = self
            .displays
            .windows
            .get(&raw)
            .and_then(|w| w.history.request.as_ref())
            .and_then(|r| self.displays.screens.iter().find(|s| s.id == r.target()))
            .map(|s| s.monitor.clone());
        let Some(target) = target else { return };
        let here = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if here == target.handle || !super::fills_monitor(hwnd, here) || apps::is_restricted(hwnd) {
            return;
        }
        let (w, h) = win::rect_wh(&target.rect);
        let flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        if unsafe { SetWindowPos(hwnd, None, target.rect.left, target.rect.top, w, h, flags) }.is_ok() {
            crate::log!("displays: move full-screen {:?} to {}", hwnd.0, target.name);
            if let Some(window) = self.displays.windows.get_mut(&raw) {
                window.history.request = None;
            }
            self.displays.enqueue(hwnd, self.host);
        }
    }

    fn move_once(&mut self, hwnd: HWND, target: &str) {
        let raw = hwnd.0 as isize;
        if let Some(window) = self.displays.windows.get_mut(&raw) {
            window.history.request = Some(Request::Once(target.to_string()));
            self.displays.enqueue(hwnd, self.host);
        }
    }

    pub(super) fn gather_windows(&mut self) {
        if self.frozen() || self.displays.settling || self.displays.screens.len() < 2 {
            return;
        }
        let Some(primary) = self.displays.screens.iter().find(|s| s.monitor.primary) else {
            return;
        };
        let target = primary.id.clone();
        let windows: Vec<_> = self.tracker.windows.iter().map(|w| w.hwnd).collect();
        for hwnd in windows {
            if !self.tracker.is_parked(hwnd)
                && !self.in_motion(hwnd)
                && (unsafe { IsIconic(hwnd).as_bool() }
                    || self
                        .displays
                        .screen(hwnd)
                        .is_some_and(|s| Snapshot::capture(hwnd, &s.monitor).is_some()))
            {
                self.move_once(hwnd, &target);
            }
        }
    }

    pub(super) fn gather_menu(&self) -> Option<Item> {
        if self.displays.screens.len() < 2 {
            return None;
        }
        let fr = self.lang == Lang::Fr;
        let label = if fr {
            "Réunir les fenêtres"
        } else {
            "Gather windows"
        };
        let mut item = Item::new(CMD_GATHER, label).with_icon('\u{E7F4}');
        if self.displays.hotkey {
            item = item.with_shortcut(if fr {
                "Ctrl+Alt+Maj+Début"
            } else {
                "Ctrl+Alt+Shift+Home"
            });
        }
        Some(item)
    }

    pub(super) fn display_menu(
        &self,
        item: &dock_model::Item,
        items: &mut Vec<Item>,
    ) -> Vec<Command> {
        let mut commands = Vec::new();
        let Some(w) = self
            .tracker
            .windows
            .iter()
            .find(|w| Some(&w.hwnd) == item.windows.first())
        else {
            return commands;
        };
        if self.frozen()
            || self.displays.settling
            || w.key.is_empty()
            || self.tracker.is_parked(w.hwnd)
        {
            return commands;
        }
        let Some(source) = self.displays.screen(w.hwnd) else {
            return commands;
        };
        let fr = self.lang == Lang::Fr;
        let mut add = |title: &str, icon, action| {
            items.push(Item::new(CMD_DISPLAY + commands.len() as u32, title).with_icon(icon));
            commands.push(Command {
                app: w.key.clone(),
                started: w.started,
                action,
            });
        };
        let prefs = &self.state.preferred_displays;
        let saved = saved_key(prefs, &w.key).map(|key| &prefs[key]);
        if !apps::is_elevated(w.hwnd) {
            for target in &self.displays.screens {
                if source.id == target.id {
                    continue;
                }
                let verb = match (fr, item.windows.len() > 1) {
                    (true, false) => "Déplacer vers l’",
                    (true, true) => "Déplacer la dernière fenêtre active vers l’",
                    (false, false) => "Move to ",
                    (false, true) => "Move last active window to ",
                };
                add(
                    &format!("{verb}{}", target.label(self.lang)),
                    '\u{E7F8}',
                    Action::Move(target.id.clone()),
                );
            }
            if self.displays.screens.len() > 1 && saved != Some(&source.id) {
                let text = if fr {
                    "Toujours ouvrir sur l’"
                } else {
                    "Always open on "
                };
                add(
                    &format!("{text}{}", source.label(self.lang)),
                    '\u{E718}',
                    Action::Prefer(Some(source.id.clone())),
                );
            }
        }
        if saved.is_some() {
            add(
                if fr {
                    "Oublier l’écran préféré"
                } else {
                    "Forget preferred display"
                },
                '\u{E77A}',
                Action::Prefer(None),
            );
        }
        if !commands.is_empty() {
            items.push(Item::separator());
        }
        commands
    }

    pub(super) fn display_action(&mut self, hwnd: HWND, command: &Command) {
        if !self
            .tracker
            .windows
            .iter()
            .any(|w| w.hwnd == hwnd && w.key == command.app && w.started == command.started)
        {
            return;
        }
        // A move asked during a display change waits for it to settle (a
        // game changing modes sends one after another); a preference is
        // only written then.
        let busy = self.frozen() || self.displays.settling;
        if busy && !matches!(command.action, Action::Move(_)) {
            crate::log!("displays: {:?} asked while the screens change, ignored", hwnd.0);
            return;
        }
        let present = |id: &str| self.displays.screens.iter().any(|s| s.id == id);
        match &command.action {
            Action::Move(id) if present(id) => self.move_once(hwnd, id),
            Action::Move(_) => (),
            Action::Prefer(preferred) => {
                if preferred.as_ref().is_some_and(|id| !present(id)) {
                    return;
                }
                let prefs = &mut self.state.preferred_displays;
                if let Some(old) = saved_key(prefs, &command.app).map(String::from) {
                    prefs.remove(&old);
                }
                if let Some(id) = preferred {
                    prefs.insert(command.app.clone(), id.clone());
                }
                for (raw, w) in &mut self.displays.windows {
                    if w.app == command.app
                        && (matches!(w.history.request, Some(Request::Preferred(_)))
                            || *raw == hwnd.0 as isize && preferred.is_some())
                    {
                        w.history.request = None;
                    }
                }
                self.state.save();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn initially_on_second() -> History<i32> {
        let mut h = History::new(None);
        h.observe("secondary", 76, false, i32::eq);
        h
    }

    #[test]
    fn replug_preserves_original_frame_even_across_two_fallbacks() {
        let mut h = initially_on_second();
        h.disconnected(|id| id != "secondary");
        h.observe("primary", 38, true, i32::eq);
        h.observe("primary", 38, false, i32::eq);
        h.disconnected(|_| false);
        h.observe("third", 48, true, i32::eq);
        h.observe("third", 42, true, i32::eq);
        assert_eq!(h.request, Some(Request::Return("secondary".into(), 76)));
        h.observe("secondary", 76, true, i32::eq);
        assert!(h.request.is_none());
    }

    #[test]
    fn manual_reposition_on_fallback_cancels_return() {
        let mut h = initially_on_second();
        h.disconnected(|_| false);
        h.observe("primary", 38, true, i32::eq);
        h.observe("primary", 80, false, i32::eq);
        h.observe("primary", 80, true, i32::eq);
        assert!(h.request.is_none());
    }

    #[test]
    fn same_display_at_a_new_position_does_not_trigger_a_move() {
        let mut h = initially_on_second();
        h.disconnected(|id| id == "secondary");
        h.observe("secondary", -1920, true, i32::eq);
        assert!(h.request.is_none());
    }

    #[test]
    fn saved_screen_is_an_opening_choice_and_not_a_lock() {
        let mut h = History::new(Some("secondary".to_owned()));
        h.observe("primary", 32, false, i32::eq);
        assert_eq!(h.request, Some(Request::Preferred("secondary".into())));
        h.observe("secondary", 100, false, i32::eq);
        h.observe("primary", 32, false, i32::eq);
        assert!(h.request.is_none());
    }

    #[test]
    fn one_off_move_takes_priority_over_a_saved_screen() {
        let mut h = initially_on_second();
        h.request = Some(Request::Once("primary".into()));
        h.observe("secondary", 98, false, i32::eq);
        assert_eq!(h.request, Some(Request::Once("primary".into())));
        h.observe("primary", 38, false, i32::eq);
        assert!(h.request.is_none());
    }

    #[test]
    fn saved_app_identity_survives_a_discord_update_but_not_a_different_install() {
        let old = r"path:c:\apps\discord\app-1.0.9274\discord.exe";
        let new = r"path:c:\apps\discord\phoenix-2.0.101652\discord.exe";
        let prefs = [(old.to_owned(), "secondary".to_owned())].into();
        assert_eq!(saved_key(&prefs, new), Some(old));
        assert_eq!(saved_key(&prefs, &new.replace("apps", "other")), None);
        assert_eq!(saved_key(&prefs, "aumid:discord"), None);
    }
}
