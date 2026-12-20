//! Text shown in the top bar for each stats module, and UI strings.

use taskless_monitor::Snapshot;

/// Figure space: as wide as a digit in tabular fonts, so padded numbers
/// keep their width as values change.
const FIGURE_SPACE: char = '\u{2007}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    pub fn from_locale(locale: &str) -> Self {
        if locale.to_ascii_lowercase().starts_with("fr") {
            Lang::Fr
        } else {
            Lang::En
        }
    }

    pub fn t(self, key: &str) -> &'static str {
        let fr = self == Lang::Fr;
        match key {
            "start" => {
                if fr {
                    "Démarrer"
                } else {
                    "Start"
                }
            }
            "trash" => {
                if fr {
                    "Corbeille"
                } else {
                    "Recycle Bin"
                }
            }
            "sound" => {
                if fr {
                    "Son"
                } else {
                    "Sound"
                }
            }
            "outputs" => {
                if fr {
                    "Sortie"
                } else {
                    "Output"
                }
            }
            "apps_sound" => {
                if fr {
                    "Applications"
                } else {
                    "Apps"
                }
            }
            "no_app_sound" => {
                if fr {
                    "Aucune app n'a de son"
                } else {
                    "No app has sound"
                }
            }
            "no_output" => {
                if fr {
                    "Aucune sortie"
                } else {
                    "No output"
                }
            }
            "brightness" => {
                if fr {
                    "Luminosité"
                } else {
                    "Brightness"
                }
            }
            "signal" => "Signal",
            "secured" => {
                if fr {
                    "Sécurisé"
                } else {
                    "Secured"
                }
            }
            "open_network" => {
                if fr {
                    "Ouvert"
                } else {
                    "Open"
                }
            }
            "known_network" => {
                if fr {
                    "Déjà rejoint"
                } else {
                    "Joined before"
                }
            }
            "new_network" => {
                if fr {
                    "Jamais rejoint"
                } else {
                    "Never joined"
                }
            }
            "audio_device" => {
                if fr {
                    "Appareil audio"
                } else {
                    "Audio device"
                }
            }
            "connects_itself" => {
                if fr {
                    "Se connecte de son côté"
                } else {
                    "Connects from its side"
                }
            }
            "connect" => {
                if fr {
                    "Se connecter"
                } else {
                    "Connect"
                }
            }
            "forget_network" => {
                if fr {
                    "Oublier ce réseau"
                } else {
                    "Forget this network"
                }
            }
            "connected" => {
                if fr {
                    "Connecté"
                } else {
                    "Connected"
                }
            }
            "bt_connecting" => {
                if fr {
                    "Connexion…"
                } else {
                    "Connecting…"
                }
            }
            "bt_disconnecting" => {
                if fr {
                    "Déconnexion…"
                } else {
                    "Disconnecting…"
                }
            }
            "bt_failed" => {
                if fr {
                    "Connexion impossible"
                } else {
                    "Couldn't connect"
                }
            }
            "bt_failed_disconnect" => {
                if fr {
                    "Déconnexion impossible"
                } else {
                    "Couldn't disconnect"
                }
            }
            "bt_no_answer" => {
                if fr {
                    "Pas de réponse : l'appareil est-il allumé et à portée ?"
                } else {
                    "No answer: is the device on and in reach?"
                }
            }
            "turn_on_wifi" => {
                if fr {
                    "Activer le Wi-Fi"
                } else {
                    "Turn on Wi-Fi"
                }
            }
            "turn_on_bluetooth" => {
                if fr {
                    "Activer le Bluetooth"
                } else {
                    "Turn on Bluetooth"
                }
            }
            "disconnect" => {
                if fr {
                    "Se déconnecter"
                } else {
                    "Disconnect"
                }
            }
            "known_networks" => if fr { "Réseaux connus" } else { "Known networks" },
            "available_networks" => if fr { "Autres réseaux" } else { "Other networks" },
            "paired_devices" => if fr { "Appareils associés" } else { "Paired devices" },
            "other_devices" => if fr { "Autres appareils" } else { "Other devices" },
            "other_networks" => if fr { "Tous les réseaux…" } else { "All networks…" },
            "add_device" => if fr { "Ajouter un appareil…" } else { "Add a device…" },
            "looking" => if fr { "Recherche…" } else { "Searching…" },
            "pair_in_windows" => if fr { "Associer dans Windows" } else { "Pair in Windows" },
            "wifi_settings" => {
                if fr {
                    "Paramètres Wi-Fi"
                } else {
                    "Wi-Fi settings"
                }
            }
            "bluetooth_settings" => {
                if fr {
                    "Paramètres Bluetooth"
                } else {
                    "Bluetooth settings"
                }
            }
            "unavailable" => {
                if fr {
                    "Indisponible"
                } else {
                    "Unavailable"
                }
            }
            "radio_off" => {
                if fr {
                    "Désactivé"
                } else {
                    "Off"
                }
            }
            "radio_on" => {
                if fr {
                    "Activé"
                } else {
                    "On"
                }
            }
            "not_connected" => {
                if fr {
                    "Non connecté"
                } else {
                    "Not connected"
                }
            }
            "system_sounds" => {
                if fr {
                    "Sons système"
                } else {
                    "System sounds"
                }
            }
            "open" => {
                if fr {
                    "Ouvrir"
                } else {
                    "Open"
                }
            }
            "new_window" => {
                if fr {
                    "Nouvelle fenêtre"
                } else {
                    "New window"
                }
            }
            "keep" => {
                if fr {
                    "Garder dans le Dock"
                } else {
                    "Keep in Dock"
                }
            }
            "unpin" => {
                if fr {
                    "Retirer du Dock"
                } else {
                    "Remove from Dock"
                }
            }
            "forget" => {
                if fr {
                    "Retirer des récents"
                } else {
                    "Remove from recents"
                }
            }
            "refresh_scaling" => {
                if fr {
                    "Rétablir la netteté"
                } else {
                    "Refresh display scaling"
                }
            }
            "close" => {
                if fr {
                    "Fermer la fenêtre"
                } else {
                    "Close window"
                }
            }
            "close_all" => {
                if fr {
                    "Fermer toutes les fenêtres"
                } else {
                    "Close all windows"
                }
            }
            "taskmgr" => {
                if fr {
                    "Gestionnaire des tâches"
                } else {
                    "Task Manager"
                }
            }
            "config" => {
                if fr {
                    "Réglages…"
                } else {
                    "Settings…"
                }
            }
            "quit" => {
                if fr {
                    "Quitter Taskless"
                } else {
                    "Quit Taskless"
                }
            }
            "search" => {
                if fr {
                    "Rechercher des apps, fichiers et dossiers"
                } else {
                    "Search apps, files and folders"
                }
            }
            "pinned" => {
                if fr {
                    "Épinglées"
                } else {
                    "Pinned"
                }
            }
            "all_apps" => {
                if fr {
                    "Toutes les apps"
                } else {
                    "All apps"
                }
            }
            "open_location" => {
                if fr {
                    "Ouvrir l'emplacement"
                } else {
                    "Open location"
                }
            }
            "more_options" => {
                if fr {
                    "Plus d'options"
                } else {
                    "More options"
                }
            }
            "start_pin" => {
                if fr {
                    "Épingler au menu Démarrer"
                } else {
                    "Pin to Start"
                }
            }
            "start_unpin" => {
                if fr {
                    "Détacher du menu Démarrer"
                } else {
                    "Unpin from Start"
                }
            }
            "recent_apps" => {
                if fr {
                    "Récents"
                } else {
                    "Recent"
                }
            }
            "files" => {
                if fr {
                    "Fichiers et dossiers"
                } else {
                    "Files and folders"
                }
            }
            "no_results" => {
                if fr {
                    "Aucun résultat"
                } else {
                    "No results"
                }
            }
            "loading" => {
                if fr {
                    "Chargement…"
                } else {
                    "Loading…"
                }
            }
            "settings" => {
                if fr {
                    "Paramètres"
                } else {
                    "Settings"
                }
            }
            "sleep" => {
                if fr {
                    "Veille"
                } else {
                    "Sleep"
                }
            }
            "restart" => {
                if fr {
                    "Redémarrer"
                } else {
                    "Restart"
                }
            }
            "shutdown" => {
                if fr {
                    "Arrêter"
                } else {
                    "Shut down"
                }
            }
            "sign_out" => {
                if fr {
                    "Se déconnecter"
                } else {
                    "Sign out"
                }
            }
            "hw_cpu" => "CPU",
            "hw_gpu" => "GPU",
            "hw_ram" => "RAM",
            "hw_processor" => {
                if fr {
                    "Processeur"
                } else {
                    "Processor"
                }
            }
            "hw_graphics" => {
                if fr {
                    "Processeur graphique"
                } else {
                    "Graphics"
                }
            }
            "hw_no_gpu" => {
                if fr {
                    "Aucun GPU détecté"
                } else {
                    "No GPU detected"
                }
            }
            "hw_no_gpu_desc" => {
                if fr {
                    "Les compteurs graphiques ne sont pas disponibles."
                } else {
                    "Graphics counters are not available."
                }
            }
            "hw_gpu_processes" => {
                if fr {
                    "Processus GPU"
                } else {
                    "GPU processes"
                }
            }
            "hw_no_gpu_processes" => {
                if fr {
                    "Aucune activité GPU par processus"
                } else {
                    "No active GPU processes"
                }
            }
            "hw_connected" => {
                if fr {
                    "Connecté"
                } else {
                    "Connected"
                }
            }
            "hw_memory" => {
                if fr {
                    "Mémoire"
                } else {
                    "Memory"
                }
            }
            "hw_network" => {
                if fr {
                    "Réseau"
                } else {
                    "Network"
                }
            }
            "hw_usage" => {
                if fr {
                    "Utilisation"
                } else {
                    "Usage"
                }
            }
            "hw_frequency" => {
                if fr {
                    "Fréquence"
                } else {
                    "Frequency"
                }
            }
            "hw_cores" => {
                if fr {
                    "Cœurs"
                } else {
                    "Cores"
                }
            }
            "hw_vram" => "VRAM",
            "hw_temperature" => {
                if fr {
                    "Température"
                } else {
                    "Temperature"
                }
            }
            "hw_power" => {
                if fr {
                    "Puissance"
                } else {
                    "Power"
                }
            }
            "hw_fan" => {
                if fr {
                    "Ventilateur"
                } else {
                    "Fan"
                }
            }
            "hw_clock" => {
                if fr {
                    "Horloge"
                } else {
                    "Clock"
                }
            }
            "hw_used" => {
                if fr {
                    "Utilisée"
                } else {
                    "Used"
                }
            }
            "hw_available" => {
                if fr {
                    "Disponible"
                } else {
                    "Available"
                }
            }
            "hw_total" => "Total",
            "hw_committed" => {
                if fr {
                    "Validée"
                } else {
                    "Committed"
                }
            }
            "hw_cached" => {
                if fr {
                    "Cache"
                } else {
                    "Cached"
                }
            }
            "hw_download" => {
                if fr {
                    "Réception"
                } else {
                    "Download"
                }
            }
            "hw_upload" => {
                if fr {
                    "Envoi"
                } else {
                    "Upload"
                }
            }
            "hw_link_speed" => {
                if fr {
                    "Vitesse de liaison"
                } else {
                    "Link speed"
                }
            }
            "hw_since_boot" => {
                if fr {
                    "Depuis le démarrage"
                } else {
                    "Since boot"
                }
            }
            "hw_disconnected" => {
                if fr {
                    "Déconnecté"
                } else {
                    "Disconnected"
                }
            }
            "hw_top_processes" => {
                if fr {
                    "Processus principaux"
                } else {
                    "Top processes"
                }
            }
            "hw_no_processes" => {
                if fr {
                    "Aucun processus actif"
                } else {
                    "No active processes"
                }
            }
            "hw_waiting" => {
                if fr {
                    "Collecte des mesures…"
                } else {
                    "Collecting samples…"
                }
            }
            "hw_now" => {
                if fr {
                    "Maintenant"
                } else {
                    "Now"
                }
            }
            "hw_open_taskmgr" => {
                if fr {
                    "Ouvrir le Gestionnaire des tâches"
                } else {
                    "Open Task Manager"
                }
            }
            "hw_integrated" => {
                if fr {
                    "Intégré"
                } else {
                    "Integrated"
                }
            }
            "hw_discrete" => {
                if fr {
                    "Dédié"
                } else {
                    "Discrete"
                }
            }
            _ => "",
        }
    }

    fn decimal(self) -> char {
        if self == Lang::Fr { ',' } else { '.' }
    }

    fn unit(self, base: &str) -> String {
        // French uses octets: Go, Mo, Ko.
        if self == Lang::Fr {
            base.replace('B', "o")
        } else {
            base.to_string()
        }
    }
}

fn number(v: f64, decimals: usize, lang: Lang) -> String {
    format!("{v:.decimals$}").replace('.', &lang.decimal().to_string())
}

fn percent(v: f32) -> String {
    let n = v.round().clamp(0.0, 100.0) as u32;
    let digits = n.to_string();
    // Pad to two figures; 100% is rare enough to be allowed one more.
    let pad: String = std::iter::repeat_n(FIGURE_SPACE, 2 - digits.len().min(2)).collect();
    format!("{pad}{digits}%")
}

pub fn rate(bytes_per_sec: f64, lang: Lang) -> String {
    let kb = bytes_per_sec / 1000.0;
    if kb < 1000.0 {
        format!("{} {}", number(kb, 0, lang), lang.unit("KB/s"))
    } else if kb < 10_000.0 {
        format!("{} {}", number(kb / 1000.0, 1, lang), lang.unit("MB/s"))
    } else {
        format!("{} {}", number(kb / 1000.0, 0, lang), lang.unit("MB/s"))
    }
}

/// Human-readable binary byte size (`o/Ko/Mo/Go/To` in French, `B/KB/MB/GB/TB`
/// in English).
pub fn bytes(b: u64, lang: Lang) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TIB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
    if b >= (1u64 << 40) {
        let tb = b as f64 / TIB;
        let decimals = usize::from(tb < 100.0);
        format!("{} {}", number(tb, decimals, lang), lang.unit("TB"))
    } else if b >= (1u64 << 30) {
        let gb = b as f64 / GIB;
        let decimals = usize::from(gb < 100.0);
        format!("{} {}", number(gb, decimals, lang), lang.unit("GB"))
    } else if b >= (1u64 << 20) {
        let mb = b as f64 / MIB;
        let decimals = usize::from(mb < 10.0);
        format!("{} {}", number(mb, decimals, lang), lang.unit("MB"))
    } else if b >= (1u64 << 10) {
        let kb = b as f64 / KIB;
        format!("{} {}", number(kb, 0, lang), lang.unit("KB"))
    } else {
        format!("{b} {}", lang.unit("B"))
    }
}

/// Pair of binary byte values sharing a unit (`18,6 / 36,8 Go`, `18.6 / 36.8 GB`).
pub fn bytes_pair(used: u64, total: u64, lang: Lang) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    const MIB: f64 = (1u64 << 20) as f64;
    if total >= (1u64 << 30) {
        let u = used as f64 / GIB;
        let t = total as f64 / GIB;
        let u_dec = usize::from(u < 100.0);
        let t_dec = usize::from(t < 100.0);
        format!(
            "{} / {} {}",
            number(u, u_dec, lang),
            number(t, t_dec, lang),
            lang.unit("GB")
        )
    } else if total >= (1u64 << 20) {
        format!(
            "{} / {} {}",
            number(used as f64 / MIB, 0, lang),
            number(total as f64 / MIB, 0, lang),
            lang.unit("MB")
        )
    } else {
        format!("{} / {}", bytes(used, lang), bytes(total, lang))
    }
}

/// Network link speed in bits per second (`1 Gbit/s`, `2,5 Gbit/s`, `100 Mbit/s`).
pub fn link_speed(bps: u64, lang: Lang) -> String {
    if bps >= 1_000_000_000 {
        let g = bps as f64 / 1_000_000_000.0;
        let tenths = (g * 10.0).round() as u64;
        if tenths.is_multiple_of(10) {
            format!("{} Gbit/s", tenths / 10)
        } else {
            format!("{} Gbit/s", number(tenths as f64 / 10.0, 1, lang))
        }
    } else if bps >= 1_000_000 {
        format!("{:.0} Mbit/s", bps as f64 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{:.0} kbit/s", bps as f64 / 1_000.0)
    } else {
        format!("{bps} bit/s")
    }
}

/// Frequency in GHz with two decimal places (`4,65 GHz` / `4.65 GHz`).
pub fn freq_ghz(mhz: f32, lang: Lang) -> String {
    let v = if mhz.is_finite() {
        mhz.max(0.0) as f64
    } else {
        0.0
    };
    format!("{} GHz", number(v / 1000.0, 2, lang))
}

/// Frequency rounded to whole MHz (`2520 MHz`).
pub fn freq_mhz(mhz: f32) -> String {
    let v = if mhz.is_finite() {
        mhz.max(0.0).round() as u32
    } else {
        0
    };
    format!("{v} MHz")
}

/// Temperature rounded to whole degrees Celsius (`52 °C`).
pub fn temp_c(c: f32) -> String {
    let v = if c.is_finite() { c.round() as i32 } else { 0 };
    format!("{v} °C")
}

/// Power draw in watts (`41 W`, `41,2 W` / `41.2 W`).
pub fn power_w(w: f32, lang: Lang) -> String {
    let v = if w.is_finite() {
        w.max(0.0) as f64
    } else {
        0.0
    };
    let tenths = (v * 10.0).round() as u64;
    if v >= 100.0 || tenths.is_multiple_of(10) {
        format!("{} W", v.round() as u64)
    } else {
        format!("{} W", number(tenths as f64 / 10.0, 1, lang))
    }
}

/// Whole percentage for detail panels (`38 %` in French, `38%` in English).
pub fn percent_int(v: f32, lang: Lang) -> String {
    let clamped = if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let n = clamped.round() as u32;
    let suffix = if lang == Lang::Fr { " %" } else { "%" };
    format!("{n}{suffix}")
}

/// Exact percentage for detail panels (`12,4 %` / `12.4%`, or `12 %` / `12%`
/// when whole).
pub fn percent_exact(v: f32, lang: Lang) -> String {
    let clamped = if v.is_finite() {
        v.clamp(0.0, 100.0) as f64
    } else {
        0.0
    };
    let tenths = (clamped * 10.0).round() as u64;
    let suffix = if lang == Lang::Fr { " %" } else { "%" };
    if tenths.is_multiple_of(10) {
        format!("{}{suffix}", tenths / 10)
    } else {
        format!("{}{suffix}", number(tenths as f64 / 10.0, 1, lang))
    }
}

/// Text for one module, or None when the machine cannot provide it.
pub fn module(name: &str, s: &Snapshot, lang: Lang) -> Option<String> {
    let gpu = s.primary_gpu();
    Some(match name {
        "cpu" => format!("CPU {}", percent(s.cpu.usage)),
        "cpu_freq" => format!(
            "{} GHz",
            number(s.cpu.frequency_mhz? as f64 / 1000.0, 1, lang)
        ),
        "gpu" => format!("GPU {}", percent(gpu?.usage)),
        "gpu_temp" => format!("{:.0}°C", gpu?.temperature_c?),
        "gpu_power" => format!("{:.0} W", gpu?.power_w?),
        "ram" => format!("RAM {}", percent(s.memory.usage())),
        "vram" => {
            let g = gpu?;
            format!(
                "VRAM {} {}",
                number(g.dedicated_used_bytes as f64 / (1u64 << 30) as f64, 1, lang),
                lang.unit("GB")
            )
        }
        "net" => format!(
            "↓ {}  ↑ {}",
            rate(s.network.rx_bytes_per_sec, lang),
            rate(s.network.tx_bytes_per_sec, lang)
        ),
        "net_down" => format!("↓ {}", rate(s.network.rx_bytes_per_sec, lang)),
        "net_up" => format!("↑ {}", rate(s.network.tx_bytes_per_sec, lang)),
        _ => return None,
    })
}

/// The widest text a module can show, to reserve a stable width for it.
pub fn template(name: &str, lang: Lang) -> &'static str {
    match (name, lang) {
        ("cpu", _) => "CPU 100%",
        ("cpu_freq", _) => "8,8 GHz",
        ("gpu", _) => "GPU 100%",
        ("gpu_temp", _) => "100°C",
        ("gpu_power", _) => "888 W",
        ("ram", _) => "RAM 100%",
        ("vram", _) => "VRAM 88,8 Go",
        ("net", _) => "↓ 888 Ko/s  ↑ 888 Ko/s",
        ("net_down" | "net_up", _) => "↓ 888 Ko/s",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use taskless_monitor::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            cpu: CpuStats {
                usage: 12.4,
                per_core: vec![],
                frequency_mhz: Some(5403.0),
                ..Default::default()
            },
            memory: MemoryStats {
                used_bytes: 46,
                total_bytes: 100,
                ..Default::default()
            },
            gpus: vec![GpuStats {
                name: "RTX".into(),
                usage: 38.0,
                dedicated_used_bytes: 6_657_199_308,
                dedicated_total_bytes: 16 << 30,
                temperature_c: Some(52.4),
                power_w: Some(41.0),
                ..Default::default()
            }],
            network: NetworkStats {
                rx_bytes_per_sec: 24_300_000.0,
                tx_bytes_per_sec: 850.0,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn formats_modules_in_french() {
        let s = snapshot();
        let f = |m| module(m, &s, Lang::Fr).unwrap();
        assert_eq!(f("cpu"), "CPU 12%");
        assert_eq!(f("gpu"), "GPU 38%");
        assert_eq!(f("ram"), "RAM 46%");
        assert_eq!(f("vram"), "VRAM 6,2 Go");
        assert_eq!(f("gpu_temp"), "52°C");
        assert_eq!(f("cpu_freq"), "5,4 GHz");
        assert_eq!(f("net"), "↓ 24 Mo/s  ↑ 1 Ko/s");
    }

    #[test]
    fn formats_rates_in_english() {
        assert_eq!(rate(2_450_000.0, Lang::En), "2.5 MB/s");
        assert_eq!(rate(120_000.0, Lang::En), "120 KB/s");
    }

    #[test]
    fn missing_sensors_hide_their_module() {
        let mut s = snapshot();
        s.gpus.clear();
        assert_eq!(module("gpu", &s, Lang::Fr), None);
        assert_eq!(module("bogus", &s, Lang::Fr), None);
    }

    #[test]
    fn percent_keeps_two_figures() {
        assert_eq!(percent(100.0), "100%");
        assert_eq!(percent(5.0), "\u{2007}5%");
    }

    #[test]
    fn formats_bytes_in_fr_and_en() {
        assert_eq!(bytes(0, Lang::Fr), "0 o");
        assert_eq!(bytes(0, Lang::En), "0 B");
        assert_eq!(bytes(512, Lang::Fr), "512 o");
        assert_eq!(bytes(512, Lang::En), "512 B");
        assert_eq!(bytes(84 << 10, Lang::Fr), "84 Ko");
        assert_eq!(bytes(84 << 10, Lang::En), "84 KB");
        assert_eq!(bytes(512 << 20, Lang::Fr), "512 Mo");
        assert_eq!(bytes(512 << 20, Lang::En), "512 MB");
        assert_eq!(bytes((4.2 * (1u64 << 20) as f64) as u64, Lang::Fr), "4,2 Mo");
        assert_eq!(bytes((4.2 * (1u64 << 20) as f64) as u64, Lang::En), "4.2 MB");
        let g12_6 = (12.6 * (1u64 << 30) as f64).round() as u64;
        assert_eq!(bytes(g12_6, Lang::Fr), "12,6 Go");
        assert_eq!(bytes(g12_6, Lang::En), "12.6 GB");
        assert_eq!(bytes(128 << 30, Lang::Fr), "128 Go");
        assert_eq!(bytes(128 << 30, Lang::En), "128 GB");
        let t1_5 = (1.5 * (1u64 << 40) as f64).round() as u64;
        assert_eq!(bytes(t1_5, Lang::Fr), "1,5 To");
        assert_eq!(bytes(t1_5, Lang::En), "1.5 TB");
    }

    #[test]
    fn formats_link_speed_in_fr_and_en() {
        assert_eq!(link_speed(1_000_000_000, Lang::Fr), "1 Gbit/s");
        assert_eq!(link_speed(1_000_000_000, Lang::En), "1 Gbit/s");
        assert_eq!(link_speed(2_500_000_000, Lang::Fr), "2,5 Gbit/s");
        assert_eq!(link_speed(2_500_000_000, Lang::En), "2.5 Gbit/s");
        assert_eq!(link_speed(10_000_000_000, Lang::Fr), "10 Gbit/s");
        assert_eq!(link_speed(100_000_000, Lang::Fr), "100 Mbit/s");
        assert_eq!(link_speed(100_000_000, Lang::En), "100 Mbit/s");
        assert_eq!(link_speed(56_000, Lang::En), "56 kbit/s");
        assert_eq!(link_speed(500, Lang::Fr), "500 bit/s");
    }

    #[test]
    fn formats_hardware_telemetry_helpers() {
        assert_eq!(freq_ghz(4650.0, Lang::Fr), "4,65 GHz");
        assert_eq!(freq_ghz(4650.0, Lang::En), "4.65 GHz");
        assert_eq!(freq_mhz(2520.4), "2520 MHz");
        assert_eq!(temp_c(52.4), "52 °C");
        assert_eq!(temp_c(52.6), "53 °C");
        assert_eq!(power_w(41.0, Lang::Fr), "41 W");
        assert_eq!(power_w(41.2, Lang::Fr), "41,2 W");
        assert_eq!(power_w(41.2, Lang::En), "41.2 W");
        assert_eq!(power_w(250.4, Lang::Fr), "250 W");
        assert_eq!(percent_exact(12.4, Lang::Fr), "12,4 %");
        assert_eq!(percent_exact(12.4, Lang::En), "12.4%");
        assert_eq!(percent_exact(12.0, Lang::Fr), "12 %");
        assert_eq!(percent_exact(12.0, Lang::En), "12%");
        assert_eq!(percent_exact(100.0, Lang::Fr), "100 %");
        assert_eq!(percent_exact(100.0, Lang::En), "100%");
        assert_eq!(percent_exact(f32::NAN, Lang::En), "0%");
        assert_eq!(percent_int(38.4, Lang::Fr), "38 %");
        assert_eq!(percent_int(38.4, Lang::En), "38%");
        assert_eq!(percent_int(f32::NAN, Lang::Fr), "0 %");
        let u18_6 = (18.6 * (1u64 << 30) as f64).round() as u64;
        let t36_8 = (36.8 * (1u64 << 30) as f64).round() as u64;
        assert_eq!(bytes_pair(u18_6, t36_8, Lang::Fr), "18,6 / 36,8 Go");
        assert_eq!(bytes_pair(u18_6, t36_8, Lang::En), "18.6 / 36.8 GB");
    }

    #[test]
    fn hardware_translations_present_in_fr_and_en() {
        let keys = [
            "hw_cpu",
            "hw_gpu",
            "hw_memory",
            "hw_network",
            "hw_usage",
            "hw_frequency",
            "hw_cores",
            "hw_vram",
            "hw_temperature",
            "hw_power",
            "hw_fan",
            "hw_clock",
            "hw_used",
            "hw_available",
            "hw_total",
            "hw_committed",
            "hw_cached",
            "hw_download",
            "hw_upload",
            "hw_link_speed",
            "hw_since_boot",
            "hw_disconnected",
            "hw_top_processes",
            "hw_no_processes",
            "hw_waiting",
            "hw_now",
            "hw_open_taskmgr",
            "hw_integrated",
            "hw_discrete",
        ];
        for key in keys {
            assert!(!Lang::Fr.t(key).is_empty(), "missing Fr translation for {key}");
            assert!(!Lang::En.t(key).is_empty(), "missing En translation for {key}");
        }
        assert_eq!(Lang::Fr.t("hw_download"), "Réception");
        assert_eq!(Lang::En.t("hw_download"), "Download");
        assert_eq!(Lang::Fr.t("hw_since_boot"), "Depuis le démarrage");
        assert_eq!(Lang::En.t("hw_since_boot"), "Since boot");
        assert_eq!(Lang::Fr.t("hw_open_taskmgr"), "Ouvrir le Gestionnaire des tâches");
        assert_eq!(Lang::En.t("hw_open_taskmgr"), "Open Task Manager");
    }
}
