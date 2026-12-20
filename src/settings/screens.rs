//! A click on a display starts an explicit list. A click on either
//! preset switches back to following Windows as monitors come and go.
use super::{CARD_PAD, CARD_W, CARD_X, CHIP_GAP, CHIP_H, CHIP_W, Lang, Rect, Section};
use crate::config::{Config, Monitors};
use crate::settings_model::{SCREEN_COLUMNS, SCREENS_LABEL_H};
use crate::win;

#[derive(Default, PartialEq)]
pub(super) struct Screens {
    /// Stable IDs paired with the display names shown in Settings.
    displays: Vec<(String, String)>,
}

pub(super) fn setting(config: &Config, section: Section) -> &Monitors {
    match section {
        Section::Dock => &config.dock.monitors,
        Section::Bar => &config.topbar.monitors,
        _ => unreachable!("only the dock and top bar have a screen selector"),
    }
}

impl Screens {
    /// `needed`: the page has a screen selector.
    pub fn read(needed: bool, lang: Lang) -> Self {
        if !needed {
            return Self::default();
        }
        let displays = win::monitors()
            .iter()
            .map(|m| {
                let (id, model) = m.display_info();
                let n = m.number();
                let mut label = if model == format!("DISPLAY{n}") {
                    if lang == Lang::Fr {
                        format!("Écran {n}")
                    } else {
                        format!("Display {n}")
                    }
                } else {
                    format!("{n}  ·  {model}")
                };
                if m.primary {
                    label.push_str(if lang == Lang::Fr {
                        " (principal)"
                    } else {
                        " (main)"
                    });
                }
                (id, label)
            })
            .collect();
        Self { displays }
    }

    pub fn len(&self) -> usize {
        self.displays.len()
    }

    pub fn labels(&self, lang: Lang) -> impl Iterator<Item = &str> {
        let presets = if lang == Lang::Fr {
            ["Tous", "Principal"]
        } else {
            ["All", "Main"]
        };
        presets
            .into_iter()
            .chain(self.displays.iter().map(|(_, label)| label.as_str()))
    }

    pub fn active(&self, current: &Monitors) -> Vec<bool> {
        let mut active = vec![false; 2 + self.len()];
        match current {
            Monitors::All => active[0] = true,
            Monitors::Primary => active[1] = true,
            Monitors::Selected(ids) => {
                for (i, (id, _)) in self.displays.iter().enumerate() {
                    active[2 + i] = ids.contains(id);
                }
            }
        }
        active
    }

    pub fn offline(&self, current: &Monitors) -> bool {
        matches!(current, Monitors::Selected(ids) if !self.displays.iter().any(|(id, _)| ids.contains(id)))
    }

    pub fn press(&self, current: &Monitors, index: usize) -> Option<toml_edit::Value> {
        match index {
            0 => (current != &Monitors::All).then(|| "all".into()),
            1 => (current != &Monitors::Primary).then(|| "primary".into()),
            _ => {
                let (id, _) = self.displays.get(index - 2)?;
                let mut ids = match current {
                    Monitors::Selected(ids) => ids.clone(),
                    _ => Vec::new(),
                };
                if ids.contains(id) {
                    ids.retain(|other| other != id);
                    // Keep at least one display selected. The section's
                    // master toggle turns the whole bar or dock off.
                    if ids.is_empty() {
                        return None;
                    }
                } else {
                    ids.push(id.clone());
                }
                Some(toml_edit::Value::Array(toml_edit::Array::from_iter(ids)))
            }
        }
    }

    /// Two presets on the label line. The displays fill the card width
    /// below, wrapping in pairs, sharing these bounds for drawing and input.
    pub fn rects(&self, y: f32) -> Vec<Rect> {
        let left = CARD_X + CARD_PAD;
        let right = CARD_X + CARD_W - CARD_PAD;
        let top = y + (SCREENS_LABEL_H - CHIP_H) / 2.0;
        let mut buttons = vec![
            (right - 2.0 * CHIP_W - CHIP_GAP, top, CHIP_W, CHIP_H),
            (right - CHIP_W, top, CHIP_W, CHIP_H),
        ];
        let width = (right - left + CHIP_GAP) / SCREEN_COLUMNS as f32 - CHIP_GAP;
        buttons.extend((0..self.len()).map(|i| {
            let x = left + (i % SCREEN_COLUMNS) as f32 * (width + CHIP_GAP);
            let top = y + SCREENS_LABEL_H + (i / SCREEN_COLUMNS) as f32 * (CHIP_H + CHIP_GAP);
            (x, top, width, CHIP_H)
        }));
        buttons
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config, settings_model};

    fn choices(count: usize) -> Screens {
        Screens {
            displays: (1..=count)
                .map(|n| (format!("id{n}"), format!("Display {n}")))
                .collect(),
        }
    }

    fn press(screens: &Screens, current: &Monitors, index: usize) -> Monitors {
        let value = screens.press(current, index).expect("a new selection");
        let (config, error) = config::parse(&format!("[dock]\nmonitors = {value}"));
        assert_eq!(error, None);
        config.dock.monitors
    }

    #[test]
    fn presets_and_individual_displays_are_mutually_exclusive() {
        let screens = choices(3);
        let secondary = press(&screens, &Monitors::All, 3);
        assert_eq!(secondary, Monitors::Selected(vec!["id2".into()]));
        assert_eq!(
            screens.active(&secondary),
            [false, false, false, true, false]
        );
        assert!(screens.press(&secondary, 3).is_none());
        let pair = press(&screens, &secondary, 4);
        assert_eq!(screens.active(&pair), [false, false, false, true, true]);
        assert_eq!(press(&screens, &pair, 4), secondary);
        assert_eq!(press(&screens, &pair, 1), Monitors::Primary);
        assert_eq!(press(&screens, &Monitors::Primary, 3), secondary);
        assert_eq!(press(&screens, &secondary, 0), Monitors::All);
    }

    #[test]
    fn a_disconnected_screen_survives_toggling_an_online_one() {
        let disconnected = Monitors::Selected(vec!["id3".into()]);
        let screens = choices(2);
        assert!(screens.offline(&disconnected));
        let pair = press(&screens, &disconnected, 3);
        assert!(!screens.offline(&pair));
        assert_eq!(press(&screens, &pair, 3), disconnected);
        let mut reconnected = choices(3);
        reconnected.displays.swap(0, 2);
        assert_eq!(reconnected.active(&pair), [false, false, true, true, false]);
        assert!(!reconnected.offline(&disconnected));
    }

    #[test]
    fn screen_buttons_stay_inside_their_row_with_no_overlap() {
        for n in 0..=8 {
            let screens = choices(n);
            let dock = settings_model::section_settings(Section::Dock, &Config::default());
            let page = settings_model::page(&dock, n, &|_| (0.0, 0.0));
            let row = page
                .rows
                .iter()
                .find(|r| settings_model::SETTINGS[r.setting].key == "monitors")
                .unwrap();
            let buttons = screens.rects(row.y);
            assert_eq!(buttons.len(), screens.labels(Lang::Fr).count());
            assert_eq!(buttons.len(), screens.labels(Lang::En).count());
            for (i, &(x, y, w, h)) in buttons.iter().enumerate() {
                assert!(x >= CARD_X + CARD_PAD && x + w <= CARD_X + CARD_W - CARD_PAD);
                assert!(y >= row.y && y + h <= row.y + row.h);
                for &(x2, y2, w2, h2) in &buttons[..i] {
                    assert!(x + w <= x2 || x2 + w2 <= x || y + h <= y2 || y2 + h2 <= y);
                }
            }
        }
    }
}
