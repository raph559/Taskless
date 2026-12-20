//! What the settings window shows and how it lays it out, without any
//! drawing: the table of settings, their rows and cards, and the mapping
//! between a control and the value written to the config file.

use crate::config::{self, Config};
use crate::format::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    Dock,
    Bar,
    /// Control Center and volume indicator settings.
    ControlCenter,
    /// Taskless's Start menu and the Alt+Tab switcher.
    Switching,
    Animations,
    Look,
}

impl Section {
    pub const ALL: [Section; 7] = [
        Section::General,
        Section::Dock,
        Section::Bar,
        Section::ControlCenter,
        Section::Switching,
        Section::Animations,
        Section::Look,
    ];

    pub fn name(self, lang: Lang) -> &'static str {
        let fr = lang == Lang::Fr;
        match self {
            Section::General => if fr { "Général" } else { "General" },
            Section::Dock => "Dock",
            Section::Bar => if fr { "Barre du haut" } else { "Top bar" },
            Section::ControlCenter => if fr { "Centre de contrôle" } else { "Control Center" },
            Section::Switching => if fr { "Démarrer et Alt+Tab" } else { "Start and Alt+Tab" },
            Section::Animations => "Animations",
            Section::Look => if fr { "Apparence" } else { "Appearance" },
        }
    }

    /// A Segoe Fluent Icons glyph.
    pub fn icon(self) -> char {
        match self {
            Section::General => '\u{E713}',
            Section::Dock => '\u{E75B}',
            Section::Bar => '\u{E737}',
            Section::ControlCenter => '\u{E9E9}',
            Section::Switching => '\u{E7C4}',
            Section::Animations => '\u{E916}',
            Section::Look => '\u{E790}',
        }
    }

    /// From a name in `TASKLESS_DEMO_SETTINGS` ("dock", "bar", ...).
    #[cfg(debug_assertions)]
    pub fn parse(s: &str) -> Option<Section> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "general" | "" => Section::General,
            "dock" => Section::Dock,
            "bar" | "topbar" => Section::Bar,
            "control" => Section::ControlCenter,
            "switching" | "alt_tab" | "start" => Section::Switching,
            "animations" => Section::Animations,
            "look" | "appearance" => Section::Look,
            _ => return None,
        })
    }
}

/// A value a choice writes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Val {
    S(&'static str),
    F(f64),
}

/// One choice of a segmented control or a chip.
#[derive(Debug)]
pub struct Opt {
    pub value: Val,
    pub fr: &'static str,
    pub en: &'static str,
}

impl Opt {
    const fn s(value: &'static str, fr: &'static str, en: &'static str) -> Self {
        Self {
            value: Val::S(value),
            fr,
            en,
        }
    }

    const fn f(value: f64, fr: &'static str, en: &'static str) -> Self {
        Self {
            value: Val::F(value),
            fr,
            en,
        }
    }

    pub fn label(&self, lang: Lang) -> &'static str {
        if lang == Lang::Fr { self.fr } else { self.en }
    }
}

#[derive(Debug)]
pub enum Control {
    Toggle,
    /// A segmented control: one of these.
    Choice(&'static [Opt]),
    Slider {
        min: f64,
        max: f64,
        step: f64,
        /// Written as a TOML integer.
        integer: bool,
        unit: &'static str,
    },
    /// A slider for a kind of animation's speed, which follows the general
    /// one until moved (`config::Speed`).
    Speed,
    /// Several of these at once (a list setting), in this order.
    Chips(&'static [Opt]),
    /// Two presets and a chip for each display currently attached.
    Screens,
}

/// What a slider goes through.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub integer: bool,
    pub unit: &'static str,
}

#[derive(Debug)]
pub struct Setting {
    pub section: Section,
    pub table: &'static str,
    pub key: &'static str,
    label: [&'static str; 2],
    sub: Option<[&'static str; 2]>,
    pub control: Control,
    /// Starts a new card, under this title.
    pub title: Option<[&'static str; 2]>,
    /// Other words people look for it with, in either language.
    words: &'static str,
    /// Whether it does anything with these settings. Left out of its page
    /// otherwise.
    needs: fn(&Config) -> bool,
    /// A picture of the chosen value under the control (Alt+Tab's style).
    pub preview: bool,
}

const fn setting(
    section: Section,
    table: &'static str,
    key: &'static str,
    fr: &'static str,
    en: &'static str,
    control: Control,
) -> Setting {
    Setting {
        section,
        table,
        key,
        label: [fr, en],
        sub: None,
        control,
        title: None,
        words: "",
        needs: |_| true,
        preview: false,
    }
}

const fn slider(min: f64, max: f64, step: f64, integer: bool, unit: &'static str) -> Control {
    Control::Slider {
        min,
        max,
        step,
        integer,
        unit,
    }
}

impl Setting {
    const fn sub(mut self, fr: &'static str, en: &'static str) -> Self {
        self.sub = Some([fr, en]);
        self
    }

    const fn card(mut self, fr: &'static str, en: &'static str) -> Self {
        self.title = Some([fr, en]);
        self
    }

    const fn words(mut self, words: &'static str) -> Self {
        self.words = words;
        self
    }

    const fn needs(mut self, needs: fn(&Config) -> bool) -> Self {
        self.needs = needs;
        self
    }

    const fn preview(mut self) -> Self {
        self.preview = true;
        self
    }

    /// The height of the row's picture, if it has one.
    pub fn preview_h(&self) -> f32 {
        if self.preview { PREVIEW_H } else { 0.0 }
    }

    pub fn label(&self, lang: Lang) -> &'static str {
        self.label[(lang != Lang::Fr) as usize]
    }

    pub fn sub_label(&self, lang: Lang) -> Option<&'static str> {
        self.sub.map(|s| s[(lang != Lang::Fr) as usize])
    }

    /// A slider's range, steps and unit.
    pub fn range(&self) -> Option<Range> {
        match self.control {
            Control::Slider { min, max, step, integer, unit } => Some(Range { min, max, step, integer, unit }),
            Control::Speed => Some(Range { min: 0.0, max: 3.0, step: 0.25, integer: false, unit: "×" }),
            _ => None,
        }
    }

    /// The value shown, from the running config.
    pub fn current(&self, config: &Config) -> Option<toml::Value> {
        config::value_of(config, self.table, self.key)
    }

    /// Whether `config` has this setting at its default.
    pub fn is_default(&self, config: &Config) -> bool {
        let (Some(v), Some(d)) = (self.current(config), self.current(&Config::default())) else {
            return true;
        };
        match (number(&v), number(&d)) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-4,
            _ => v == d,
        }
    }

    /// Whether a slider applies while it is dragged. The bar's height
    /// waits for the release: each step would move every maximized
    /// window.
    pub fn previews(&self) -> bool {
        !(self.table == "topbar" && self.key == "height")
    }
}

const LOCALES: &[Opt] = &[
    Opt::s("", "Windows", "Windows"),
    Opt::s("fr-FR", "Français", "Français"),
    Opt::s("en-US", "English", "English"),
];
const RENDERERS: &[Opt] = &[
    Opt::s("software", "Processeur", "CPU"),
    Opt::s("gpu", "Carte graphique", "Graphics card"),
];
const AUTO_HIDE: &[Opt] = &[
    Opt::s("dodge", "S'écarte", "Moves away"),
    Opt::s("always", "Caché", "Hidden"),
    Opt::s("never", "Toujours visible", "Always shown"),
];
const GLASS: &[Opt] = &[
    Opt::s("frosted", "Dépoli", "Frosted"),
    Opt::s("smoked", "Fumé", "Smoked"),
    Opt::s("liquid", "Liquide", "Liquid"),
    Opt::s("refraction", "Réfraction", "Refraction"),
];
const BAR_STYLES: &[Opt] = &[
    Opt::s("glass", "Verre", "Glass"),
    Opt::s("islands", "Îlots", "Islands"),
    Opt::s("flat", "Plat", "Flat"),
];
const TRAY: &[Opt] = &[
    Opt::s("windows", "Comme Windows", "Like Windows"),
    Opt::s("all", "Toutes", "All"),
    Opt::s("off", "Aucune", "None"),
];
const DRAG: &[Opt] = &[
    Opt::s("system", "Windows", "Windows"),
    Opt::s("taskless", "Taskless", "Taskless"),
    Opt::s("off", "Non", "Off"),
];
const MODULES: &[Opt] = &[
    Opt::s("cpu", "Processeur", "CPU"),
    Opt::s("cpu_freq", "Fréq. CPU", "CPU clock"),
    Opt::s("gpu", "GPU", "GPU"),
    Opt::s("gpu_temp", "Temp. GPU", "GPU temp"),
    Opt::s("gpu_power", "Conso. GPU", "GPU power"),
    Opt::s("ram", "Mémoire", "Memory"),
    Opt::s("vram", "Mém. vidéo", "Video mem."),
    Opt::s("net", "Réseau", "Network"),
    Opt::s("net_down", "Réception", "Download"),
    Opt::s("net_up", "Envoi", "Upload"),
];
const SPEEDS: &[Opt] = &[
    Opt::f(0.0, "Aucune", "Off"),
    Opt::f(0.5, "0,5×", "0.5×"),
    Opt::f(1.0, "1×", "1×"),
    Opt::f(1.5, "1,5×", "1.5×"),
    Opt::f(2.0, "2×", "2×"),
];
pub const ALT_TAB: &[Opt] = &[
    Opt::s("cards", "Cartes", "Cards"),
    Opt::s("icons", "Icônes", "Icons"),
    Opt::s("stage", "Scène", "Stage"),
    Opt::s("windows", "Windows", "Windows"),
];
const CONTROL_LOOKS: &[Opt] = &[
    Opt::s("tiles", "Tuiles", "Tiles"),
    Opt::s("panel", "Panneau", "Panel"),
];
const EFFECTS: &[Opt] = &[
    Opt::s("genie", "Génie", "Genie"),
    Opt::s("scale", "Simple", "Scale"),
];

use Control::{Chips, Choice, Toggle};
use Section::{Animations, Bar, ControlCenter, Dock, General, Look, Switching};

const fn speed(key: &'static str, fr: &'static str, en: &'static str) -> Setting {
    setting(Animations, "animations", key, fr, en, Control::Speed)
        .words("vitesse durée temps rapide lent accélérer ralentir speed duration time fast slow")
}

pub static SETTINGS: &[Setting] = &[
    // General
    setting(General, "general", "hide_native_taskbar",
        "Masquer la barre des tâches de Windows", "Hide the Windows taskbar", Toggle)
        .sub("Elle revient quand Taskless se ferme", "It comes back when Taskless exits")
        .words("cacher taskbar")
        .card("Windows", "Windows"),
    setting(General, "general", "start_at_login",
        "Lancer Taskless avec Windows", "Start Taskless with Windows", Toggle)
        .words("démarrage automatique ouverture session boot login startup autostart"),
    setting(General, "general", "manage_admin_windows",
        "Gérer les apps lancées en administrateur", "Manage apps run as administrator", Toggle)
        .sub("Windows demande une confirmation la première fois",
            "Windows asks for confirmation the first time")
        .words("admin élevé gestionnaire des tâches elevated task manager"),
    setting(General, "general", "locale", "Langue", "Language", Choice(LOCALES))
        .sub("Des menus, des dates et des nombres", "Of menus, dates and numbers")
        .words("traduction format translation")
        .card("Langue et affichage", "Language and display"),
    setting(General, "general", "renderer",
        "Dessin du texte et des icônes", "Text and icon drawing", Choice(RENDERERS))
        .sub("Au prochain démarrage de Taskless", "From Taskless's next start")
        .words("rendu gpu cpu performance mémoire rendering memory"),
    setting(General, "general", "check_updates",
        "Vérifier les mises à jour automatiquement", "Check for updates automatically", Toggle)
        .sub("Au démarrage, au plus toutes les 6 heures", "At startup, at most once every 6 hours")
        .words("mise à jour mises à jour update updates version github")
        .card("Mises à jour", "Updates"),
    // Dock
    setting(Dock, "dock", "enabled", "Afficher le dock", "Show the dock", Toggle)
        .words("activer désactiver barre du bas enable disable bottom")
        .card("Affichage", "Display"),
    setting(Dock, "dock", "auto_hide", "Visibilité", "Visibility", Choice(AUTO_HIDE))
        .sub("Caché : revient quand la souris touche le bas de l'écran",
            "Hidden: comes back when the pointer touches the bottom edge")
        .words("masquer automatiquement auto-hide autohide apparition")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "hint", "Repère quand il est caché", "Hint while hidden", Toggle)
        .sub("Une petite barre au bas de l'écran", "A small bar at the bottom edge")
        .needs(|c| c.dock.enabled && c.dock.auto_hide != "never"),
    setting(Dock, "dock", "reserve_space",
        "Les fenêtres s'arrêtent au-dessus", "Windows stop above it", Toggle)
        .sub("Les fenêtres agrandies ne passent plus dessous",
            "Maximized windows no longer go under it")
        .words("réserver place espace maximiser reserve space maximize")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "monitors", "Écrans", "Screens", Control::Screens)
        .words("moniteur principal secondaire monitor display")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "icon_size", "Taille des icônes", "Icon size",
        slider(24.0, 96.0, 1.0, true, ""))
        .words("grand petit big small")
        .needs(|c| c.dock.enabled)
        .card("Taille et forme", "Size and shape"),
    setting(Dock, "dock", "magnification", "Grossissement", "Magnification",
        slider(1.0, 2.5, 0.05, false, "×"))
        .sub("1 = aucun", "1 = none")
        .words("zoom agrandir survol hover")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "magnification_spread", "Portée du grossissement",
        "Magnification reach", slider(0.6, 4.0, 0.1, false, ""))
        .sub("En icônes de chaque côté", "In icons on each side")
        .words("zoom vague voisines wave")
        .needs(|c| c.dock.enabled && c.dock.magnification > 1.0),
    setting(Dock, "dock", "magnification_snap",
        "Saute d'icône en icône", "Snap from icon to icon", Toggle)
        .sub("Sinon, suit la souris", "Otherwise follows the pointer")
        .words("zoom magnétique fluide")
        .needs(|c| c.dock.enabled && c.dock.magnification > 1.0),
    setting(Dock, "dock", "margin_bottom", "Hauteur au-dessus du bord", "Height above the edge",
        slider(0.0, 60.0, 1.0, true, ""))
        .words("marge espace position margin gap")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "corner_radius", "Arrondi des coins", "Corner radius",
        slider(0.0, 40.0, 1.0, true, ""))
        .words("rond carré rounded square")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "start_button", "Bouton Démarrer", "Start button", Toggle)
        .words("menu windows")
        .needs(|c| c.dock.enabled)
        .card("Contenu", "Contents"),
    setting(Dock, "dock", "show_recent", "Apps récentes", "Recent apps", Toggle)
        .sub("Les dernières apps fermées", "The last apps you closed")
        .words("historique history")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "recent_max", "Nombre d'apps récentes", "Recent apps shown",
        slider(1.0, 10.0, 1.0, true, ""))
        .needs(|c| c.dock.enabled && c.dock.show_recent),
    setting(Dock, "dock", "show_trash", "Corbeille", "Recycle Bin", Toggle)
        .words("poubelle trash")
        .needs(|c| c.dock.enabled),
    setting(Dock, "dock", "click_minimizes",
        "Cliquer sur l'app active la réduit", "Clicking the active app minimizes it", Toggle)
        .words("clic minimiser souris mouse")
        .needs(|c| c.dock.enabled)
        .card("Clics", "Clicks"),
    // Top bar
    setting(Bar, "topbar", "enabled", "Afficher la barre", "Show the bar", Toggle)
        .words("activer désactiver enable disable")
        .card("Affichage", "Display"),
    setting(Bar, "topbar", "reserve_space",
        "Les fenêtres s'arrêtent en dessous", "Windows stop below it", Toggle)
        .sub("Les barres de titre restent accessibles", "Title bars stay reachable")
        .words("réserver place espace maximiser reserve space maximize")
        .needs(|c| c.topbar.enabled),
    setting(Bar, "topbar", "monitors", "Écrans", "Screens", Control::Screens)
        .words("moniteur principal secondaire monitor display")
        .needs(|c| c.topbar.enabled),
    setting(Bar, "topbar", "height", "Hauteur", "Height", slider(24.0, 48.0, 1.0, true, ""))
        .words("taille épaisseur size thickness")
        .needs(|c| c.topbar.enabled)
        .card("Taille", "Size"),
    setting(Bar, "topbar", "font_size", "Taille du texte", "Text size",
        slider(10.0, 18.0, 0.5, false, ""))
        .words("police font")
        .needs(|c| c.topbar.enabled),
    setting(Bar, "topbar", "show_active_app", "Nom de l'app active", "Active app name", Toggle)
        .words("titre fenêtre title window")
        .needs(|c| c.topbar.enabled)
        .card("Contenu", "Contents"),
    setting(Bar, "topbar", "tray", "Icônes des apps", "App icons", Choice(TRAY))
        .sub("La zone de notification", "The notification area")
        .words("systray tray barre d'état")
        .needs(|c| c.topbar.enabled),
    setting(Bar, "topbar", "modules", "Statistiques", "Stats", Chips(MODULES))
        .words("température réseau cpu gpu ram performances temperature network")
        .needs(|c| c.topbar.enabled),
    setting(Bar, "topbar", "stats_interval_ms", "Actualisation", "Refresh every",
        slider(250.0, 5000.0, 250.0, true, " ms"))
        .words("statistiques intervalle fréquence stats interval")
        .needs(|c| c.topbar.enabled && !c.topbar.modules.is_empty()),
    setting(Bar, "topbar", "own_clock_panel",
        "Panneau horloge et calendrier", "Clock and calendar panel", Toggle)
        .sub("Clic sur l'horloge · Sinon, notifications Windows",
            "Clicking the clock · Otherwise, Windows notifications")
        .words("horloge calendrier clock calendar date heure notification")
        .needs(|c| c.topbar.enabled),
    setting(Bar, "topbar", "drag_window",
        "Glisser la barre déplace la fenêtre", "Dragging the bar moves the window", Choice(DRAG))
        .words("souris bouger mouse move")
        .needs(|c| c.topbar.enabled)
        .card("Souris", "Mouse"),
    // Control Center
    setting(ControlCenter, "general", "own_control_center",
        "Centre de contrôle de Taskless", "Taskless's Control Center", Toggle)
        .sub("Icônes du son et des réglages de la barre", "The bar's sound and settings icons")
        .words("son wifi bluetooth luminosité musique paramètres rapides sound brightness music quick settings")
        .card("Centre de contrôle", "Control Center"),
    setting(ControlCenter, "general", "control_center_look",
        "Forme", "Look", Choice(CONTROL_LOOKS))
        .sub("Des tuiles de verre, ou un seul panneau", "Glass tiles, or one panel")
        .words("style apparence")
        .needs(|c| c.general.own_control_center),
    setting(ControlCenter, "general", "own_volume_osd",
        "Indicateur de volume de Taskless", "Taskless's volume indicator", Toggle)
        .sub("Avec les touches de volume, en haut à droite", "With the volume keys, at the top right")
        .words("son osd clavier sound keyboard")
        .card("Volume", "Volume"),
    // Start and Alt+Tab
    setting(Switching, "general", "own_start_menu",
        "Menu Démarrer de Taskless", "Taskless's Start menu", Toggle)
        .sub("Bouton Démarrer et touche Windows", "Start button and Windows key")
        .words("start lanceur launcher")
        .card("Menu Démarrer et recherche", "Start menu and search"),
    setting(Switching, "general", "search_shortcut", "Taskless Search", "Taskless Search", Toggle)
        .sub("Alt+Espace · Désactivez pour garder le menu de la fenêtre",
            "Alt+Space · Turn off to keep the window menu")
        .words("recherche raccourci clavier spotlight chercher shortcut find"),
    setting(Switching, "alt_tab", "style", "Alt+Tab", "Alt+Tab", Choice(ALT_TAB))
        .sub("Le sélecteur de fenêtres", "The window switcher")
        .words("changer basculer fenêtre alttab switch")
        .preview()
        .card("Alt+Tab", "Alt+Tab"),
    // Animations
    setting(Animations, "general", "animation_speed",
        "Vitesse générale", "General speed", Choice(SPEEDS))
        .sub("2× : deux fois plus rapides", "2× is twice as fast")
        .words("animations durée temps rapide lent accélérer ralentir désactiver duration time fast slow disable")
        .card("Toutes les animations", "All animations"),
    setting(Animations, "dock", "minimize_into_dock",
        "Les fenêtres volent vers le dock", "Windows fly into the dock", Toggle)
        .sub("Sinon, Windows garde sa propre animation", "Otherwise Windows keeps its own animation")
        .words("réduire minimiser replier repli ouvrir restaurer lancer minimize restore launch")
        .card("Fenêtres", "Windows"),
    setting(Animations, "dock", "minimize_effect", "Effet", "Effect", Choice(EFFECTS))
        .words("génie réduire minimiser fenêtre genie minimize")
        .needs(|c| c.dock.minimize_into_dock),
    speed("windows", "Vitesse des fenêtres", "Window speed")
        .sub("Réduction, retour et lancement", "Minimize, restore and launch")
        .words("réduire minimiser replier repli ouvrir durée temps rapide lent accélérer ralentir minimize restore launch duration time fast slow")
        .needs(|c| c.dock.minimize_into_dock),
    speed("dock", "Apparition du dock", "Dock coming up")
        .sub("Quand il se montre et se cache", "As it shows and hides")
        .words("vitesse barre du bas glisser masquer durée temps rapide accélérer speed slide hide duration")
        .needs(|c| c.dock.enabled)
        .card("Dock", "Dock"),
    speed("icons", "Icônes du dock", "Dock icons")
        .sub("Grossissement et rebond", "Magnification and bounce")
        .needs(|c| c.dock.enabled),
    setting(Animations, "dock", "magnification_snap_ms",
        "Saut entre deux icônes", "Jump between icons", slider(0.0, 600.0, 10.0, true, " ms"))
        .words("grossissement zoom durée duration")
        .needs(|c| c.dock.enabled && c.dock.magnification > 1.0 && c.dock.magnification_snap),
    speed("start", "Menu Démarrer", "Start menu")
        .sub("Et Taskless Search", "And Taskless Search")
        .needs(|c| c.general.own_start_menu || c.general.search_shortcut)
        .card("Menus et panneaux", "Menus and panels"),
    speed("panels", "Panneaux et menus", "Panels and menus")
        .sub("Centre de contrôle, aperçus", "Control Center, previews")
        .words("vitesse volume clic droit durée temps rapide accélérer speed right click duration"),
    speed("alt_tab", "Alt+Tab", "Alt+Tab").needs(|c| c.alt_tab.taskless()),
    // Appearance
    setting(Look, "dock", "glass", "Verre du dock", "Dock glass", Choice(GLASS))
        .sub("Réfraction : Windows 11 26H1 ou plus récent", "Refraction: Windows 11 26H1 or later")
        .words("transparence flou thème couleur transparency blur theme color")
        .needs(|c| c.dock.enabled)
        .card("Verre", "Glass"),
    setting(Look, "theme", "glass_highlight", "Reflets sur le verre", "Light on glass edges",
        slider(0.0, 1.0, 0.05, false, ""))
        .words("bordure lumière thème border theme"),
    setting(Look, "topbar", "style", "Style de la barre", "Bar style", Choice(BAR_STYLES))
        .words("capsules thème theme")
        .needs(|c| c.topbar.enabled)
        .card("Barre du haut", "Top bar"),
    setting(Look, "topbar", "adaptive_tint",
        "La barre prend la couleur de la fenêtre", "The bar takes the window's color", Toggle)
        .sub("Elle se fond avec l'app en dessous", "It blends with the app below")
        .words("teinte thème tint theme")
        .needs(|c| c.topbar.enabled),
];

/// Indices into `SETTINGS` of a section's settings that do something with
/// `config`, in order.
pub fn section_settings(section: Section, config: &Config) -> Vec<usize> {
    (0..SETTINGS.len())
        .filter(|&i| SETTINGS[i].section == section && (SETTINGS[i].needs)(config))
        .collect()
}

/// The first setting of the card setting `i` is on.
pub fn card_of(i: usize) -> usize {
    (0..=i).rev().find(|&k| SETTINGS[k].title.is_some()).unwrap_or(0)
}

/// The settings matching every word of `query`, card by card: the cards
/// with a setting named so first. Both languages are looked through, and
/// settings left out of their page are found too. What a setting's
/// sub-line says counts only when nothing else matches.
pub fn search(query: &str) -> Vec<usize> {
    let words = |s: &str| -> Vec<String> {
        crate::start::fold(s)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    // "la vitesse du dock": the small words say nothing.
    const SMALL: &[&str] = &[
        "l", "d", "le", "la", "les", "un", "une", "de", "du", "des", "et", "en", "a", "au", "aux", "the", "of", "an", "and", "to", "in",
    ];
    let mut typed = words(query);
    if typed.iter().any(|w| !SMALL.contains(&w.as_str())) {
        typed.retain(|w| !SMALL.contains(&w.as_str()));
    }
    let sought: Vec<String> = typed
        .into_iter()
        // "animations" finds "animation".
        .map(|w| if w.chars().count() > 3 { w.trim_end_matches(['s', 'x']).to_string() } else { w })
        .collect();
    if sought.is_empty() {
        return Vec::new();
    }
    let found_in = |text: &[String]| sought.iter().all(|q| text.iter().any(|w| w.starts_with(q.as_str())));
    // How well it matches (0: by name), its card, itself.
    let mut found: Vec<(u8, usize, usize)> = Vec::new();
    for (i, s) in SETTINGS.iter().enumerate() {
        let label = words(&s.label.join(" "));
        let card = card_of(i);
        let mut all = label.clone();
        for text in SETTINGS[card].title.into_iter().flatten() {
            all.extend(words(text));
        }
        all.extend(words(s.words));
        all.extend([Lang::Fr, Lang::En].iter().flat_map(|l| words(s.section.name(*l))));
        if let Control::Choice(opts) | Control::Chips(opts) = s.control {
            all.extend(opts.iter().flat_map(|o| words(&format!("{} {}", o.fr, o.en))));
        }
        let rank = if found_in(&label) {
            0
        } else if found_in(&all) {
            1
        } else {
            for text in s.sub.into_iter().flatten() {
                all.extend(words(text));
            }
            if !found_in(&all) {
                continue;
            }
            2
        };
        found.push((rank, card, i));
    }
    if found.iter().any(|f| f.0 < 2) {
        found.retain(|f| f.0 < 2);
    }
    let named: Vec<usize> = found.iter().filter(|f| f.0 == 0).map(|f| f.1).collect();
    found.sort_by_key(|&(_, card, i)| (!named.contains(&card), i));
    found.into_iter().map(|f| f.2).collect()
}

// Window geometry, in DIPs.
pub const WIN_W: f32 = 720.0;
pub const WIN_H: f32 = 540.0;
pub const SIDEBAR_W: f32 = 200.0;
pub const HEADER_H: f32 = 58.0;
pub const PANE_W: f32 = WIN_W - SIDEBAR_W;
/// Cards' left edge and width within the pane.
pub const CARD_X: f32 = 20.0;
pub const CARD_W: f32 = PANE_W - 2.0 * CARD_X;
pub const CARD_PAD: f32 = 14.0;
pub const CARD_GAP: f32 = 16.0;
const ROW_H: f32 = 46.0;
const ROW_SUB_H: f32 = 60.0;
const PAGE_TOP: f32 = 4.0;
/// A card's title, above it.
pub const TITLE_H: f32 = 26.0;
const PAGE_BOTTOM: f32 = 24.0;
pub const CHIP_W: f32 = 84.0;
pub const CHIP_H: f32 = 28.0;
pub const CHIP_GAP: f32 = 6.0;
/// Height of a chips row's label line, above the chips.
pub const CHIPS_LABEL_H: f32 = 40.0;
/// The first line holds the two screen presets next to the label.
pub const SCREENS_LABEL_H: f32 = 46.0;
pub const SCREEN_COLUMNS: usize = 2;
/// The search field, at the sidebar's top.
pub const SEARCH_BOX: (f32, f32, f32, f32) = (10.0, 12.0, SIDEBAR_W - 20.0, 32.0);
/// Where its text starts, from its left edge.
pub const SEARCH_TEXT: f32 = 34.0;
/// Sidebar entries.
pub const SIDE_TOP: f32 = 56.0;
pub const SIDE_ROW: f32 = 36.0;
pub const SIDE_X: f32 = 10.0;
pub const SIDE_ITEM_H: f32 = 32.0;
/// The "open the file" button at the sidebar's foot, and "reset all"
/// above it.
pub const FILE_BUTTON: (f32, f32, f32, f32) = (10.0, WIN_H - 46.0, SIDEBAR_W - 20.0, 32.0);
pub const RESET_ALL_BUTTON: (f32, f32, f32, f32) = (10.0, WIN_H - 82.0, SIDEBAR_W - 20.0, 32.0);
/// A setting's reset button, square.
pub const RESET_SIZE: f32 = 24.0;
/// The close button, top right.
pub const CLOSE_BUTTON: (f32, f32, f32, f32) = (WIN_W - 46.0, 12.0, 34.0, 34.0);

pub fn chip_columns() -> usize {
    ((CARD_W - 2.0 * CARD_PAD + CHIP_GAP) / (CHIP_W + CHIP_GAP)).floor() as usize
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowLayout {
    /// Index into `SETTINGS`.
    pub setting: usize,
    /// Top and height within the scrolled page.
    pub y: f32,
    pub h: f32,
    /// The control sits under the text, left-aligned: side by side they
    /// would overlap.
    pub stacked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageLayout {
    pub rows: Vec<RowLayout>,
    /// Cards: top and height.
    pub cards: Vec<(f32, f32)>,
    /// Each card's title: its top, and the setting that names it.
    pub titles: Vec<(f32, usize)>,
    /// Full height of the page.
    pub height: f32,
}

/// Height of a segmented control's row part when it sits under the text.
pub const STACKED_H: f32 = 44.0;
/// Height of a row's picture (its margin below included).
pub const PREVIEW_H: f32 = 132.0;

/// Height of a row's text part.
pub fn text_height(s: &Setting) -> f32 {
    if s.sub.is_some() { ROW_SUB_H } else { ROW_H }
}

fn row_height(s: &Setting, stacked: bool, displays: usize) -> f32 {
    match &s.control {
        Control::Chips(opts) => {
            let lines = opts.len().div_ceil(chip_columns());
            CHIPS_LABEL_H + lines as f32 * (CHIP_H + CHIP_GAP) + 8.0
        }
        Control::Screens => {
            let lines = displays.div_ceil(SCREEN_COLUMNS);
            SCREENS_LABEL_H + lines as f32 * (CHIP_H + CHIP_GAP) + 8.0
        }
        _ if stacked => text_height(s) - 6.0 + STACKED_H + s.preview_h(),
        _ => text_height(s) + s.preview_h(),
    }
}

/// Lays out `settings`, a card for those that share one in `SETTINGS`.
/// `widths(i)` gives setting `i`'s text width (its label or sub-line, the
/// wider) and its control's width, in DIPs: a control that does not fit
/// beside its text goes under it.
pub fn page(settings: &[usize], displays: usize, widths: &dyn Fn(usize) -> (f32, f32)) -> PageLayout {
    let mut rows = Vec::new();
    let mut cards: Vec<(f32, f32)> = Vec::new();
    let mut titles: Vec<(f32, usize)> = Vec::new();
    let mut y = PAGE_TOP;
    for &i in settings {
        let s = &SETTINGS[i];
        let card = card_of(i);
        if titles.last().is_none_or(|t| t.1 != card) {
            if let Some(last) = cards.last() {
                y = last.0 + last.1 + CARD_GAP;
            }
            titles.push((y, card));
            y += TITLE_H;
            cards.push((y, 0.0));
        }
        let (text, control) = widths(i);
        let stacked = !matches!(s.control, Control::Chips(_))
            && text + control + 24.0 > CARD_W - 2.0 * CARD_PAD;
        let h = row_height(s, stacked, displays);
        rows.push(RowLayout {
            setting: i,
            y,
            h,
            stacked,
        });
        y += h;
        let card = cards.last_mut().expect("a card was pushed");
        card.1 = y - card.0;
    }
    PageLayout {
        rows,
        cards,
        titles,
        height: y + PAGE_BOTTOM,
    }
}

/// The row under `y` (page coordinates).
#[cfg(test)]
pub fn row_at(layout: &PageLayout, y: f32) -> Option<&RowLayout> {
    layout.rows.iter().find(|r| y >= r.y && y < r.y + r.h)
}

/// The sidebar entry under a point (window DIPs).
pub fn sidebar_at(x: f32, y: f32) -> Option<Section> {
    if !(SIDE_X..SIDEBAR_W - SIDE_X).contains(&x) || y < SIDE_TOP {
        return None;
    }
    let i = ((y - SIDE_TOP) / SIDE_ROW) as usize;
    let within = (y - SIDE_TOP) - i as f32 * SIDE_ROW < SIDE_ITEM_H;
    Section::ALL.get(i).copied().filter(|_| within)
}

pub fn inside(r: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

fn decimals(step: f64) -> usize {
    (0..6)
        .find(|&d| {
            let scaled = step * 10f64.powi(d as i32);
            (scaled - scaled.round()).abs() < 1e-9
        })
        .unwrap_or(6)
}

fn round_to(v: f64, decimals: usize) -> f64 {
    let p = 10f64.powi(decimals as i32);
    (v * p).round() / p
}

/// Where `value` sits along a slider, 0 to 1.
pub fn slider_fraction(min: f64, max: f64, value: f64) -> f64 {
    if max <= min {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0)
}

/// The value at `fraction` along a slider, on its steps, with no float
/// noise (1.6, not 1.6000000000000001).
pub fn slider_value(min: f64, max: f64, step: f64, fraction: f64) -> f64 {
    let raw = min + fraction.clamp(0.0, 1.0) * (max - min);
    let stepped = min + ((raw - min) / step).round() * step;
    round_to(stepped.clamp(min, max), decimals(step))
}

/// A slider's value as shown: "1,5×", "300 ms".
pub fn format_number(v: f64, step: f64, unit: &str, lang: Lang) -> String {
    let d = decimals(step);
    let mut s = format!("{:.*}", d, round_to(v, d));
    if lang == Lang::Fr {
        s = s.replace('.', ",");
    }
    s + unit
}

/// A speed as the general one's choices name it: "Aucune", "1,5×", "2×".
pub fn speed_name(v: f64, lang: Lang) -> String {
    if v == 0.0 {
        return if lang == Lang::Fr { "Aucune" } else { "Off" }.to_string();
    }
    let s = format!("{}×", round_to(v, 2));
    if lang == Lang::Fr { s.replace('.', ",") } else { s }
}

pub fn number(v: &toml::Value) -> Option<f64> {
    v.as_float().or_else(|| v.as_integer().map(|i| i as f64))
}

/// Which choice `v` is, if any.
pub fn choice_index(opts: &[Opt], v: &toml::Value) -> Option<usize> {
    opts.iter().position(|o| match o.value {
        Val::S(s) => v.as_str() == Some(s),
        // Read back from an f32 setting: 1.5 may come as 1.5000000xx.
        Val::F(f) => number(v).is_some_and(|n| (n - f).abs() < 1e-4),
    })
}

pub fn opt_value(o: &Opt) -> toml_edit::Value {
    match o.value {
        Val::S(s) => s.into(),
        Val::F(f) => f.into(),
    }
}

pub fn number_value(v: f64, integer: bool) -> toml_edit::Value {
    if integer {
        (v.round() as i64).into()
    } else {
        v.into()
    }
}

/// The chips' list once `value` is switched: removed if there, otherwise
/// added before the first chip that comes after it in `opts`' order.
pub fn toggle_chip(current: &[String], opts: &[Opt], value: &str) -> Vec<String> {
    if current.iter().any(|c| c == value) {
        return current.iter().filter(|c| *c != value).cloned().collect();
    }
    let rank = |v: &str| {
        opts.iter()
            .position(|o| matches!(o.value, Val::S(s) if s == v))
            .unwrap_or(usize::MAX)
    };
    let mut out = current.to_vec();
    let at = out
        .iter()
        .position(|c| rank(c) > rank(value))
        .unwrap_or(out.len());
    out.insert(at, value.to_string());
    out
}

pub fn strings(v: &toml::Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_tab_setting_with_start() {
        let s = SETTINGS
            .iter()
            .find(|s| s.table == "alt_tab" && s.key == "style")
            .expect("alt_tab.style setting");
        assert_eq!(s.section, Section::Switching);
        let Control::Choice(opts) = &s.control else { panic!("not a choice") };
        let values: Vec<_> = opts.iter().map(|o| o.value).collect();
        assert_eq!(
            values,
            [Val::S("cards"), Val::S("icons"), Val::S("stage"), Val::S("windows")]
        );
    }

    #[test]
    fn every_setting_key_exists_and_kinds_match() {
        let config = Config::default();
        for s in SETTINGS {
            let v = s
                .current(&config)
                .unwrap_or_else(|| panic!("{}.{} is not a setting", s.table, s.key));
            match &s.control {
                Control::Toggle => assert!(v.is_bool(), "{}", s.key),
                Control::Slider { .. } => assert!(number(&v).is_some(), "{}", s.key),
                Control::Speed => assert_eq!(v.as_str(), Some("auto")),
                Control::Choice(opts) => {
                    assert!(
                        choice_index(opts, &v).is_some(),
                        "{}: the default is not a choice",
                        s.key
                    );
                }
                Control::Chips(_) => assert!(v.is_array(), "{}", s.key),
                Control::Screens => assert_eq!(v.as_str(), Some("all")),
            }
        }
    }

    /// Writes `table.key = value` alone into a file and reads it back.
    fn round_trip(s: &Setting, value: toml_edit::Value) -> toml::Value {
        let text = format!("[{}]\n{} = {}\n", s.table, s.key, value.to_string().trim());
        let (config, error) = config::parse(&text);
        assert_eq!(error, None, "{text}");
        s.current(&config).unwrap()
    }

    #[test]
    fn every_choice_and_slider_end_survives_sanitize() {
        for s in SETTINGS {
            match &s.control {
                Control::Choice(opts) => {
                    for (i, o) in opts.iter().enumerate() {
                        let back = round_trip(s, opt_value(o));
                        assert_eq!(choice_index(opts, &back), Some(i), "{}", s.key);
                    }
                }
                Control::Slider {
                    min, max, integer, ..
                } => {
                    for v in [*min, *max] {
                        let back = number(&round_trip(s, number_value(v, *integer))).unwrap();
                        assert!((back - v).abs() < 1e-4, "{} = {v} came back {back}", s.key);
                    }
                }
                Control::Speed => {
                    let range = s.range().unwrap();
                    for v in [range.min, 1.25, range.max] {
                        assert_eq!(number(&round_trip(s, number_value(v, false))), Some(v));
                    }
                    assert!(s.is_default(&config::parse("").0));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn slider_values_round_to_step() {
        let v = slider_value(1.0, 2.5, 0.05, 0.4);
        assert_eq!(v.to_string(), "1.6");
        assert_eq!(slider_value(0.6, 4.0, 0.1, 0.5).to_string(), "2.3");
        assert_eq!(slider_value(250.0, 5000.0, 250.0, 0.5) % 250.0, 0.0);
        assert_eq!(slider_value(24.0, 96.0, 1.0, 2.0), 96.0);
        assert_eq!(slider_value(24.0, 96.0, 1.0, -1.0), 24.0);
        assert!((slider_fraction(24.0, 96.0, 60.0) - 0.5).abs() < 1e-9);
        assert_eq!(format_number(1.5, 0.05, "×", Lang::Fr), "1,50×");
        assert_eq!(format_number(300.0, 10.0, " ms", Lang::En), "300 ms");
        assert_eq!(speed_name(2.0, Lang::Fr), "2×");
        assert_eq!(speed_name(1.25, Lang::Fr), "1,25×");
        assert_eq!(speed_name(0.0, Lang::En), "Off");
        assert_eq!(number_value(40.0, true).to_string().trim(), "40");
        assert_eq!(number_value(1.1, false).to_string().trim(), "1.1");
    }

    #[test]
    fn choice_index_none_for_unknown_value() {
        assert_eq!(choice_index(SPEEDS, &toml::Value::Float(1.25)), None);
        assert_eq!(choice_index(SPEEDS, &toml::Value::Float(1.5)), Some(3));
        assert_eq!(choice_index(SPEEDS, &toml::Value::Integer(2)), Some(4));
        // An f32 1.5 read back through f64.
        assert_eq!(choice_index(SPEEDS, &toml::Value::Float(1.5f32 as f64)), Some(3));
        assert_eq!(choice_index(AUTO_HIDE, &toml::Value::String("never".into())), Some(2));
        assert_eq!(choice_index(AUTO_HIDE, &toml::Value::String("x".into())), None);
    }

    #[test]
    fn a_wide_control_goes_under_its_text() {
        let dock = section_settings(Section::Dock, &Config::default());
        let narrow = page(&dock, 2, &|_| (100.0, 100.0));
        assert!(narrow.rows.iter().all(|r| !r.stacked));
        let wide = page(&dock, 2, &|_| (200.0, 300.0));
        assert!(wide.rows.iter().all(|r| r.stacked));
        assert!(wide.height > narrow.height);
    }

    #[test]
    fn rows_stack_without_overlap() {
        for section in Section::ALL {
            let shown = section_settings(section, &Config::default());
            assert!(SETTINGS[shown[0]].title.is_some(), "{section:?} starts without a title");
            let p = page(&shown, 3, &|i| (100.0, 50.0 * (i % 8) as f32));
            assert_eq!(p.titles.len(), p.cards.len());
            for (t, c) in p.titles.iter().zip(&p.cards) {
                assert_eq!(t.0 + TITLE_H, c.0);
            }
            assert!(!p.rows.is_empty(), "{section:?} is empty");
            for pair in p.rows.windows(2) {
                assert!(pair[1].y >= pair[0].y + pair[0].h - 0.01);
            }
            for r in &p.rows {
                assert!(
                    p.cards.iter().any(|(t, h)| r.y >= *t && r.y + r.h <= t + h + 0.01),
                    "{section:?}: a row outside its card"
                );
            }
            let last = p.rows.last().unwrap();
            assert!(p.height >= last.y + last.h);
            assert_eq!(row_at(&p, p.rows[0].y + 1.0).map(|r| r.setting), Some(p.rows[0].setting));
        }
    }

    #[test]
    fn defaults_are_recognized() {
        let mut c = Config::default();
        for s in SETTINGS {
            assert!(s.is_default(&c), "{}", s.key);
        }
        c.dock.magnification = 1.5f32 + 1e-7;
        let mag = SETTINGS.iter().find(|s| s.key == "magnification").unwrap();
        assert!(mag.is_default(&c));
        c.dock.magnification = 2.0;
        assert!(!mag.is_default(&c));
        let modules = SETTINGS.iter().find(|s| s.key == "modules").unwrap();
        c.topbar.modules.pop();
        assert!(!modules.is_default(&c));
    }

    #[test]
    fn settings_are_found_by_the_words_people_use() {
        let keys = |q: &str| -> Vec<&str> { search(q).into_iter().map(|i| SETTINGS[i].key).collect() };
        // What it is called, without accents, in either language.
        assert_eq!(keys("corbeille"), ["show_trash"]);
        assert_eq!(keys("recycle bin"), ["show_trash"]);
        assert_eq!(keys("ecrans"), ["monitors", "monitors"]);
        // What it does, in other words.
        assert!(keys("zoom").contains(&"magnification"));
        assert!(keys("repli des fenêtres").contains(&"windows"));
        assert!(keys("minimize").contains(&"windows"));
        assert!(keys("accélérer animation").contains(&"animation_speed"));
        assert!(keys("apparition dock").contains(&"dock"));
        // A choice's name.
        assert_eq!(keys("génie")[0], "minimize_effect");
        assert!(keys("").is_empty() && keys("  ").is_empty() && keys("qqqq").is_empty());
        // Cards stay whole, the one with the setting named so first.
        let alt = search("alt tab");
        assert_eq!(SETTINGS[alt[0]].key, "style");
        let cards: Vec<usize> = search("dock").into_iter().map(card_of).collect();
        let mut once = cards.clone();
        once.dedup();
        let mut unique = once.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(once.len(), unique.len());
    }

    #[test]
    fn settings_without_effect_leave_their_page() {
        let shown = |c: &Config, s: Section| -> Vec<&str> {
            section_settings(s, c).into_iter().map(|i| SETTINGS[i].key).collect()
        };
        let mut c = Config::default();
        assert!(shown(&c, Section::Dock).contains(&"recent_max"));
        assert!(shown(&c, Section::Animations).contains(&"windows"));
        c.dock.show_recent = false;
        c.dock.minimize_into_dock = false;
        assert!(!shown(&c, Section::Dock).contains(&"recent_max"));
        let animations = shown(&c, Section::Animations);
        assert!(!animations.contains(&"windows") && !animations.contains(&"minimize_effect"));
        assert!(animations.contains(&"minimize_into_dock"));
        // Turned off, a part keeps the switch that brings it back.
        c.dock.enabled = false;
        c.topbar.enabled = false;
        assert_eq!(shown(&c, Section::Dock), ["enabled"]);
        assert_eq!(shown(&c, Section::Bar), ["enabled"]);
        for section in Section::ALL {
            assert!(!shown(&c, section).is_empty(), "{section:?}");
        }
        assert!(!search("corbeille").is_empty());
    }

    #[test]
    fn sidebar_entries_are_hit() {
        assert_eq!(sidebar_at(50.0, SIDE_TOP + 5.0), Some(Section::General));
        assert_eq!(sidebar_at(50.0, SIDE_TOP + SIDE_ROW + 5.0), Some(Section::Dock));
        assert_eq!(sidebar_at(50.0, SIDE_TOP + SIDE_ITEM_H + 1.0), None);
        assert_eq!(sidebar_at(250.0, SIDE_TOP + 5.0), None);
    }

    #[test]
    fn chips_keep_their_order() {
        let cur: Vec<String> = ["cpu", "ram", "net"].map(String::from).to_vec();
        assert_eq!(toggle_chip(&cur, MODULES, "gpu"), ["cpu", "gpu", "ram", "net"]);
        assert_eq!(toggle_chip(&cur, MODULES, "net_up"), ["cpu", "ram", "net", "net_up"]);
        assert_eq!(toggle_chip(&cur, MODULES, "ram"), ["cpu", "net"]);
        assert_eq!(chip_columns(), 5);
    }

    #[test]
    fn clock_panel_and_update_settings_are_searchable_in_both_languages() {
        let keys = |q: &str| -> Vec<&str> { search(q).into_iter().map(|i| SETTINGS[i].key).collect() };
        for q in ["horloge", "calendrier", "clock", "calendar", "date", "heure"] {
            assert!(
                keys(q).contains(&"own_clock_panel"),
                "query {q:?} should match own_clock_panel"
            );
        }
        for q in ["mise à jour", "mises à jour", "update", "updates", "version", "github"] {
            assert!(
                keys(q).contains(&"check_updates"),
                "query {q:?} should match check_updates"
            );
        }
    }
}
