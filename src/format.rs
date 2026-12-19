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
            "nothing_playing" => {
                if fr {
                    "Rien en lecture"
                } else {
                    "Nothing playing"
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
            },
            memory: MemoryStats {
                used_bytes: 46,
                total_bytes: 100,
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
            },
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
}
