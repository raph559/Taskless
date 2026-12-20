//! Animation speeds by kind. The compositor plays everything at the
//! general speed (`Gfx::set_animation_speed`); a kind with a speed of its
//! own has its animations written longer or shorter to make up for it.

use crate::config::{Config, Speed};
use crate::gfx;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;
use windows::Foundation::TimeSpan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// Windows flying into the dock and out of it, or closing.
    Windows,
    /// The dock coming up and going away, its hint with it.
    Dock,
    /// The dock's icons: magnification, moves, launches.
    Icons,
    /// The Start menu and Taskless Search.
    Start,
    /// The Control Center, the menus, the previews, the volume indicator.
    Panels,
    AltTab,
}

const KINDS: usize = 6;

/// How much longer each kind is written than at the general speed, as
/// f32 bits.
static STRETCH: [AtomicU32; KINDS] = [const { AtomicU32::new(0x3f80_0000) }; KINDS];

/// The stretch that plays at `own` speed in a compositor playing at
/// `rate`. 0: at once.
fn stretch(rate: f32, own: Speed) -> f32 {
    match own {
        Speed::General => 1.0,
        Speed::Times(s) if s > 0.0 => rate / s,
        Speed::Times(_) => 0.0,
    }
}

/// Puts the speeds of `config` into effect, for a compositor playing at
/// `rate`.
pub fn apply(config: &Config, rate: f32) {
    let a = &config.animations;
    for (kind, own) in [
        (Motion::Windows, a.windows),
        (Motion::Dock, a.dock),
        (Motion::Icons, a.icons),
        (Motion::Start, a.start),
        (Motion::Panels, a.panels),
        (Motion::AltTab, a.alt_tab),
    ] {
        STRETCH[kind as usize].store(stretch(rate, own).to_bits(), Relaxed);
    }
}

impl Motion {
    fn stretch(self) -> f32 {
        f32::from_bits(STRETCH[self as usize].load(Relaxed))
    }

    /// The length to write for an animation of `ms` (a millisecond at
    /// least: the compositor refuses none).
    pub fn ms(self, ms: i64) -> i64 {
        if ms <= 0 { 0 } else { ((ms as f32 * self.stretch()).round() as i64).max(1) }
    }

    pub fn span(self, ms: i64) -> TimeSpan {
        TimeSpan { Duration: self.ms(ms) * 10_000 }
    }

    /// `span` for a length that is not whole milliseconds.
    pub fn length(self, d: Duration) -> TimeSpan {
        if d.is_zero() {
            return TimeSpan { Duration: 0 };
        }
        TimeSpan { Duration: ((d.mul_f32(self.stretch()).as_micros() * 10) as i64).max(10_000) }
    }

    /// A timer's wait for an animation of `ms` to be over.
    pub fn wait(self, ms: u64) -> u32 {
        gfx::anim_ms(self.ms(ms as i64) as u64)
    }

    /// The animation length that takes `real`, whatever the speeds.
    pub fn unscaled(self, real: Duration) -> Duration {
        let stretch = self.stretch();
        let real = gfx::unscaled(real);
        if stretch > 0.0 { real.div_f32(stretch) } else { real }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_plays_at_its_own_speed_whatever_the_general_one() {
        // What is seen lasts ms * stretch / rate.
        let seen = |rate: f32, own: Speed| 300.0 * stretch(rate, own) / rate;
        for rate in [0.5, 1.0, 1.5, 2.0] {
            assert_eq!(seen(rate, Speed::General), 300.0 / rate);
            assert!((seen(rate, Speed::Times(2.0)) - 150.0).abs() < 0.01);
            assert!((seen(rate, Speed::Times(0.5)) - 600.0).abs() < 0.01);
            assert_eq!(seen(rate, Speed::Times(0.0)), 0.0);
        }
    }

    #[test]
    fn untouched_kinds_keep_their_lengths() {
        assert_eq!(Motion::Start.ms(260), 260);
        assert_eq!(Motion::Start.span(0).Duration, 0);
        assert_eq!(Motion::Start.length(Duration::from_millis(16)).Duration, 160_000);
    }
}
