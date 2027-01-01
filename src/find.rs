//! Search and selection share a text-only Hayro device. Only search folds
//! case and ignores whitespace. Selection keeps the original Unicode text.
use crate::selection::{Direction, PageText};
use hayro::{
    hayro_interpret::{
        font::{Glyph, GlyphRun},
        hayro_cmap::{BfString, WritingMode},
        *,
    },
    hayro_syntax::page::Page,
    kurbo::{BezPath, Rect},
};
#[derive(Clone, Debug)]
pub struct Hit {
    pub page: usize,
    pub index: usize,
    pub boxes: Vec<Rect>,
}
pub struct Lookup {
    pub id: u64,
    pub query: String,
    pub from: usize,
    pub prev: bool,
    pub after: Option<usize>,
    pub step: usize,
}
impl Lookup {
    pub fn page(&self, n: usize) -> usize {
        (self.from
            + if self.prev {
                n - self.step % n
            } else {
                self.step
            })
            % n
    }
    pub fn scan<'a>(
        &self,
        page: &'a Page<'a>,
        i: usize,
        settings: &InterpreterSettings,
        cache: &InterpreterCache<'a>,
    ) -> Option<Hit> {
        self.match_text(i, extract(page, settings, cache, false))
    }
    pub fn scan_epub(&self, i: usize, chars: Vec<(char, Rect)>) -> Option<Hit> {
        let mut text = Text::default();
        for (c, b) in chars {
            if !c.is_whitespace() {
                for a in c.to_lowercase() {
                    text.s.push(a);
                    text.boxes.push(b);
                }
            }
        }
        self.match_text(i, text)
    }
    fn match_text(&self, i: usize, text: Text) -> Option<Hit> {
        let needle: Vec<_> = self
            .query
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        if needle.is_empty() || text.s.len() < needle.len() {
            return None;
        }
        let mut results = text
            .s
            .windows(needle.len())
            .enumerate()
            .filter(|(j, part)| {
                (*part == needle)
                    && (self.step != 0
                        || self
                            .after
                            .is_none_or(|k| if self.prev { *j < k } else { *j > k }))
            });
        let (j, _) = if self.prev {
            results.next_back()
        } else {
            results.next()
        }?;
        let mut boxes: Vec<Rect> = Vec::new();
        for &r in &text.boxes[j..j + needle.len()] {
            if let Some(last) = boxes.last_mut()
                && (last.center().y - r.center().y).abs() < 0.42 * last.height()
                && (r.x0 - last.x1).abs() < last.height()
            {
                *last = last.union(r);
            } else {
                boxes.push(r)
            }
        }
        Some(Hit {
            page: i,
            index: j,
            boxes,
        })
    }
}
#[derive(Default)]
struct Text {
    s: Vec<char>,
    boxes: Vec<Rect>,
    original: Option<PageText>,
}
fn extract<'a>(
    page: &'a Page<'a>,
    settings: &InterpreterSettings,
    cache: &InterpreterCache<'a>,
    selection: bool,
) -> Text {
    let mut text = Text {
        original: selection.then(PageText::default),
        ..Default::default()
    };
    let (w, h) = page.render_dimensions();
    let mut ctx = Context::new(
        page.initial_transform(true).to_kurbo(),
        Rect::new(0., 0., w as f64, h as f64),
        cache,
        page.xref(),
        settings.clone(),
    );
    interpret_page(page, &mut ctx, &mut text);
    text
}
pub fn page_text<'a>(
    page: &'a Page<'a>,
    settings: &InterpreterSettings,
    cache: &InterpreterCache<'a>,
) -> PageText {
    extract(page, settings, cache, true).original.unwrap()
}
impl<'a> Device<'a> for Text {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for g in run.glyphs() {
            if self.s.len() >= 400_000 {
                break;
            }
            let Some(u) = g.as_unicode() else { continue };
            let t = props.transform * g.transform();
            let w = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(o) => o.advance_width(),
            }
            .unwrap_or(550.) as f64;
            let w = if w < 4. { w * 1000. } else { w }.clamp(200., 1500.);
            let b = t.transform_rect_bbox(Rect::new(0., -210., w, 850.));
            if !b.is_finite() || b.width() <= 0. || b.height() <= 0. {
                continue;
            }
            if let Some(raw) = &mut self.original {
                let direction =
                    Direction::new(t, matches!(run.writing_mode(), WritingMode::Vertical));
                match u {
                    BfString::Char(c) => raw.push(c, b, direction),
                    BfString::String(s) => {
                        let count = s.chars().count();
                        for (index, ch) in s.chars().enumerate() {
                            raw.push(ch, direction.part(b, index, count), direction);
                        }
                    }
                }
                continue;
            }
            let mut add = |c: char| {
                if !c.is_whitespace() {
                    for a in c.to_lowercase() {
                        self.s.push(a);
                        self.boxes.push(b);
                    }
                }
            };
            match u {
                BfString::Char(c) => add(c),
                BfString::String(s) => s.chars().for_each(add),
            }
        }
    }
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}
