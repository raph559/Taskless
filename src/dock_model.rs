//! What the dock shows, independent of how it is drawn: the Start button,
//! one row of pinned and running apps, recent apps, the trash, and the
//! separators between those sections.

use crate::shell::apps::{AppInfo, Identity, same_program};
use crate::shell::tracker::TrackedWindow;
use crate::state::RecentApp;
use windows::Win32::Foundation::HWND;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Start,
    Pinned,
    Running,
    Recent,
    Trash,
    Separator,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    /// Index among the resolved pins, independent of the displayed order.
    pub pin: Option<usize>,
    /// Unique and stable across rebuilds, so visuals can be reused.
    pub key: String,
    pub app: Option<AppInfo>,
    /// The app's windows, most recently active first.
    pub windows: Vec<HWND>,
    pub active: bool,
}

impl Item {
    fn plain(kind: Kind, key: &str) -> Self {
        Self {
            kind,
            pin: None,
            key: key.into(),
            app: None,
            windows: Vec::new(),
            active: false,
        }
    }

    pub fn running(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn is_icon(&self) -> bool {
        self.kind != Kind::Separator
    }

    fn movable(&self) -> bool {
        matches!(self.kind, Kind::Pinned | Kind::Running)
    }
}

/// Only this contiguous part of the dock can be rearranged. A fast drag
/// over Start or the recents still reaches the first or last app.
fn app_range(items: &[Item]) -> std::ops::Range<usize> {
    let first = items.iter().position(Item::movable).unwrap_or(items.len());
    let len = items[first..].iter().take_while(|i| i.movable()).count();
    first..first + len
}

pub fn app_order(items: &[Item]) -> Vec<String> {
    items[app_range(items)].iter().map(|i| i.key.clone()).collect()
}

/// Keep following the pressed key even if a different app closed or
/// opened while the button was down. Never move a replacement by index.
pub fn drag_order(items: &[Item], key: &str, hit: usize) -> Option<Vec<String>> {
    let range = app_range(items);
    let from = items[range.clone()].iter().position(|i| i.key == key)?;
    let to = hit.clamp(range.start, range.end - 1) - range.start;
    if from == to {
        return None;
    }
    let mut keys = app_order(items);
    let moved = keys.remove(from);
    keys.insert(to, moved);
    Some(keys)
}

/// Reapply the same order on every screen. Closed apps leave no holes.
/// New apps follow in launch order. Outside a drag the config is always
/// authoritative for the order *between* pins, even after a manual edit.
pub fn apply_order(items: &mut [Item], saved: &[String], drag: Option<&[String]>) {
    let order = drag.unwrap_or(saved);
    if order.is_empty() {
        return;
    }
    let range = app_range(items);
    let apps = &mut items[range];
    let rank = |i: &Item| order.iter().position(|k| k == &i.key).unwrap_or(usize::MAX);
    if drag.is_some() {
        apps.sort_by_key(rank);
        return;
    }
    let mut pins: Vec<_> = apps.iter().filter(|i| i.pin.is_some()).map(rank).collect();
    pins.sort_unstable();
    apps.sort_by_key(|i| i.pin.map_or_else(|| rank(i), |p| pins[p]));
}

/// Project the displayed pin order back onto the raw config entries.
/// Paths with unexpanded variables and unresolved shortcuts survive.
pub fn ordered_pins(
    items: &[Item],
    source: &[String],
    resolved: &[(usize, AppInfo)],
) -> Option<Vec<String>> {
    let mut pins = source.to_vec();
    let mut slots = resolved.iter();
    for pin in items.iter().filter_map(|i| i.pin) {
        let destination = slots.next()?.0;
        pins[destination] = source[resolved.get(pin)?.0].clone();
    }
    slots.next().is_none().then_some(pins)
}

/// Keep an open app in its slot when the menu changes its pin status.
/// A recent app being pinned joins the row at its right edge.
pub fn toggle_pin(
    items: &[Item],
    index: usize,
    source: &[String],
    resolved: &[(usize, AppInfo)],
    windows: &[TrackedWindow],
) -> Option<(Vec<String>, Vec<String>)> {
    let item = items.get(index)?;
    let app = item.app.as_ref()?;
    let mut pins = source.to_vec();
    let mut keys = app_order(items);
    if let Some(pin) = item.pin {
        pins.remove(resolved.get(pin)?.0);
        let at = keys.iter().position(|k| k == &item.key)?;
        // Same choice of window as in build(), even for apps whose
        // shortcut and actual windows have different identities.
        let mut group = windows.iter().filter(|w| item.windows.contains(&w.hwnd));
        if let Some(w) = group.clone().find(|w| w.identity.aumid.is_some()).or_else(|| group.next()) {
            keys[at] = format!("run:{}", w.key);
        } else {
            keys.remove(at);
        }
    } else {
        if app.launch.is_empty() || pins.iter().any(|p| p.eq_ignore_ascii_case(&app.launch)) {
            return None;
        }
        let next = items[index + 1..].iter().find_map(|i| i.pin);
        let at = next.and_then(|n| resolved.get(n)).map_or(pins.len(), |p| p.0);
        pins.insert(at, app.launch.clone());
        let key = format!("pin:{}", app.launch.to_lowercase());
        if let Some(k) = keys.iter_mut().find(|k| **k == item.key) {
            *k = key;
        } else {
            keys.push(key);
        }
    }
    Some((pins, keys))
}

pub struct Options {
    pub start_button: bool,
    pub show_recent: bool,
    pub recent_max: usize,
    pub show_trash: bool,
}

pub fn build(
    pinned: &[AppInfo],
    windows: &[TrackedWindow],
    foreground: Option<HWND>,
    recent: &[RecentApp],
    options: &Options,
    describe: &mut dyn FnMut(&TrackedWindow) -> AppInfo,
) -> Vec<Item> {
    let mut items = Vec::new();
    if options.start_button {
        items.push(Item::plain(Kind::Start, "start"));
    }

    let mut claimed = vec![false; windows.len()];
    let take = |matches: &dyn Fn(&TrackedWindow) -> bool, claimed: &mut Vec<bool>| {
        let mut mine: Vec<&TrackedWindow> = Vec::new();
        for (i, w) in windows.iter().enumerate() {
            if !claimed[i] && matches(w) {
                claimed[i] = true;
                mine.push(w);
            }
        }
        mine.sort_by_key(|w| std::cmp::Reverse(w.last_active));
        mine.into_iter().map(|w| w.hwnd).collect::<Vec<_>>()
    };

    for (i, app) in pinned.iter().enumerate() {
        let hwnds = take(
            &|w: &TrackedWindow| app.identity.same_app(&w.identity),
            &mut claimed,
        );
        // Not its place in the key: moved along the dock, an item keeps its
        // visual and slides (a second pin of one app gets its rank).
        let launch = app.launch.to_lowercase();
        let twins = pinned[..i]
            .iter()
            .filter(|a| a.launch.eq_ignore_ascii_case(&app.launch))
            .count();
        let key = if twins == 0 {
            format!("pin:{launch}")
        } else {
            format!("pin:{launch}#{twins}")
        };
        items.push(Item {
            kind: Kind::Pinned,
            pin: Some(i),
            key,
            active: foreground.is_some_and(|f| hwnds.contains(&f)),
            app: Some(app.clone()),
            windows: hwnds,
        });
    }

    // Running apps that are not pinned, grouped by app (same ID or same
    // program, so an app's helper windows join it), in launch order.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, w) in windows.iter().enumerate() {
        if claimed[i] || w.key.is_empty() {
            continue;
        }
        match groups
            .iter_mut()
            .find(|g| g.iter().any(|&j| windows[j].identity.same_app(&w.identity)))
        {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    groups.sort_by_key(|g| {
        g.iter()
            .map(|&i| windows[i].started)
            .min()
            .unwrap_or(u64::MAX)
    });
    let mut running_keys: Vec<String> = Vec::new();
    for g in &groups {
        // Name the group after its window with an explicit app ID, if any.
        let first = g
            .iter()
            .map(|&i| &windows[i])
            .find(|w| w.identity.aumid.is_some())
            .unwrap_or(&windows[g[0]]);
        let mut mine: Vec<&TrackedWindow> = g.iter().map(|&i| &windows[i]).collect();
        mine.sort_by_key(|w| std::cmp::Reverse(w.last_active));
        let hwnds: Vec<HWND> = mine.into_iter().map(|w| w.hwnd).collect();
        for &i in g {
            claimed[i] = true;
            running_keys.push(windows[i].key.clone());
        }
        items.push(Item {
            kind: Kind::Running,
            pin: None,
            key: format!("run:{}", first.key),
            active: foreground.is_some_and(|f| hwnds.contains(&f)),
            app: Some(describe(first)),
            windows: hwnds,
        });
    }

    // Separate Start from the apps. If there are no apps, the next section
    // already supplies a separator.
    if options.start_button && items.len() > 1 {
        items.insert(1, Item::plain(Kind::Separator, "sep:start"));
    }

    if options.show_recent && options.recent_max > 0 {
        // Open or pinned, an app is not recent: by its key, or by its
        // program, which may have moved to another version folder since.
        let program = |r: &RecentApp| identity_from_key(&r.key).and_then(|id| id.exe).unwrap_or_default();
        let same = |r: &RecentApp, exe: &str| same_program(&r.launch, exe) || same_program(&program(r), exe);
        let open = |r: &RecentApp| {
            running_keys.contains(&r.key)
                || windows
                    .iter()
                    .filter(|w| !w.key.is_empty())
                    .any(|w| w.identity.exe.as_deref().is_some_and(|e| same(r, e)))
        };
        let pinned_too = |r: &RecentApp| {
            pinned.iter().any(|p| {
                p.identity.key() == r.key
                    || same(r, &p.launch)
                    || p.identity.exe.as_deref().is_some_and(|e| same(r, e))
            })
        };
        let mut shown: Vec<&RecentApp> = Vec::new();
        for r in recent {
            if shown.len() == options.recent_max {
                break;
            }
            // Two entries of one app (before and after an update): the
            // latest only.
            let twice = shown.iter().any(|s| s.key == r.key || same(r, &s.launch));
            if !open(r) && !pinned_too(r) && !twice {
                shown.push(r);
            }
        }
        if !shown.is_empty() {
            items.push(Item::plain(Kind::Separator, "sep:recent"));
            for r in shown {
                items.push(Item {
                    kind: Kind::Recent,
                    pin: None,
                    key: format!("recent:{}", r.key),
                    app: Some(AppInfo {
                        identity: Identity::default(),
                        name: r.name.clone(),
                        launch: r.launch.clone(),
                        icon: r.icon.clone(),
                    }),
                    windows: Vec::new(),
                    active: false,
                });
            }
        }
    }

    if options.show_trash {
        items.push(Item::plain(Kind::Separator, "sep:trash"));
        items.push(Item::plain(Kind::Trash, "trash"));
    }
    items
}

/// The app whose new window a click on `item` waits for, to bring it out of
/// the dock: the item's own app; for a recent app, the one its key names
/// (a recent entry keeps no identity, and once open the app is a running
/// item with another key); for the Recycle Bin, File Explorer, whose
/// window shows it.
pub fn launch_identity(item: &Item) -> Option<Identity> {
    let id = match item.kind {
        Kind::Trash => crate::shell::apps::explorer_identity(),
        Kind::Recent => identity_from_key(item.key.strip_prefix("recent:")?)?,
        _ => item.app.as_ref()?.identity.clone(),
    };
    (id.aumid.is_some() || id.exe.is_some()).then_some(id)
}

/// The identity a key made by `Identity::key` names.
pub fn identity_from_key(key: &str) -> Option<Identity> {
    if let Some(aumid) = key.strip_prefix("aumid:") {
        return Some(Identity {
            aumid: Some(aumid.to_string()),
            exe: None,
        });
    }
    key.strip_prefix("path:").map(|exe| Identity {
        aumid: None,
        exe: Some(exe.to_string()),
    })
}

/// Whether `window`, identified as `identity`, is the new window of a
/// launch of `app`, which already had the `known` windows.
pub fn is_launched(app: &Identity, known: &[HWND], window: HWND, identity: &Identity) -> bool {
    !known.contains(&window) && app.same_app(identity)
}

/// The window a click on a running item should bring forward: the next one
/// after the active window, so repeated clicks cycle through them.
pub fn next_window(windows: &[HWND], foreground: Option<HWND>) -> Option<HWND> {
    match foreground.and_then(|f| windows.iter().position(|w| *w == f)) {
        Some(i) if windows.len() > 1 => Some(windows[(i + 1) % windows.len()]),
        _ => windows.first().copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hwnd(n: usize) -> HWND {
        HWND(n as *mut _)
    }

    fn app(name: &str, exe: &str) -> AppInfo {
        AppInfo {
            identity: Identity {
                aumid: None,
                exe: Some(exe.into()),
            },
            name: name.into(),
            launch: exe.into(),
            icon: exe.into(),
        }
    }

    fn window(n: usize, exe: &str, last_active: u64) -> TrackedWindow {
        let identity = Identity {
            aumid: None,
            exe: Some(exe.into()),
        };
        TrackedWindow {
            hwnd: hwnd(n),
            key: identity.key(),
            identity,
            minimized: false,
            last_active,
            started: n as u64,
        }
    }

    fn options() -> Options {
        Options {
            start_button: true,
            show_recent: true,
            recent_max: 3,
            show_trash: true,
        }
    }

    fn describe(w: &TrackedWindow) -> AppInfo {
        let exe = w.identity.exe.clone().unwrap_or_default();
        app(&exe, &exe)
    }

    #[test]
    fn a_launch_knows_its_new_window() {
        let terminal = Identity {
            aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
            exe: Some(r"C:\Program Files\WindowsApps\Terminal\WindowsTerminal.exe".into()),
        };
        let explorer = Identity {
            aumid: Some("Microsoft.Windows.Explorer".into()),
            exe: Some(r"C:\Windows\explorer.exe".into()),
        };
        let other = Identity {
            aumid: None,
            exe: Some(r"C:\other.exe".into()),
        };

        // Pinned: its own app, matched whatever the case.
        let mut pinned = Item::plain(Kind::Pinned, "pin:0:x");
        pinned.app = Some(app("Notes", r"c:\notes.exe"));
        let id = launch_identity(&pinned).unwrap();
        let notes = Identity {
            aumid: None,
            exe: Some(r"C:\Notes.exe".into()),
        };
        assert!(is_launched(&id, &[], hwnd(1), &notes));
        assert!(!is_launched(&id, &[], hwnd(1), &other));

        // Recent: the app its key names (the Terminal case: it never
        // matched by the item's key).
        let recent = Item::plain(Kind::Recent, "recent:aumid:microsoft.windowsterminal_8wekyb3d8bbwe!app");
        let id = launch_identity(&recent).unwrap();
        assert!(is_launched(&id, &[], hwnd(2), &terminal));
        assert!(!is_launched(&id, &[], hwnd(2), &explorer));

        // A new window of a running app: not the ones it had.
        assert!(!is_launched(&id, &[hwnd(2)], hwnd(2), &terminal));
        assert!(is_launched(&id, &[hwnd(2)], hwnd(3), &terminal));

        // The Recycle Bin: a new Explorer window, not those already open.
        let trash = Item::plain(Kind::Trash, "trash");
        let id = launch_identity(&trash).unwrap();
        assert!(is_launched(&id, &[hwnd(4)], hwnd(5), &explorer));
        assert!(!is_launched(&id, &[hwnd(4)], hwnd(4), &explorer));
        assert!(!is_launched(&id, &[hwnd(4)], hwnd(5), &other));

        // Nothing to wait for.
        assert!(launch_identity(&Item::plain(Kind::Start, "start")).is_none());
        assert!(launch_identity(&Item::plain(Kind::Recent, "recent:")).is_none());
    }

    fn kinds(items: &[Item]) -> Vec<Kind> {
        items.iter().map(|i| i.kind).collect()
    }

    #[test]
    fn every_app_can_cross_the_row_without_changing_pin_status() {
        let pins = [app("Files", "files"), app("Settings", "settings")];
        let source = ["%windir%/files".into(), "unresolved".into(), "settings".into()];
        let resolved = [(0, pins[0].clone()), (2, pins[1].clone())];
        let windows = [window(1, "chat", 1), window(2, "player", 2), window(3, "chat", 3)];
        let recent = [RecentApp { key: "path:old".into(), ..Default::default() }];
        let make = |pins: &[AppInfo]| {
            build(pins, &windows, Some(hwnd(3)), &recent, &options(), &mut describe)
        };
        let items = make(&pins);
        assert_eq!(app_range(&items), 2..6);
        assert_eq!(items[7].kind, Kind::Recent);
        for from in 0..items.len() {
            for hit in 0..items.len() {
                let move_to = hit.clamp(2, 5);
                let order = drag_order(&items, &items[from].key, hit);
                if !(2..6).contains(&from) || move_to == from {
                    assert_eq!(order, None);
                    continue;
                }
                let order = order.unwrap();
                let mut expected = items.clone();
                let moved = expected.remove(from);
                expected.insert(move_to, moved);
                let mut preview = items.clone();
                apply_order(&mut preview, &[], Some(&order));
                assert_eq!(preview, expected, "drag {from} to {hit}");
                let saved = ordered_pins(&preview, &source, &resolved).unwrap();
                assert_eq!(saved[1], "unresolved");
                let mut next = pins.clone();
                if expected.iter().find_map(|i| i.pin) == Some(1) {
                    next.swap(0, 1);
                    assert_eq!(saved, ["settings", "unresolved", "%windir%/files"]);
                } else {
                    assert_eq!(saved, source);
                }
                let mut restarted = make(&next);
                apply_order(&mut restarted, &order, None);
                assert_eq!(app_order(&restarted), order);
                assert_eq!(kinds(&restarted), kinds(&expected));
            }
        }
    }

    #[test]
    fn mixed_order_tracks_keys_across_windows_and_respects_manual_pin_order() {
        let mut pins = [app("A", "a"), app("B", "b")];
        let initial = [window(1, "x", 1), window(2, "y", 2)];
        let items = build(&pins, &initial, None, &[], &options(), &mut describe);
        let order = drag_order(&items, "pin:b", 4).unwrap();
        assert_eq!(order, ["pin:a", "run:path:x", "pin:b", "run:path:y"]);

        let now = [window(2, "y", 3), window(3, "z", 4)];
        let mut items = build(&pins, &now, Some(hwnd(2)), &[], &options(), &mut describe);
        apply_order(&mut items, &order, None);
        assert_eq!(app_order(&items), ["pin:a", "pin:b", "run:path:y", "run:path:z"]);
        assert!(items[4].active);
        assert_eq!(drag_order(&items, "run:path:x", 2), None);

        pins.swap(0, 1);
        let mut items = build(&pins, &initial, None, &[], &options(), &mut describe);
        apply_order(&mut items, &order, None);
        assert_eq!(app_order(&items), ["pin:b", "run:path:x", "pin:a", "run:path:y"]);
    }

    #[test]
    fn menu_pin_and_unpin_keep_the_open_app_in_place() {
        let mut chat = window(1, "chat", 1);
        chat.identity.aumid = Some("Chat.App".into());
        chat.key = chat.identity.key();
        let windows = [chat, window(2, "player", 2)];
        let pins = [app("Files", "files"), app("Settings", "settings")];
        let mut items = build(&pins, &windows, None, &[], &options(), &mut describe);
        let order = drag_order(&items, "run:aumid:chat.app", 3).unwrap();
        apply_order(&mut items, &order, None);
        let source = ["files".into(), "missing".into(), "settings".into()];
        let resolved = [(0, pins[0].clone()), (2, pins[1].clone())];
        let (saved, mixed) = toggle_pin(&items, 3, &source, &resolved, &windows).unwrap();
        assert_eq!(saved, ["files", "missing", "chat", "settings"]);
        assert_eq!(mixed, ["pin:files", "pin:chat", "pin:settings", "run:path:player"]);

        let pins = [pins[0].clone(), app("Chat", "chat"), pins[1].clone()];
        let resolved = [(0, pins[0].clone()), (2, pins[1].clone()), (3, pins[2].clone())];
        let mut items = build(&pins, &windows, None, &[], &options(), &mut describe);
        apply_order(&mut items, &mixed, None);
        assert_eq!(items[3].windows, [hwnd(1)]);
        let restored = toggle_pin(&items, 3, &saved, &resolved, &windows).unwrap();
        assert_eq!(restored, (source.to_vec(), order));
    }

    #[test]
    fn running_apps_reorder_without_start_or_pins() {
        let opts = Options { start_button: false, ..options() };
        let windows = [window(1, "a", 1), window(2, "b", 2)];
        let mut items = build(&[], &windows, None, &[], &opts, &mut describe);
        let order = drag_order(&items, "run:path:a", 1).unwrap();
        apply_order(&mut items, &order, None);
        assert_eq!(app_order(&items), ["run:path:b", "run:path:a"]);
        assert_eq!(ordered_pins(&items, &[], &[]), Some(Vec::new()));
        assert_eq!(drag_order(&[], "run:path:a", 1), None);
    }

    #[test]
    fn running_windows_join_their_pinned_app() {
        let pinned = [
            app("Chrome", "c:\\chrome.exe"),
            app("Steam", "c:\\steam.exe"),
        ];
        let windows = [
            window(1, "C:\\Chrome.exe", 5),
            window(2, "c:\\chrome.exe", 9),
        ];
        let items = build(
            &pinned,
            &windows,
            Some(hwnd(2)),
            &[],
            &options(),
            &mut describe,
        );
        assert_eq!(
            kinds(&items),
            [
                Kind::Start,
                Kind::Separator,
                Kind::Pinned,
                Kind::Pinned,
                Kind::Separator,
                Kind::Trash
            ]
        );
        assert_eq!(
            items[2].windows,
            [hwnd(2), hwnd(1)],
            "most recently active first"
        );
        assert!(items[2].active);
        assert!(!items[3].running());
    }

    #[test]
    fn unpinned_apps_follow_pinned_ones_grouped() {
        let pinned = [app("Chrome", "c:\\chrome.exe")];
        let windows = [
            window(1, "c:\\blender.exe", 1),
            window(2, "c:\\vlc.exe", 2),
            window(3, "c:\\blender.exe", 3),
        ];
        let items = build(&pinned, &windows, None, &[], &options(), &mut describe);
        let running: Vec<_> = items.iter().filter(|i| i.kind == Kind::Running).collect();
        assert_eq!(running.len(), 2);
        assert_eq!(running[0].key, "run:path:c:\\blender.exe");
        assert_eq!(running[0].windows, [hwnd(3), hwnd(1)]);
    }

    #[test]
    fn helper_windows_join_their_app() {
        let steam = r"c:\steam\steam.exe";
        let mut main = window(1, steam, 5);
        main.identity.aumid = Some("Valve.Steam.Client".into());
        main.key = main.identity.key();
        let legacy = window(2, steam, 3);
        let items = build(&[], &[main, legacy], None, &[], &options(), &mut describe);
        let running: Vec<_> = items.iter().filter(|i| i.kind == Kind::Running).collect();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].key, "run:aumid:valve.steam.client");
        assert_eq!(running[0].windows, [hwnd(1), hwnd(2)]);
    }

    #[test]
    fn running_apps_keep_launch_order() {
        let mut late = window(1, "c:\\late.exe", 9);
        late.started = 500;
        let mut early = window(2, "c:\\early.exe", 1);
        early.started = 100;
        let items = build(&[], &[late, early], None, &[], &options(), &mut describe);
        let running: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Kind::Running)
            .map(|i| i.key.as_str())
            .collect();
        assert_eq!(running, ["run:path:c:\\early.exe", "run:path:c:\\late.exe"]);
    }

    #[test]
    fn recent_skips_running_and_pinned_and_respects_max() {
        let pinned = [app("Chrome", "c:\\chrome.exe")];
        let windows = [window(1, "c:\\vlc.exe", 1)];
        let recent: Vec<RecentApp> = [
            "c:\\vlc.exe",
            "c:\\chrome.exe",
            "c:\\a.exe",
            "c:\\b.exe",
            "c:\\c.exe",
        ]
        .iter()
        .map(|e| RecentApp {
            key: format!("path:{e}"),
            name: e.to_string(),
            launch: e.to_string(),
            icon: e.to_string(),
        })
        .collect();
        let mut o = options();
        o.recent_max = 2;
        let items = build(&pinned, &windows, None, &recent, &o, &mut describe);
        let shown: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Kind::Recent)
            .map(|i| i.key.as_str())
            .collect();
        assert_eq!(shown, ["recent:path:c:\\a.exe", "recent:path:c:\\b.exe"]);
    }

    #[test]
    fn an_updated_app_is_not_recent_while_open() {
        let old = r"c:\users\me\appdata\local\discord\app-1.0.9274\discord.exe";
        let new = r"c:\users\me\appdata\local\discord\phoenix-2.0.101652\discord.exe";
        let entry = |e: &str| RecentApp {
            key: format!("path:{e}"),
            name: "Discord".into(),
            launch: e.to_string(),
            icon: e.to_string(),
        };
        let recent = [entry(old), entry(r"c:\a.exe")];
        let shown = |windows: &[TrackedWindow], recent: &[RecentApp]| -> Vec<String> {
            build(&[], windows, None, recent, &options(), &mut describe)
                .into_iter()
                .filter(|i| i.kind == Kind::Recent)
                .map(|i| i.key)
                .collect()
        };
        // The new Discord open: the old entry is not shown.
        assert_eq!(shown(&[window(1, new, 1)], &recent), ["recent:path:c:\\a.exe"]);
        // Closed, the two entries of one app show once, the latest.
        let both = [entry(new), entry(old), entry(r"c:\a.exe")];
        assert_eq!(
            shown(&[], &both),
            [format!("recent:path:{new}"), "recent:path:c:\\a.exe".to_string()]
        );
    }

    #[test]
    fn an_app_pinned_by_its_launcher_shows_once() {
        let pinned = [app("Chat", r"c:\u\chat\chat.exe")];
        let exe = r"c:\u\chat\app-1.0.9275\chat.exe";
        let recent = [RecentApp {
            key: format!("path:{exe}"),
            name: "Chat".into(),
            launch: exe.into(),
            icon: exe.into(),
        }];
        let apps = |windows: &[TrackedWindow]| -> Vec<(Kind, usize)> {
            build(&pinned, windows, None, &recent, &options(), &mut describe)
                .into_iter()
                .filter(|i| matches!(i.kind, Kind::Pinned | Kind::Running | Kind::Recent))
                .map(|i| (i.kind, i.windows.len()))
                .collect()
        };
        assert_eq!(apps(&[window(1, exe, 1)]), [(Kind::Pinned, 1)]);
        // Closed, it is not a recent app either.
        assert_eq!(apps(&[]), [(Kind::Pinned, 0)]);
    }

    #[test]
    fn the_start_button_stands_apart() {
        let pinned = [app("Chrome", "c:\\chrome.exe")];
        let items = build(&pinned, &[], None, &[], &options(), &mut describe);
        assert_eq!(
            kinds(&items),
            [Kind::Start, Kind::Separator, Kind::Pinned, Kind::Separator, Kind::Trash]
        );
        // No app: the trash's separator is the only one.
        let items = build(&[], &[], None, &[], &options(), &mut describe);
        assert_eq!(kinds(&items), [Kind::Start, Kind::Separator, Kind::Trash]);
        // Alone: no separator.
        let o = Options {
            show_trash: false,
            ..options()
        };
        let items = build(&[], &[], None, &[], &o, &mut describe);
        assert_eq!(kinds(&items), [Kind::Start]);
    }

    #[test]
    fn no_separator_for_empty_sections() {
        let o = Options {
            start_button: false,
            show_recent: true,
            recent_max: 3,
            show_trash: false,
        };
        let items = build(&[], &[], None, &[], &o, &mut describe);
        assert!(items.is_empty());
    }

    #[test]
    fn clicks_cycle_through_windows() {
        let w = [hwnd(1), hwnd(2), hwnd(3)];
        assert_eq!(next_window(&w, None), Some(hwnd(1)));
        assert_eq!(next_window(&w, Some(hwnd(1))), Some(hwnd(2)));
        assert_eq!(next_window(&w, Some(hwnd(3))), Some(hwnd(1)));
        assert_eq!(next_window(&[hwnd(4)], Some(hwnd(4))), Some(hwnd(4)));
    }
}
