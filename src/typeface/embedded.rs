//! Read outline fonts only from the open book. No system installation,
//! temporary files or process-wide font registrations.
use super::{Face, Line, Orientation, System, Tile, ink, upright};
use crate::publication::Publication;
use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::{collections::HashMap, rc::Rc};
use tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Transform};

struct Pen(PathBuilder);
impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, -y)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, -y)
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, -y1, x, -y)
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, -y1, x2, -y2, x, -y)
    }
    fn close(&mut self) {
        self.0.close()
    }
}
pub struct Font {
    system: System,
    sources: Vec<Option<Rc<Vec<u8>>>>,
    sizes: Vec<i32>,
}
impl Font {
    pub fn new(faces: &[Face], book: &Publication) -> Self {
        let mut files = HashMap::new();
        let mut remaining = 32 << 20;
        let mut sources = Vec::new();
        for f in faces {
            let file = f.embedded.as_ref().and_then(|path| {
                if let Some(stored) = files.get(path) {
                    return Option::<Rc<Vec<u8>>>::clone(stored);
                }
                if files.len() >= 16 || remaining == 0 {
                    return None;
                }
                let data = book.font(path, remaining.min(20 << 20)).and_then(|data| {
                    remaining -= data.len();
                    let font = FontRef::new(&data).ok()?;
                    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
                    if metrics.units_per_em == 0
                        || metrics.glyph_count == 0
                        || font.outline_glyphs().format().is_none()
                    {
                        return None;
                    }
                    Some(Rc::new(data))
                });
                files.insert(path.clone(), data.clone());
                data
            });
            sources.push(file);
        }
        Self {
            system: System::new(faces),
            sources,
            sizes: faces.iter().map(|f| f.size).collect(),
        }
    }
    fn source(&self, face: u16) -> Option<FontRef<'_>> {
        FontRef::new(self.sources[face as usize].as_ref()?).ok()
    }
    pub fn width(&self, c: char, face: u16) -> i32 {
        if let Some(font) = self.source(face)
            && let Some(id) = font.charmap().map(c)
            && let Some(width) = font
                .glyph_metrics(
                    Size::new(self.sizes[face as usize] as f32),
                    LocationRef::default(),
                )
                .advance_width(id)
        {
            return (width.round() as i32).clamp(1, self.sizes[face as usize] * 4);
        }
        self.system.width(c, face)
    }
    pub fn paint(&self, bytes: &mut [u8], t: Tile, lines: &[Line], dark: bool) -> Option<()> {
        if !lines
            .iter()
            .any(|l| self.sources[l.face as usize].is_some())
        {
            return self.system.paint(bytes, t, lines, dark);
        }
        let mut fallback = Vec::new();
        let mut dest = PixmapMut::from_bytes(bytes, t.w as u32, t.h as u32)?;
        for line in lines {
            let Some(font) = self.source(line.face) else {
                fallback.push(*line);
                continue;
            };
            let outlines = font.outline_glyphs();
            let cmap = font.charmap();
            let px = self.sizes[line.face as usize];
            let size = Size::new(px as f32);
            let metrics = font.glyph_metrics(size, LocationRef::default());
            let mut paint = Paint::default();
            let rgb = ink(line, dark);
            paint.set_color_rgba8(rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, 255);
            let mut pen_x = line.x;
            let mut pen_y = line.y;
            let em = px as f32;
            let pair = line.orientation == Orientation::Pair;
            if pair && line.text.chars().any(|c| cmap.map(c).is_none()) {
                fallback.push(*line);
                continue;
            }
            let total = if pair {
                line.text
                    .chars()
                    .map(|c| self.width(c, line.face))
                    .sum::<i32>()
                    .max(1) as f32
            } else {
                em
            };
            let factor = (em / total).min(1.);
            let mut advance = 0.;
            for (index, c) in line.text.char_indices() {
                let id = if line.orientation == Orientation::Column {
                    cmap.map(upright(c)).or_else(|| cmap.map(c))
                } else {
                    cmap.map(c)
                };
                let width = id
                    .and_then(|id| metrics.advance_width(id))
                    .map(|w| (w.round() as i32).clamp(1, 4 * px))
                    .unwrap_or_else(|| self.system.width(c, line.face).max(1));
                let x = (pen_x - t.x) as f32;
                let y = (pen_y - t.y) as f32;
                let transform = match line.orientation {
                    Orientation::Column => {
                        Transform::from_translate(x + (em - width as f32) / 2., y + em * 0.88)
                    }
                    Orientation::Row => Transform::from_translate(x, y + em),
                    Orientation::Sideways => Transform::from_row(0., 1., -1., 0., x + 0.13 * em, y),
                    Orientation::Pair => Transform::from_row(
                        factor,
                        0.,
                        0.,
                        1.,
                        x + (em - total * factor) / 2. + advance * factor,
                        y + em * 0.86,
                    ),
                };
                let path = id.and_then(|id| outlines.get(id)).and_then(|g| {
                    let mut pen = Pen(PathBuilder::new());
                    g.draw(
                        DrawSettings::unhinted(size, LocationRef::default()),
                        &mut pen,
                    )
                    .ok()?;
                    pen.0.finish()
                });
                if let Some(path) = path {
                    dest.fill_path(&path, &paint, FillRule::Winding, transform, None);
                } else if !c.is_whitespace() {
                    fallback.push(Line {
                        text: &line.text[index..index + c.len_utf8()],
                        x: pen_x,
                        y: pen_y,
                        ..*line
                    });
                }
                match line.orientation {
                    Orientation::Row => pen_x += width,
                    Orientation::Sideways => pen_y += width,
                    Orientation::Column => pen_y += px,
                    Orientation::Pair => advance += width as f32,
                }
            }
        }
        if !fallback.is_empty() {
            self.system.paint(bytes, t, &fallback, dark)?;
        }
        Some(())
    }
}
