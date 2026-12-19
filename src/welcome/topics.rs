//! The tabs share one selection highlight. Only the settings between
//! the tab row and footer move when a different topic is selected.
use super::*;
use windows::UI::Composition::{
    CompositionDrawingSurface, ContainerVisual, SpriteVisual, VisualCollection,
};

pub(super) struct Strip {
    pub(super) details: ContainerVisual,
    selection: Option<SpriteVisual>,
}

fn highlight(i: usize, scale: f32) -> Bounds {
    let (x, y, w, h) = tab_bounds(i);
    ((x + 2.) * scale, y * scale, (w - 4.) * scale, h * scale)
}

impl Strip {
    pub fn new(
        gfx: &Gfx,
        page: &ContainerVisual,
        surface: &CompositionDrawingSurface,
        scale: f32,
    ) -> Result<Self> {
        let c = &gfx.compositor;
        // All three sprites reference the same drawing. Cut on whole pixels
        // between rows so labels stay sharp and no seam appears at rest.
        let height = surface.Size()?.Height;
        let slice = |top: f32, bottom: f32| -> Result<SpriteVisual> {
            let sprite = gfx.sprite(surface)?;
            let clip = c.CreateInsetClip()?;
            clip.SetTopInset(top)?;
            clip.SetBottomInset(height - bottom)?;
            sprite.SetClip(&clip)?;
            Ok(sprite)
        };
        let top = ((HERO + 60.) * scale).round();
        let bottom = ((FOOT - 24.) * scale).round();
        let details = c.CreateContainerVisual()?;
        details.Children()?.InsertAtTop(&slice(top, bottom)?)?;
        page.Children()?.InsertAtTop(&slice(0., top)?)?;
        page.Children()?.InsertAtTop(&details)?;
        page.Children()?.InsertAtTop(&slice(bottom, height)?)?;
        Ok(Self {
            details,
            selection: None,
        })
    }

    pub fn parent(&self, page: &ContainerVisual, row: Row) -> Result<VisualCollection> {
        if row == Language {
            page.Children()
        } else {
            self.details.Children()
        }
    }

    pub fn select(
        &mut self,
        gfx: &Gfx,
        page: &ContainerVisual,
        topic: Option<usize>,
        scale: f32,
    ) -> Result<()> {
        let Some(i) = topic else {
            if let Some(highlight) = self.selection.take() {
                page.Children()?.Remove(&highlight)?;
                self.details.SetOffset(gfx::v3(0., 0.))?;
                self.details.SetOpacity(1.)?;
            }
            return Ok(());
        };
        let (x, y, w, h) = highlight(i, scale);
        if let Some(pill) = &self.selection {
            // Both implicit animations retarget the current presentation
            // value if another click arrives before the first slide ends.
            pill.SetOffset(gfx::v3(x, y))?;
            pill.SetSize(gfx::v2(w, h))?;
        } else {
            let c = &gfx.compositor;
            let pill = c.CreateSpriteVisual()?;
            pill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(white(0.16)))?)?;
            pill.SetOffset(gfx::v3(x, y))?;
            pill.SetSize(gfx::v2(w, h))?;
            // Bind the clip, too. Scaling a fixed rounded rectangle
            // would stretch the corners on a short-to-long tab change.
            let shape = c.CreateRoundedRectangleGeometry()?;
            shape.SetCornerRadius(gfx::v2(8. * scale, 8. * scale))?;
            gfx.bind(&shape.cast()?, "Size", "frame.Size", &pill.cast()?)?;
            pill.SetClip(&c.CreateGeometricClipWithGeometry(&shape)?)?;
            gfx.implicit(&pill.cast()?, &["Offset", "Size"], TAB_MS)?;
            page.Children()?.InsertAtBottom(&pill)?;
            self.selection = Some(pill);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_highlight_follows_each_variable_width_target() {
        for scale in [0.85, 1., 1.25, 1.5, 2.] {
            for i in 0..TOPICS.len() {
                let (x, y, w, h) = tab_bounds(i);
                let (left, top, width, height) = highlight(i, scale);
                assert!(((left + width / 2.) / scale - (x + w / 2.)).abs() < 0.001);
                assert!((width / scale - (w - 4.)).abs() < 0.001);
                assert_eq!(top, y * scale);
                assert_eq!(height, h * scale);
            }
        }
    }
}
