//! Illustrated tracks live in Composition. The transport and output
//! chooser stay above both albums while a change is in flight.
use super::*;
use crate::control::TrackLayers;
use windows::UI::Composition::{CompositionDrawingSurface, ContainerVisual, SpriteVisual, Visual};

pub(in crate::welcome) struct Player {
    root: ContainerVisual,
    current: Option<Card>,
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    bounds: Bounds,
    // The compact output chooser can extend over the top of the artwork.
    master_gap: f32,
    lang: Lang,
}

impl Layout {
    fn new(nav: &Navigation, c: &Choices) -> Option<Self> {
        if !c.center || nav.volume_preview {
            return None;
        }
        let (bounds, master_gap) = match nav.step {
            Step::Control => {
                let l = center::Layout::new(c);
                (l.player, l.player.1 - l.master.1)
            }
            Step::Sound => {
                let View::Mixer { player, .. } = View::page(c, false) else {
                    return None;
                };
                (player, 0.)
            }
            _ => return None,
        };
        Some(Self {
            bounds,
            master_gap,
            lang: c.lang,
        })
    }
}

struct Card {
    layout: Layout,
    track: usize,
    artwork: TrackLayers,
    leaving: Vec<Visual>,
    controls: CompositionDrawingSurface,
    plate: SpriteVisual,
    front: SpriteVisual,
}

impl Player {
    pub(in crate::welcome) fn new(gfx: &Gfx, parent: &ContainerVisual) -> Result<Self> {
        let root = gfx.compositor.CreateContainerVisual()?;
        parent.Children()?.InsertAtTop(&root)?;
        Ok(Self {
            root,
            current: None,
        })
    }

    pub(in crate::welcome) fn update(
        &mut self,
        gfx: &Gfx,
        scale: f32,
        nav: &Navigation,
        c: &Choices,
    ) -> Result<()> {
        let next = Layout::new(nav, c);
        if self
            .current
            .as_ref()
            .is_some_and(|card| Some(card.layout) != next)
        {
            self.root.Children()?.RemoveAll()?;
            self.current = None;
        }
        let Some(layout) = next else { return Ok(()) };
        let (x, y, w, h) = layout.bounds;
        let k = scale * w / WIDTH;
        // Keep the glyphs on whole pixels even when the compact card's
        // scale results in a fractional distance to the output chooser.
        let gap = (layout.master_gap * scale).round();
        let demo = &nav.sound;
        let children = self.root.Children()?;
        if self.current.is_none() {
            self.root
                .SetOffset(gfx::v3((x * scale).round(), (y * scale).round()))?;
            let controls = gfx.surface(w * scale, h * scale + gap)?;
            let front = gfx.sprite(&controls)?;
            front.SetOffset(gfx::v3(0., -gap))?;
            // Both album backgrounds are translucent during the crossfade.
            // As in the live player, keep the desktop behind a dark tile.
            let plate = Layers::rounded(
                gfx,
                w * scale,
                h * scale,
                12. * k,
                Color::rgba(28, 29, 38, 255),
            )?;
            children.InsertAtBottom(&plate)?;
            children.InsertAtTop(&front)?;
            let artwork = demo.artwork(gfx, k, layout.lang)?;
            children.InsertAbove(&artwork.back, &plate)?;
            children.InsertBelow(&artwork.body, &front)?;
            self.current = Some(Card {
                layout,
                track: demo.track,
                artwork,
                leaving: Vec::new(),
                controls,
                plate,
                front,
            });
        }
        let card = self.current.as_mut().unwrap();
        if card.track != demo.track {
            let new = demo.artwork(gfx, k, layout.lang)?;
            children.InsertAbove(&new.back, &card.plate)?;
            children.InsertBelow(&new.body, &card.front)?;
            let old = std::mem::replace(&mut card.artwork, new);
            card.artwork
                .transition_from(gfx, old, false, &self.root, &mut card.leaving)?;
            card.track = demo.track;
        }
        gfx.draw(&card.controls, k, |ctx| {
            at(ctx, 0., gap / k, || demo.draw_transport(gfx, ctx))?;
            if gap > 0. {
                demo.draw_outputs(gfx, ctx, c.lang)?;
            }
            Ok(())
        })
    }
}

impl Demo {
    fn artwork(&self, gfx: &Gfx, k: f32, lang: Lang) -> Result<TrackLayers> {
        let back = gfx.surface(WIDTH * k, 97. * k)?;
        gfx.draw(&back, k, |ctx| demo_album(ctx, self.track, true))?;
        let body = gfx.surface(WIDTH * k, 46. * k)?;
        gfx.draw(&body, k, |ctx| self.draw_cover(gfx, ctx, lang))?;
        let body = gfx.sprite(&body)?;
        // Same pivot as the real player, the centre of the album cover.
        body.SetCenterPoint(gfx::v3(28.5 * k, 25.5 * k))?;
        Ok(TrackLayers {
            back: gfx.sprite(&back)?.cast()?,
            body: body.cast()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_track_change_should_animate_in_a_visible_player() {
        let mut nav = Navigation::new(true);
        let mut c = Choices::new(Lang::Fr);
        assert!(Layout::new(&nav, &c).is_none());
        nav.step = Step::Control;
        let compact = Layout::new(&nav, &c).unwrap();
        assert!(compact.master_gap > 0.);
        nav.sound.change_track(true);
        assert!(Layout::new(&nav, &c) == Some(compact));
        nav.step = Step::Sound;
        assert!(Layout::new(&nav, &c) != Some(compact));
        nav.volume_preview = true;
        assert!(Layout::new(&nav, &c).is_none());
        nav.volume_preview = false;
        c.center = false;
        assert!(Layout::new(&nav, &c).is_none());
    }
}
