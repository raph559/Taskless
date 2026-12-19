//! The geometry of dock magnification, shared by the compositor expressions
//! that animate it and the hit test that reads it.
//!
//! Magnification is a horizontal warp anchored at the pointer: the local
//! scale is `1 + amount * (1 + cos(πu/R)) / 2` at distance `u` from the
//! pointer (zero beyond `R`). Integrating it gives each rest position `e`
//! its displayed position. The point under the pointer never moves, so the
//! icon under the cursor stays under the cursor while it grows, and items
//! beyond the radius slide out by a constant `amount * R / 2`.

use std::f32::consts::PI;

/// Displayed position of rest position `e`. The reference for
/// [`expression`], which the compositor evaluates; checked by the tests.
pub fn warp(e: f32, pointer: f32, amount: f32, radius: f32) -> f32 {
    let u = (e - pointer).clamp(-radius, radius);
    e + amount * (u / 2.0 + radius / (2.0 * PI) * (PI * u / radius).sin())
}

/// The same warp as a composition expression. `p` is the property set
/// holding `PointerX` and `Amount`.
#[cfg(test)]
pub fn expression(e: f32, radius: f32) -> String {
    expression_of(&e.to_string(), radius)
}

/// The warp of `e`, itself an expression (a property that animates when
/// the layout changes, so items slide to their new places).
pub fn expression_of(e: &str, radius: f32) -> String {
    let u = format!("Clamp({e} - p.PointerX, {}, {radius})", -radius);
    format!(
        "({e} + p.Amount * ({u} * 0.5 + {} * Sin({} * {u})))",
        radius / (2.0 * PI),
        PI / radius
    )
}

/// Index of the item whose rest slot (with half the spacing on each side)
/// contains `x`. Because the warp keeps the pointer fixed, this is also the
/// item displayed under the pointer, at any magnification.
pub fn hit(slots: &[(f32, f32)], x: f32, spacing: f32) -> Option<usize> {
    let half = spacing / 2.0;
    slots
        .iter()
        .position(|&(l, r)| x >= l - half && x < r + half)
}

/// The dock window's clickable area as (left, top, right, bottom), in
/// window pixels.
///
/// - Hidden: a strip `edge` pixels tall along the screen edge.
/// - Shown: the shelf down to the screen edge (the margin under the shelf
///   included, where the pointer rests after revealing the dock), and
///   `halo` around it: the window region clips drawing too, and the glass's
///   shadow and outline lie there.
/// - Hovered: also the space above, for the magnified icons.
///
/// The hidden strip lies inside the hovered area: a pointer that revealed
/// the dock is still over it, so it is not instantly "left" again.
#[allow(clippy::too_many_arguments)]
pub fn hit_region(
    pill: (f32, f32),
    pill_top: f32,
    win_h: f32,
    reach: f32,
    edge: f32,
    halo: f32,
    hidden: bool,
    hovered: bool,
) -> (f32, f32, f32, f32) {
    if hidden {
        (pill.0 - reach, win_h - edge, pill.1 + reach, win_h)
    } else if hovered {
        (pill.0 - reach, 0.0, pill.1 + reach, win_h)
    } else {
        (pill.0 - halo, pill_top - halo, pill.1 + halo, win_h)
    }
}

/// The hidden dock's hint bounds as (left, top, right, bottom). Centre the
/// 140-DIP bar under the dock just above the screen edge.
pub fn hint_rect(center: f32, win_h: f32, scale: f32) -> (f32, f32, f32, f32) {
    let (w, h, gap) = (
        (140.0 * scale).round(),
        (4.0 * scale).round(),
        (5.0 * scale).round(),
    );
    let left = (center - w / 2.0).round();
    (left, win_h - gap - h, left + w, win_h - gap)
}

/// Where the pointer counts as coming near the hidden dock's hint, which
/// then brightens: the hint's place, 80 DIP to each side and 60 DIP up.
pub fn approach_rect(center: f32, win_h: f32, scale: f32) -> (f32, f32, f32, f32) {
    let (l, _, r, b) = hint_rect(center, win_h, scale);
    let (side, up) = ((80.0 * scale).round(), (60.0 * scale).round());
    (l - side, (b - up).max(0.0), r + side, win_h)
}

pub fn contains(r: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= r.0 && x < r.2 && y >= r.1 && y < r.3
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: f32 = 150.0;
    const A: f32 = 0.55;

    #[test]
    fn pointer_is_a_fixed_point() {
        for p in [0.0, 37.5, 400.0] {
            assert!((warp(p, p, A, R) - p).abs() < 1e-4);
        }
    }

    #[test]
    fn rest_layout_when_amount_is_zero() {
        assert_eq!(warp(123.0, 50.0, 0.0, R), 123.0);
    }

    #[test]
    fn far_items_shift_by_half_the_growth() {
        let p = 500.0;
        assert!((warp(100.0, p, A, R) - (100.0 - A * R / 2.0)).abs() < 1e-3);
        assert!((warp(900.0, p, A, R) - (900.0 + A * R / 2.0)).abs() < 1e-3);
    }

    #[test]
    fn icon_under_pointer_grows_to_full_magnification() {
        let (l, r) = (476.0, 524.0);
        let size = warp(r, 500.0, A, R) - warp(l, 500.0, A, R);
        let expected = 48.0 * (1.0 + A);
        assert!(
            (size - expected).abs() < 1.0,
            "size {size}, expected about {expected}"
        );
    }

    #[test]
    fn warp_is_monotonic() {
        let mut last = f32::MIN;
        for i in 0..2000 {
            let x = warp(i as f32 * 0.5, 500.0, A, R);
            assert!(x >= last);
            last = x;
        }
    }

    #[test]
    fn expression_matches_warp_spelling() {
        let e = expression(120.0, 150.0);
        assert!(e.starts_with("(120 + p.Amount * (Clamp(120 - p.PointerX, -150, 150) * 0.5"));
    }

    #[test]
    fn hidden_strip_lies_inside_the_hovered_area() {
        let (pill, top, h, reach, edge) = ((400.0, 900.0), 80.0, 150.0, 48.0, 3.0);
        let strip = hit_region(pill, top, h, reach, edge, 2.0, true, false);
        let shown = hit_region(pill, top, h, reach, edge, 2.0, false, true);
        assert!(
            shown.0 <= strip.0 && shown.1 <= strip.1 && shown.2 >= strip.2 && shown.3 >= strip.3
        );
    }

    #[test]
    fn the_approach_zone_surrounds_the_hint() {
        let hint = hint_rect(500.0, 200.0, 1.25);
        let near = approach_rect(500.0, 200.0, 1.25);
        assert!(near.0 < hint.0 && near.1 < hint.1 && near.2 > hint.2 && near.3 >= hint.3);
        assert!(contains(near, 500.0, hint.1 - 10.0));
        assert!(!contains(near, 500.0, near.1 - 1.0));
    }

    #[test]
    fn hint_lies_inside_the_hovered_area() {
        // Hovering the hint reveals the dock, which must not then think
        // the pointer is outside it.
        let (pill, h) = ((400.0, 900.0), 150.0);
        let hint = hint_rect((pill.0 + pill.1) / 2.0, h, 1.25);
        let shown = hit_region(pill, 80.0, h, 48.0, 3.0, 2.0, false, true);
        assert!(shown.0 <= hint.0 && shown.1 <= hint.1 && shown.2 >= hint.2 && shown.3 >= hint.3);
        assert!(hint.3 < h, "the hint sits above the very edge");
    }

    #[test]
    fn every_state_reaches_the_screen_edge() {
        for (hidden, hovered) in [(true, false), (false, false), (false, true)] {
            let r = hit_region((400.0, 900.0), 80.0, 150.0, 48.0, 3.0, 13.0, hidden, hovered);
            assert_eq!(r.3, 150.0, "hidden={hidden} hovered={hovered}");
        }
    }

    #[test]
    fn the_shadow_s_halo_is_not_clipped_at_rest() {
        let r = hit_region((400.0, 900.0), 80.0, 150.0, 48.0, 3.0, 13.0, false, false);
        assert_eq!((r.0, r.1, r.2), (387.0, 67.0, 913.0));
    }

    #[test]
    fn hit_uses_rest_slots() {
        let slots = [(10.0, 58.0), (64.0, 112.0)];
        assert_eq!(hit(&slots, 30.0, 6.0), Some(0));
        assert_eq!(hit(&slots, 60.0, 6.0), Some(0));
        assert_eq!(hit(&slots, 62.0, 6.0), Some(1));
        assert_eq!(hit(&slots, 200.0, 6.0), None);
    }
}
