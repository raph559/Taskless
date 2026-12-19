//! The first gesture hands the existing Composition visuals over to the
//! user. The small Settings pictures simply drop this handle and keep looping.

use super::*;
use crate::switcher::GLIDE_MS;
use model::Placement;
use std::time::Instant;

pub(crate) struct Preview {
    size: (f32, f32),
    scale: f32,
    path: &'static [usize],
    started: Instant,
    selected: Option<usize>,
    view: View,
}

enum View {
    Row(Row),
    Stage(Stage),
}

impl Preview {
    pub(super) fn row(scene: &Scene<'_>, row: Row) -> Self {
        let path: &[_] = if row.grouped { &ICON_PATH } else { &CARD_PATH };
        Self::new(scene, path, View::Row(row))
    }

    pub(super) fn stage(scene: &Scene<'_>, stage: Stage) -> Self {
        Self::new(scene, &STAGE_PATH, View::Stage(stage))
    }

    fn new(scene: &Scene<'_>, path: &'static [usize], view: View) -> Self {
        Self {
            size: (scene.w, scene.h),
            scale: scene.s,
            path,
            started: Instant::now(),
            selected: None,
            view,
        }
    }

    fn motion(&self) -> Motion {
        let ms = gfx::unscaled(self.started.elapsed()).as_secs_f64() * 1000.;
        if let Some(selected) = self.selected {
            Motion::new(selected, selected, ms)
        } else {
            Motion::looping(self.path, ms)
        }
    }

    /// Hit positions are client DIPs. No window enumeration or real focus change.
    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if !(0. ..self.size.0).contains(&x) || !(0. ..self.size.1).contains(&y) {
            return None;
        }
        let motion = self.motion();
        match &self.view {
            View::Row(row) => row.hit(x, y, motion.current()),
            View::Stage(stage) => stage.hit(x, y, motion),
        }
    }

    pub(crate) fn pause(&mut self, gfx: &Gfx) -> Result<()> {
        if self.selected.is_none() {
            self.select(gfx, self.motion().current())?;
        }
        Ok(())
    }

    pub(crate) fn step(&mut self, gfx: &Gfx, delta: i32) -> Result<()> {
        self.select(gfx, self.motion().step(delta, self.len()))
    }

    fn len(&self) -> usize {
        match &self.view {
            View::Row(row) => row.slots.len() + usize::from(row.grouped),
            View::Stage(stage) => stage.poses.len(),
        }
    }

    pub(crate) fn select(&mut self, gfx: &Gfx, index: usize) -> Result<()> {
        if self.selected == Some(index) || index >= self.len() {
            return Ok(());
        }
        let glide = Glide {
            gfx,
            scale: self.scale,
            ease: gfx
                .compositor
                .CreateCubicBezierEasingFunction(v2(1. / 3., 0.), v2(2. / 3., 1.))?,
        };
        let motion = self.motion();
        match &mut self.view {
            View::Row(row) => row.select(&glide, index)?,
            View::Stage(stage) => stage.select(&glide, motion, index)?,
        }
        self.started = Instant::now();
        self.selected = Some(index);
        Ok(())
    }
}

/// Sample only on input. The two middle control points give a smoothstep
/// curve, so a moving neighbour can also be clicked during a glide.
#[derive(Clone, Copy)]
struct Motion {
    from: usize,
    to: usize,
    progress: f32,
}

impl Motion {
    fn new(from: usize, to: usize, ms: f64) -> Self {
        let t = (ms as f32 / GLIDE_MS as f32).clamp(0., 1.);
        Self {
            from,
            to,
            progress: t * t * (3. - 2. * t),
        }
    }

    fn looping(path: &[usize], ms: f64) -> Self {
        let beat = ms / STEP_MS as f64;
        let i = beat as usize % path.len();
        Self::new(
            path[i],
            path[(i + 1) % path.len()],
            GLIDE_MS as f64 - (1. - beat.fract()) * STEP_MS as f64,
        )
    }

    fn current(self) -> usize {
        if self.progress < 0.5 {
            self.from
        } else {
            self.to
        }
    }

    fn step(self, delta: i32, len: usize) -> usize {
        (self.current() as i64 + i64::from(delta)).rem_euclid(len as i64) as usize
    }
}

/// A finite animation replaces the idle loop, starting at its current
/// presentation value. Rapid successive gestures also continue in flight.
struct Glide<'a> {
    gfx: &'a Gfx,
    scale: f32,
    ease: CubicBezierEasingFunction,
}

impl Glide<'_> {
    fn offset(&self, x: f32, y: f32) -> Vector3 {
        v3((x * self.scale).round(), (y * self.scale).round())
    }

    fn vector(&self, visual: &impl Interface, property: &HSTRING, value: Vector3) -> Result<()> {
        let anim = self.gfx.compositor.CreateVector3KeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1., value, &self.ease)?;
        anim.SetDuration(TimeSpan {
            Duration: GLIDE_MS * 10_000,
        })?;
        visual.cast::<Visual>()?.StartAnimation(property, &anim)
    }

    fn scalar(&self, visual: &SpriteVisual, property: &HSTRING, value: f32) -> Result<()> {
        let anim = self.gfx.compositor.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1., value, &self.ease)?;
        anim.SetDuration(TimeSpan {
            Duration: GLIDE_MS * 10_000,
        })?;
        visual.StartAnimation(property, &anim)
    }
}

#[derive(Default)]
pub(super) struct Row {
    pub slots: Vec<D2D_RECT_F>,
    pub markers: Vec<ShapeVisual>,
    pub lifted: Vec<(usize, SpriteVisual)>,
    pub lift: f32,
    pub captions: Vec<SpriteVisual>,
    pub dots: Vec<SpriteVisual>,
    grouped: bool,
}

impl Row {
    pub(super) fn new(slots: Vec<D2D_RECT_F>, lift: f32, grouped: bool) -> Self {
        Self {
            slots,
            lift,
            grouped,
            ..Self::default()
        }
    }

    fn hit(&self, x: f32, y: f32, current: usize) -> Option<usize> {
        let slot = self.slots.iter().enumerate().position(|(i, r)| {
            if (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y) {
                return true;
            }
            // Only the badges and the two Explorer dots protrude below the marker.
            let extra = if self.grouped && i == 0 {
                8.
            } else if !self.grouped && self.lift > 1. {
                10.
            } else {
                0.
            };
            (x - (r.left + r.right) / 2.).abs() <= 15. && (r.bottom..r.bottom + extra).contains(&y)
        })?;
        if !self.grouped {
            return Some(slot);
        }
        if slot != 0 {
            return Some(slot + 1);
        }
        let r = self.slots[0];
        // The dots address the two windows individually. Repeated clicks
        // on the app switch between Documents and Pictures.
        Some(usize::from(if y >= r.bottom {
            x >= (r.left + r.right) / 2.
        } else {
            current == 0
        }))
    }

    fn select(&self, glide: &Glide<'_>, index: usize) -> Result<()> {
        let slot = if self.grouped {
            icon_slot(index)
        } else {
            index
        };
        let r = self.slots[slot];
        for marker in &self.markers {
            glide.vector(marker, h!("Offset"), glide.offset(r.left, r.top))?;
        }
        for (i, sprite) in &self.lifted {
            glide.vector(
                sprite,
                h!("Scale"),
                zoom(if *i == slot { self.lift } else { 1. }),
            )?;
        }
        for (i, caption) in self.captions.iter().enumerate() {
            glide.scalar(caption, h!("Opacity"), if i == index { 1. } else { 0. })?;
        }
        for (i, dot) in self.dots.iter().enumerate() {
            glide.scalar(dot, h!("Opacity"), if i == index { 1. } else { 0.45 })?;
        }
        Ok(())
    }
}

pub(super) struct Stage {
    poses: Vec<model::Frame>,
    size: StageSize,
    layers: Vec<ContainerVisual>,
    windows: Vec<(SpriteVisual, SpriteVisual)>,
    // Sampled start of a manual glide. Empty while the demo runs.
    start: Vec<Placement>,
}

impl Stage {
    pub(super) fn new(
        poses: Vec<model::Frame>,
        size: StageSize,
        layers: Vec<ContainerVisual>,
        windows: Vec<(SpriteVisual, SpriteVisual)>,
    ) -> Self {
        Self {
            poses,
            size,
            layers,
            windows,
            start: Vec::new(),
        }
    }

    fn position(&self, i: usize, motion: Motion) -> Placement {
        let from = self
            .start
            .get(i)
            .copied()
            .unwrap_or(self.poses[motion.from].items[i]);
        let mut to = self.poses[motion.to].items[i];
        let mix = |a: f32, b: f32| a + (b - a) * motion.progress;
        // All five illustrations have the same dimensions and pivot height.
        to.x = mix(from.x, to.x);
        to.rot_y = mix(from.rot_y, to.rot_y);
        to.scale = mix(from.scale, to.scale);
        to.opacity = mix(from.opacity, to.opacity);
        to
    }

    fn hit(&self, x: f32, y: f32, motion: Motion) -> Option<usize> {
        let frame = &self.poses[motion.current()];
        model::draw_order(&frame.items)
            .into_iter()
            .rev()
            .find(|&i| {
                let p = self.position(i, motion);
                if p.opacity <= 0. {
                    return false;
                }
                // Invert the layer perspective and the card's Y-axis rotation
                // before testing its still and the protruding badge.
                let (sin, cos) = p.rot_y.to_radians().sin_cos();
                let u =
                    (x - p.x - p.w / 2.) / (cos - (x - frame.caption_x) * sin / self.size.depth);
                let v = (y - p.y - p.h / 2.) * (1. + u * sin / self.size.depth);
                let hh = p.h * p.scale / 2.;
                let badge = self.size.badge * p.scale / 2.;
                (u.abs() <= p.w * p.scale / 2. && v.abs() <= hh)
                    || (u.abs() <= badge && (v - hh).abs() <= badge)
            })
    }

    fn select(&mut self, glide: &Glide<'_>, motion: Motion, index: usize) -> Result<()> {
        let frame = &self.poses[index];
        let first = self.start.is_empty();
        self.start = (0..STAGE.len()).map(|i| self.position(i, motion)).collect();
        for layer in &self.layers {
            layer.Children()?.RemoveAll()?;
        }
        for (layer, i) in self.layers.iter().zip(model::draw_order(&frame.items)) {
            let (body, wash) = &self.windows[i];
            if first {
                body.StopAnimation(h!("Opacity"))?;
                body.SetOpacity(1.)?;
            }
            layer.Children()?.InsertAtTop(body)?;
            let p = frame.items[i];
            glide.vector(body, h!("Offset"), glide.offset(p.x, p.y))?;
            glide.vector(body, h!("Scale"), zoom(p.scale))?;
            glide.scalar(body, h!("RotationAngleInDegrees"), p.rot_y)?;
            // A portrait monitor can leave the fourth neighbour inside
            // the picture. Hide that card completely, including its badge.
            glide.scalar(body, h!("Opacity"), if p.opacity == 0. { 0. } else { 1. })?;
            glide.scalar(wash, h!("Opacity"), 1. - p.opacity)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gesture_follows_the_visible_selection_across_glides_and_wraps() {
        for (path, count) in [
            (&CARD_PATH[..], WINDOWS.len()),
            (&ICON_PATH[..], ICONS.len() + 1),
            (&STAGE_PATH[..], STAGE.len()),
        ] {
            for (i, &index) in path.iter().enumerate() {
                let mid = ((i + 1) as i64 * STEP_MS - GLIDE_MS / 2) as f64;
                let before = Motion::looping(path, mid - 1.);
                let after = Motion::looping(path, mid + 1.);
                assert_eq!(before.current(), index);
                assert_eq!(after.current(), path[(i + 1) % path.len()]);
                assert_eq!(before.step(1, count), (index + 1) % count);
                assert_eq!(before.step(-1, count), (index + count - 1) % count);
            }
        }
    }

    #[test]
    fn cards_include_badges_and_windows_includes_each_header() {
        let slots = vec![rect(40., 70., 154., 95.), rect(196., 70., 154., 95.)];
        let native = Row::new(slots.clone(), 1., false);
        let cards = Row::new(slots, size::CARD_LIFT, false);
        assert_eq!(native.hit(65., 75., 1), Some(0));
        assert_eq!(native.hit(220., 80., 0), Some(1));
        assert_eq!(native.hit(117., 169., 1), None);
        assert_eq!(cards.hit(117., 169., 1), Some(0));
        assert_eq!(cards.hit(195., 109., 0), None);
        assert_eq!(cards.hit(320., 248., 0), None);
    }

    #[test]
    fn explorer_can_toggle_or_select_either_window_directly() {
        let slots = (0..ICONS.len())
            .map(|i| rect(168. + 76. * i as f32, 96., 64., 64.))
            .collect();
        let row = Row::new(slots, 1.1, true);
        assert_eq!(row.hit(200., 128., 5), Some(0));
        assert_eq!(row.hit(200., 128., 0), Some(1));
        assert_eq!(row.hit(200., 128., 1), Some(0));
        assert_eq!(row.hit(195., 164., 1), Some(0));
        assert_eq!(row.hit(205., 164., 3), Some(1));
        assert_eq!(row.hit(276., 128., 1), Some(2));
        assert_eq!(row.hit(504., 128., 0), Some(5));
        for index in 0..=ICONS.len() {
            let x = 200. + icon_slot(index) as f32 * 76.;
            assert_eq!(row.hit(x, 128., usize::from(index == 0)), Some(index));
        }
    }

    #[test]
    fn stage_picks_the_front_window_then_its_exposed_neighbours() {
        for (w, h) in [
            (2048., 1122.),
            (1280., 720.),
            (3440., 1400.),
            (1080., 1920.),
        ] {
            let size = StageSize::new(704., 292., Some(PreviewDesktop::fit(w, h)));
            let poses = stage_frames(704., 292., &size);
            let stage = Stage::new(poses, size, vec![], vec![]);
            for (index, frame) in stage.poses.iter().enumerate() {
                let motion = Motion::new(index, index, 0.);
                let p = frame.items[index];
                let cy = p.y + p.h / 2.;
                assert_eq!(stage.hit(352., cy, motion), Some(index));
                assert_eq!(stage.hit(352., p.y + p.h + 2., motion), Some(index));
                assert_eq!(stage.hit(352., 10., motion), None);
                for (i, item) in frame.items.iter().enumerate() {
                    if item.opacity == 0. {
                        assert_ne!(stage.hit(item.x + item.w / 2., cy, motion), Some(i));
                    }
                    if index.abs_diff(i) == 1 {
                        assert_eq!(stage.hit(item.x + item.w / 2., cy, motion), Some(i));
                        let overlap = 352. + (i as f32 - index as f32) * p.w * 0.45;
                        assert_eq!(stage.hit(overlap, cy, motion), Some(index));
                    }
                }
            }
        }
    }
}
