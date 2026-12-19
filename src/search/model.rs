//! Search ordering and keyboard selection. The index is asynchronous, so
//! receiving a list must never redirect Enter away from a chosen item.
use super::{FoundFile, Lang, StartApp, calc};
use crate::start::fold;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Settings,
    Launch(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Group {
    Suggested,
    Apps,
    Commands,
    Files,
    Calculator,
}

impl Group {
    pub fn label(self, lang: Lang) -> &'static str {
        let fr = lang == Lang::Fr;
        match (self, fr) {
            (Self::Suggested, _) => "Suggestions",
            (Self::Apps, _) => "Applications",
            (Self::Commands, true) => "Commandes",
            (Self::Commands, false) => "Commands",
            (Self::Files, _) => lang.t("files"),
            (Self::Calculator, true) => "Calcul",
            (Self::Calculator, false) => "Calculator",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Item {
    App(StartApp),
    File(FoundFile),
    Command(&'static str, char, Command),
    Answer(String),
}

impl Item {
    pub fn title(&self) -> &str {
        match self {
            Self::App(app) => &app.name,
            Self::File(file) => &file.name,
            Self::Command(label, ..) => label,
            Self::Answer(value) => value,
        }
    }

    pub fn icon(&self) -> Option<&str> {
        match self {
            Self::App(a) => Some(&a.icon),
            Self::File(f) => Some(&f.path),
            _ => None,
        }
    }

    pub fn glyph(&self) -> char {
        match self {
            Self::App(_) => '\u{ECAA}',
            Self::File(f) if f.dir => '\u{E8B7}',
            Self::File(_) => '\u{E8A5}',
            Self::Command(_, glyph, _) => *glyph,
            Self::Answer(_) => '\u{E8EF}',
        }
    }

    pub(crate) fn group(&self, empty: bool) -> Group {
        match self {
            Self::App(_) if empty => Group::Suggested,
            Self::App(_) => Group::Apps,
            Self::Command(..) => Group::Commands,
            Self::File(_) => Group::Files,
            Self::Answer(_) => Group::Calculator,
        }
    }

    fn same_action(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::App(a), Self::App(b)) => a.target.eq_ignore_ascii_case(&b.target),
            (Self::File(a), Self::File(b)) => a.path.eq_ignore_ascii_case(&b.path),
            (Self::Command(_, _, a), Self::Command(_, _, b)) => a == b,
            _ => self == other,
        }
    }
}

// Shell targets are fixed here. Query text is only ever used for matching.
fn commands(query: &str, lang: Lang) -> Vec<(u8, Item)> {
    use Command::*;
    let entries = [
        (
            "Taskless settings",
            "Réglages de Taskless",
            "preferences options",
            '\u{E713}',
            Settings,
        ),
        (
            "Windows settings",
            "Paramètres Windows",
            "settings reglages",
            '\u{E770}',
            Launch("ms-settings:"),
        ),
        (
            "Task Manager",
            "Gestionnaire des tâches",
            "taskmgr processes processus",
            '\u{E9D9}',
            Launch("taskmgr.exe"),
        ),
        (
            "Display settings",
            "Paramètres d’affichage",
            "ecran resolution monitor",
            '\u{E7F4}',
            Launch("ms-settings:display"),
        ),
        (
            "Sound settings",
            "Paramètres audio",
            "volume son micro mixer",
            '\u{E767}',
            Launch("ms-settings:sound"),
        ),
        (
            "Bluetooth devices",
            "Appareils Bluetooth",
            "peripheriques",
            '\u{E702}',
            Launch("ms-settings:bluetooth"),
        ),
        (
            "Wi-Fi networks",
            "Réseaux Wi-Fi",
            "wifi internet",
            '\u{E701}',
            Launch("ms-settings:network-wifi"),
        ),
        (
            "Downloads",
            "Téléchargements",
            "downloads",
            '\u{E896}',
            Launch("shell:Downloads"),
        ),
        (
            "Documents",
            "Documents",
            "documents",
            '\u{E8A5}',
            Launch("shell:Personal"),
        ),
        (
            "Recycle Bin",
            "Corbeille",
            "trash",
            '\u{E74D}',
            Launch("shell:RecycleBinFolder"),
        ),
    ];
    let mut matched = Vec::new();
    for (en, fr, aliases, glyph, cmd) in entries {
        let label = if lang == Lang::Fr { fr } else { en };
        // A shortcut like "taskmgr" is an exact match in either language.
        // Treat each alias independently so their initials cannot match.
        let score = [en, fr]
            .into_iter()
            .chain(aliases.split_whitespace())
            .filter_map(|s| rank(s, query))
            .min();
        if let Some(score) = score {
            matched.push((score, Item::Command(label, glyph, cmd)));
        }
    }
    matched.sort_by_key(|(score, _)| *score);
    matched
}

// The query has already been folded. Match initials as well as word starts
// so "vsc", "vs code" and "vscode" all find Visual Studio Code.
fn rank(name: &str, q: &str) -> Option<u8> {
    let n = fold(name);
    if n == q {
        return Some(0);
    }
    if n.starts_with(q) {
        return Some(1);
    }
    let words: Vec<_> = n
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| w.starts_with(q)) {
        return Some(2);
    }
    if words.len() > 1 && q.chars().nth(1).is_some() {
        let compact: String = q.split_whitespace().collect();
        let mut tail = compact.as_str();
        for word in &words {
            if word.starts_with(tail) {
                return Some(3);
            }
            let Some(rest) = tail.strip_prefix(word.chars().next()?) else {
                break;
            };
            tail = rest;
        }
        if tail.is_empty()
            || words.concat().starts_with(&compact)
            || q.split_whitespace()
                .all(|term| words.iter().any(|w| w.starts_with(term)))
        {
            return Some(3);
        }
    }
    // An intentional abbreviation beats an incidental substring.
    n.contains(q).then_some(4)
}

#[derive(Default)]
pub(crate) struct Model {
    pub items: Vec<Item>,
    pub selected: usize,
    pub first: usize,
    pub empty: bool,
    pub waiting: bool,
    pub file_query: String,
    apps: Vec<StartApp>,
    files: Vec<FoundFile>,
}

impl Model {
    pub fn set_apps(&mut self, preferred: Vec<StartApp>, apps: &[StartApp]) {
        // Keep the preferred copy of a target. Two installations can share
        // a display name and must both be reachable by typing it.
        let mut targets = HashSet::new();
        self.apps = preferred
            .into_iter()
            .chain(apps.iter().cloned())
            .filter(|a| {
                !a.name.trim().is_empty()
                    && !a.target.trim().is_empty()
                    && targets.insert(a.target.to_lowercase())
            })
            .collect();
    }

    pub fn add_files(&mut self, query: &str, files: Vec<FoundFile>) -> bool {
        if query.is_empty() || query != self.file_query {
            return false;
        }
        self.waiting = false;
        // The index already orders prefix matches by recency. Promote an
        // exact name without reordering equally good files from two folders.
        let query = fold(query);
        let mut paths = HashSet::new();
        self.files = files
            .into_iter()
            .filter(|f| {
                !f.path.is_empty() && !f.name.is_empty() && paths.insert(f.path.to_lowercase())
            })
            .collect();
        self.files.sort_by_key(|f| fold(&f.name) != query);
        true
    }

    pub fn update(&mut self, query: &str, lang: Lang, edited: bool) {
        let q = query.trim();
        let query = fold(q);
        let answer = calc::evaluate(q, lang == Lang::Fr);
        let file_query = if answer.is_none() && !q.starts_with(['>', '=']) && q.chars().count() >= 2
        {
            q
        } else {
            ""
        };
        if self.file_query != file_query {
            self.file_query = file_query.to_owned();
            self.waiting = !file_query.is_empty();
            self.files.clear();
        }
        self.empty = q.is_empty();
        let results = if self.empty {
            let mut names = HashSet::new();
            self.apps
                .iter()
                .filter(|a| names.insert(a.name.to_lowercase()))
                .take(4)
                .cloned()
                .map(Item::App)
                .collect()
        } else if let Some(value) = answer {
            vec![Item::Answer(value)]
        } else if let Some(cmd) = query.strip_prefix('>') {
            commands(cmd.trim(), lang)
                .into_iter()
                .map(|(_, item)| item)
                .collect()
        } else if q.starts_with('=') {
            Vec::new()
        } else {
            self.matches(&query, lang)
        };
        if edited {
            self.first = 0;
            self.selected = 0;
        } else {
            self.selected = self
                .items
                .get(self.selected)
                .and_then(|old| results.iter().position(|item| item.same_action(old)))
                .unwrap_or(0);
            self.first = self.first.min(self.selected);
        }
        self.items = results;
    }

    fn matches(&self, query: &str, lang: Lang) -> Vec<Item> {
        let mut apps: Vec<_> = self
            .apps
            .iter()
            .filter_map(|a| Some((rank(&a.name, query)?, a)))
            .collect();
        apps.sort_by_key(|(score, _)| *score);
        // A single letter is useful for apps but matches many unrelated
        // command aliases. Explicit '>' searches do not have this limit.
        let mut actions = if query.chars().nth(1).is_some() {
            commands(query, lang)
        } else {
            Vec::new()
        };
        actions.retain(|(_, c)| {
            !apps
                .iter()
                .any(|(_, a)| a.name.eq_ignore_ascii_case(c.title()))
        });
        let commands_first = actions.first().is_some_and(|(score, _)| {
            *score <= 1 && apps.first().is_none_or(|(app, _)| score < app)
        });

        // Reserve room for commands and indexed files on the first page
        // without dropping the remaining apps from keyboard navigation.
        let mut apps = apps.into_iter().map(|(_, a)| Item::App(a.clone()));
        let mut commands = actions.into_iter().take(2).map(|(_, item)| item);
        let mut results = Vec::new();
        if commands_first {
            results.extend(commands.by_ref());
        }
        results.extend(apps.by_ref().take(4));
        results.extend(commands);
        results.extend(self.files.iter().cloned().map(Item::File));
        results.extend(apps);
        results
    }

    pub fn step(&mut self, delta: i32, wrap: bool) {
        let n = self.items.len() as i64;
        if n == 0 {
            return;
        }
        let next = self.selected as i64 + i64::from(delta);
        self.selected = if wrap {
            next.rem_euclid(n)
        } else {
            next.clamp(0, n - 1)
        } as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app(name: &str) -> StartApp {
        StartApp {
            name: name.into(),
            target: name.into(),
            icon: name.into(),
        }
    }
    fn file(name: &str, path: &str) -> FoundFile {
        FoundFile {
            name: name.into(),
            path: path.into(),
            folder: String::new(),
            dir: false,
        }
    }

    #[test]
    fn ranking_finds_accents_and_initials() {
        for q in ["vsc", "vs code", "vscode", "code", "visual st"] {
            assert!(rank("Visual Studio Code", q).is_some(), "{q}")
        }
        assert_eq!(rank("Éditeur", "edi"), Some(1));
        assert_eq!(rank("Code", "code"), Some(0));
        assert_eq!(rank("Calculator", "cae"), None);
        assert!(rank("Visual Studio Code", "vsc").unwrap() < rank("MyVscPlugin", "vsc").unwrap());
        assert!(rank("Visual Studio Code", "code vis").is_some());
        assert!(rank("Éditeur Français", "ef").is_some());
    }
    #[test]
    fn commands_are_localized_and_exclusive() {
        let mut m = Model::default();
        m.set_apps(vec![app("Wi-Fi")], &[]);
        m.update("> wifi", Lang::Fr, true);
        assert!(matches!(
            m.items.first(),
            Some(Item::Command(
                "Réseaux Wi-Fi",
                _,
                Command::Launch("ms-settings:network-wifi")
            ))
        ));
        assert!(m.file_query.is_empty());
        m.update(">cmd /c echo test", Lang::En, true);
        assert!(m.items.is_empty());
        m.update("4 * 3", Lang::En, true);
        assert_eq!(m.items, [Item::Answer("12".into())]);
        assert!(!m.waiting);
        m.update("= 4 *", Lang::Fr, true);
        assert!(m.items.is_empty() && m.file_query.is_empty());
        m.update(">", Lang::En, true);
        assert!(m.items.len() > 2);
        assert!(m.items.iter().all(|i| matches!(i, Item::Command(..))));
    }

    #[test]
    fn exact_alias_outranks_a_prefix_but_not_an_exact_app() {
        let mut m = Model::default();
        m.set_apps(vec![app("Taskmgr Extras")], &[]);
        m.update("taskmgr", Lang::Fr, true);
        assert!(matches!(
            m.items.first(),
            Some(Item::Command(
                "Gestionnaire des tâches",
                _,
                Command::Launch("taskmgr.exe")
            ))
        ));
        m.set_apps(vec![app("Taskmgr Extras"), app("Taskmgr")], &[]);
        m.update("taskmgr", Lang::En, true);
        assert_eq!(m.items[0].title(), "Taskmgr");
        m.set_apps(vec![], &[]);
        m.update(">vs", Lang::Fr, true);
        assert!(m.items.is_empty()); // "volume son" are two independent aliases
    }

    #[test]
    fn suggestions_use_distinct_names_but_search_keeps_distinct_targets() {
        let mut m = Model::default();
        let preferred = StartApp {
            target: "A.exe".into(),
            ..app("Studio")
        };
        let other = StartApp {
            target: "B.exe".into(),
            ..app("Studio")
        };
        let same = StartApp {
            target: "a.EXE".into(),
            ..app("Studio alt")
        };
        m.set_apps(
            vec![preferred.clone()],
            &[same, other.clone(), app("Editor")],
        );
        m.update("", Lang::En, true);
        assert_eq!(m.items.len(), 2);
        assert_eq!(m.items[1].title(), "Editor");
        m.update("studio", Lang::En, true);
        assert_eq!(
            m.items,
            [Item::App(preferred.clone()), Item::App(other.clone())]
        );

        m.step(1, false);
        let renamed = StartApp {
            name: "Studio Beta".into(),
            ..other
        };
        m.set_apps(vec![preferred], &[renamed]);
        m.update("studio", Lang::En, false);
        assert_eq!(m.items[m.selected].title(), "Studio Beta");
    }

    #[test]
    fn file_order_is_stable_across_folders_and_keeps_exact_names_first() {
        let mut m = Model::default();
        m.update("été", Lang::Fr, true);
        let a = file("Été.txt", "a/Été.txt");
        let b = file("Été.txt", "b/Été.txt");
        let exact = file("Ete", "a/Ete");
        assert!(m.add_files(
            "été",
            vec![
                b.clone(),
                a.clone(),
                exact.clone(),
                file("ÉTÉ.txt", "A/ÉTÉ.txt")
            ]
        ));
        m.update("été", Lang::Fr, false);
        assert_eq!(m.items, [Item::File(exact), Item::File(b), Item::File(a)]);
    }

    #[test]
    fn files_inserted_above_the_selected_app_do_not_steal_enter() {
        let mut m = Model::default();
        m.set_apps((1..=6).map(|i| app(&format!("Note {i}"))).collect(), &[]);
        m.update("note", Lang::En, true);
        m.step(-1, true);
        assert_eq!(m.selected, 5);
        assert!(m.add_files("note", vec![file("Note.txt", "Note.txt")]));
        m.update("note", Lang::En, false);
        assert_eq!(m.selected, 6);
        assert_eq!(m.items[m.selected].title(), "Note 6");
        m.first = 3;
        m.set_apps(vec![], &[]);
        m.update("note", Lang::En, false);
        assert_eq!((m.first, m.selected), (0, 0));
        m.step(i32::MAX, false);
        assert_eq!(m.selected, 0);
    }
    #[test]
    fn late_files_cannot_replace_the_selection() {
        let mut m = Model::default();
        m.set_apps(vec![app("Note"), app("Notebook")], &[app("NOTE")]);
        m.update("no", Lang::En, true);
        assert_eq!(m.items.len(), 2);
        m.step(-1, true);
        assert_eq!(m.selected, 1);
        assert!(!m.add_files("old", vec![]));
        assert!(m.waiting);
        assert!(m.add_files("no", vec![file("notes.txt", "notes.txt")]));
        m.update("no", Lang::En, false);
        assert_eq!(m.items[m.selected].title(), "Notebook");
        assert_eq!(m.items.len(), 3);
        m.update("n", Lang::En, true);
        assert_eq!(m.items.len(), 2);
        assert_eq!(m.selected, 0);
        assert!(m.file_query.is_empty());
    }
}
