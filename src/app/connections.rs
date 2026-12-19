//! Build the two connection lists from Windows snapshots. A heading is
//! never an action, so left and right clicks use the same row indices.

use super::{BtPending, RadioChoice, RadioEntry};
use crate::control::LinkGroup::{self, *};
use crate::format::Lang;
use crate::shell::bluetooth::{AudioDevice, Discovery, Nearby};
use crate::shell::radios::{Kind, Links, Network};

pub(super) struct Search {
    pub discovery: Discovery,
    pub nearby: Nearby,
    pub audio: Vec<AudioDevice>,
}

fn row(group: LinkGroup, glyph: char, label: &str, choice: RadioChoice) -> RadioEntry {
    RadioEntry {
        group,
        glyph,
        label: label.to_string(),
        on: group == Active,
        secured: false,
        ghost: None,
        choice,
        forget: None,
        detail: String::new(),
        note: String::new(),
        busy: false,
        alert: false,
    }
}

// Leave room for a nearby option even when many profiles are saved.
// Never displace an active connection with an unknown one.
fn limit(rows: &mut Vec<RadioEntry>) {
    const MAX: usize = 8;
    if rows.len() > MAX {
        if rows[MAX - 1].group == Known
            && let Some(i) = rows.iter().position(|r| r.group == New)
        {
            rows.swap(MAX - 1, i);
        }
        rows.truncate(MAX);
    }
}

pub(super) fn wifi(lang: Lang, networks: Option<Vec<Network>>) -> Vec<RadioEntry> {
    let mut rows = Vec::new();
    if let Some(networks) = networks {
        for n in networks {
            let group = if n.connected {
                Active
            } else if n.known() {
                Known
            } else {
                New
            };
            let glyph = match n.signal {
                0..=25 => '\u{E872}',
                26..=50 => '\u{E873}',
                51..=75 => '\u{E874}',
                _ => '\u{E701}',
            };
            let choice = match (&n.profile, n.connected) {
                (_, true) => RadioChoice::Leave,
                (Some(p), false) => RadioChoice::Join(p.clone()),
                (None, false) => RadioChoice::Open("ms-availablenetworks:"),
            };
            let status = match group {
                Active => "connected",
                Known => "known_network",
                _ => "new_network",
            };
            rows.push(RadioEntry {
                secured: n.secured,
                ghost: (glyph != '\u{E701}').then_some('\u{E701}'),
                detail: format!(
                    "{} {} % · {} · {}",
                    lang.t("signal"),
                    n.signal,
                    lang.t(if n.secured { "secured" } else { "open_network" }),
                    lang.t(status)
                ),
                forget: n.profile,
                ..row(group, glyph, &n.ssid, choice)
            });
        }
        // The WLAN layer already orders by connection, profile and signal.
        limit(&mut rows);
        rows.push(row(
            Other,
            '\u{E712}',
            lang.t("other_networks"),
            RadioChoice::Open("ms-availablenetworks:"),
        ));
    } else {
        rows.push(row(
            Other,
            '\u{E701}',
            lang.t("turn_on_wifi"),
            RadioChoice::Toggle(Kind::Wifi),
        ));
    }
    rows.push(row(
        Settings,
        '\u{E713}',
        lang.t("wifi_settings"),
        RadioChoice::Open("ms-settings:network-wifi"),
    ));
    rows
}

pub(super) fn bluetooth(
    lang: Lang,
    links: &Links,
    scan: Option<(&[AudioDevice], &Nearby)>,
    pending: Option<&BtPending>,
) -> Vec<RadioEntry> {
    let mut rows = Vec::new();
    if let Some((audio, nearby)) = scan {
        // Audio endpoints and the two Bluetooth transports can format the
        // same display name differently. Keep the original name for audio.
        let same = |a: &str, b: &str| {
            a.split_whitespace()
                .map(str::to_lowercase)
                .eq(b.split_whitespace().map(str::to_lowercase))
        };
        let connected = |name: &str| links.devices.iter().any(|d| same(d, name));
        let group = |on| if on { Active } else { Known };
        for d in audio {
            if d.name.trim().is_empty() || rows.iter().any(|r: &RadioEntry| same(&r.label, &d.name))
            {
                continue;
            }
            let on = d.connected
                || connected(&d.name)
                || links
                    .paired
                    .iter()
                    .any(|(name, active)| *active && same(name, &d.name));
            let pending = pending.filter(|p| p.name == d.name);
            let (note, busy) = match pending {
                Some(p) if p.failed => (
                    lang.t(if p.connect {
                        "bt_failed"
                    } else {
                        "bt_failed_disconnect"
                    }),
                    false,
                ),
                Some(p) => (
                    lang.t(if p.connect {
                        "bt_connecting"
                    } else {
                        "bt_disconnecting"
                    }),
                    true,
                ),
                None => ("", false),
            };
            let alert = pending.is_some_and(|p| p.failed);
            let detail = if alert {
                lang.t("bt_no_answer").to_string()
            } else {
                format!(
                    "{} · {}",
                    lang.t("audio_device"),
                    lang.t(if on { "connected" } else { "not_connected" })
                )
            };
            rows.push(RadioEntry {
                note: note.into(),
                busy,
                alert,
                detail,
                ..row(
                    group(on),
                    '\u{E7F5}',
                    &d.name,
                    RadioChoice::Audio(d.name.clone(), !on),
                )
            });
        }
        for (name, on) in links
            .paired
            .iter()
            .map(|(name, on)| (name, *on))
            .chain(links.devices.iter().map(|n| (n, true)))
        {
            if name.trim().is_empty() || rows.iter().any(|r| same(&r.label, name)) {
                continue;
            }
            let on = on || connected(name);
            rows.push(RadioEntry {
                detail: format!(
                    "{} · {}",
                    lang.t(if on { "connected" } else { "not_connected" }),
                    lang.t("connects_itself")
                ),
                ..row(
                    group(on),
                    '\u{E702}',
                    name,
                    RadioChoice::Open("ms-settings:bluetooth"),
                )
            });
        }
        rows.sort_by_key(|r| !r.on);
        for name in &nearby.names {
            if !name.trim().is_empty() && !rows.iter().any(|r| same(&r.label, name)) {
                rows.push(RadioEntry {
                    detail: lang.t("pair_in_windows").into(),
                    ..row(New, '\u{E702}', name, RadioChoice::Pair)
                });
            }
        }
        limit(&mut rows);
        if !rows.iter().any(|r| r.group == New) {
            rows.push(RadioEntry {
                note: if nearby.available && nearby.searching {
                    lang.t("looking").into()
                } else {
                    String::new()
                },
                ..row(Other, '\u{E710}', lang.t("add_device"), RadioChoice::Pair)
            });
        }
    } else {
        rows.push(row(
            Other,
            '\u{E702}',
            lang.t("turn_on_bluetooth"),
            RadioChoice::Toggle(Kind::Bluetooth),
        ));
    }
    rows.push(row(
        Settings,
        '\u{E713}',
        lang.t("bluetooth_settings"),
        RadioChoice::Open("ms-settings:bluetooth"),
    ));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(rows: &[RadioEntry]) -> Vec<LinkGroup> {
        rows.iter().map(|r| r.group).collect()
    }

    #[test]
    fn active_and_saved_wifi_keep_their_own_actions() {
        let network = |name: &str, connected, profile: Option<&str>| Network {
            ssid: name.into(),
            signal: 80,
            secured: true,
            profile: profile.map(str::to_string),
            connected,
        };
        let rows = wifi(
            Lang::En,
            Some(vec![
                network("Temporary", true, None),
                network("Work", false, Some("Work profile")),
                network("Cafe", false, None),
            ]),
        );
        assert_eq!(groups(&rows), [Active, Known, New, Other, Settings]);
        assert!(rows[0].on && matches!(rows[0].choice, RadioChoice::Leave));
        assert!(matches!(&rows[1].choice, RadioChoice::Join(s) if s == "Work profile"));
        assert_eq!(rows[1].forget.as_deref(), Some("Work profile"));
        assert!(matches!(
            rows[2].choice,
            RadioChoice::Open("ms-availablenetworks:")
        ));
        assert!(rows[2].forget.is_none());
    }

    #[test]
    fn bluetooth_merges_transports_and_keeps_audio_controls() {
        let links = Links {
            paired: vec![("Keyboard".into(), false), ("Stéréo  1".into(), true)],
            devices: vec!["Pen".into()],
            ..Links::default()
        };
        let audio = [AudioDevice {
            name: "Stéréo 1".into(),
            connected: false,
        }];
        let nearby = Nearby {
            names: vec![" STÉRÉO 1 ".into(), "Keyboard".into(), "Phone".into()],
            ..Nearby::default()
        };
        let rows = bluetooth(Lang::Fr, &links, Some((&audio, &nearby)), None);
        assert_eq!(groups(&rows), [Active, Active, Known, New, Settings]);
        assert!(matches!(&rows[0].choice, RadioChoice::Audio(n, false) if n == "Stéréo 1"));
        assert_eq!(rows[3].label, "Phone");
        assert!(matches!(rows[3].choice, RadioChoice::Pair));
        assert_eq!(rows[4].label, "Paramètres Bluetooth");
    }

    #[test]
    fn no_empty_headers_when_off_or_nothing_is_in_range() {
        let links = Links::default();
        let idle = Nearby::default();
        assert_eq!(groups(&wifi(Lang::En, None)), [Other, Settings]);
        assert_eq!(
            groups(&bluetooth(Lang::En, &links, None, None)),
            [Other, Settings]
        );
        let rows = bluetooth(Lang::En, &links, Some((&[], &idle)), None);
        assert_eq!(groups(&rows), [Other, Settings]);
        assert!(matches!(rows[0].choice, RadioChoice::Pair));
        assert_eq!(rows[0].note, "");
    }

    #[test]
    fn a_full_list_still_shows_a_new_device_and_the_settings() {
        let links = Links {
            paired: (0..10).map(|i| (format!("Speaker {i}"), i == 5)).collect(),
            ..Links::default()
        };
        let nearby = Nearby {
            names: vec!["Phone".into()],
            ..Nearby::default()
        };
        let rows = bluetooth(Lang::En, &links, Some((&[], &nearby)), None);
        assert_eq!(rows.len(), 9);
        assert_eq!(rows[0].label, "Speaker 5");
        assert_eq!(rows[7].group, New);
        assert_eq!(rows[8].group, Settings);
    }
}
