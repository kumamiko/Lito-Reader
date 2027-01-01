//! Flow inline runs along the same logical axes for rows and vertical columns.
//! Only the current line needs a character buffer. Page runs borrow the source.
use super::*;
use crate::{
    css::{Align, Style, Writing},
    publication::Block,
};

struct Cell {
    start: usize,
    end: usize,
    ch: char,
    style: u16,
    width: i32,
    gap: i32,
}

#[derive(Clone, Copy)]
struct Axes {
    writing: Writing,
    bounds: Box2,
}
impl Axes {
    fn vertical(self) -> bool {
        self.writing != Writing::Horizontal
    }
    fn inline(self) -> i32 {
        if self.vertical() {
            self.bounds.h
        } else {
            self.bounds.w
        }
    }
    fn depth(self) -> i32 {
        if self.vertical() {
            self.bounds.w
        } else {
            self.bounds.h
        }
    }
    fn rect(self, i: i32, b: i32, advance: i32, size: i32) -> Box2 {
        let r = self.bounds;
        match self.writing {
            Writing::Horizontal => bx(r.x + i, r.y + b, advance, size),
            Writing::RightToLeft => bx(r.right() - b - size, r.y + i, size, advance),
            Writing::LeftToRight => bx(r.x + b, r.y + i, size, advance),
        }
    }
    // Physical CSS edges in [before, end, after, start] order.
    fn edges(self, values: [crate::css::Length; 4], em: i32) -> [i32; 4] {
        let [t, r, b, l] = values.map(|v| v.px(em, self.inline()).max(0));
        let [before, end, after, start] = match self.writing {
            Writing::Horizontal => [t, r, b, l],
            Writing::RightToLeft => [r, b, l, t],
            Writing::LeftToRight => [l, b, r, t],
        };
        [
            before.min(self.depth() / 4),
            end.min(self.inline() / 5),
            after.min(self.depth() / 4),
            start.min(self.inline() / 5),
        ]
    }
}

struct Cursor {
    chapter: Option<usize>,
    used: i32,
    fresh: bool,
    writing: Writing,
}
impl Cursor {
    fn place<'p, 'a>(
        &mut self,
        pages: &'p mut Vec<Page<'a>>,
        map: &mut Map,
        st: &Style,
        offset: usize,
        axes: Axes,
        height: i32,
    ) -> Result<&'p mut Page<'a>, Event> {
        if self.fresh || self.used + height > axes.depth() {
            if pages.len() >= 250_000 {
                return Err(too_many());
            }
            // Preserve leading margins except when a paragraph wraps to a new page.
            if !self.fresh || self.used + height > axes.depth() {
                self.used = 0;
            }
            // A chapter can begin with a hidden heading. Its TOC link must
            // still land on the first visible page of this chapter.
            map.starts.push(self.chapter.take().unwrap_or(offset));
            pages.push(Page {
                vertical: axes.vertical(),
                paper: st.paper,
                ..Default::default()
            });
            self.fresh = false;
        }
        Ok(pages.last_mut().unwrap())
    }
}
fn too_many() -> Event {
    Event::Failed("EPUB 页数或样式片段过多，无法完成排版。".into())
}
fn family(names: &str) -> String {
    names
        .split(',')
        .map(|s| match s.to_ascii_lowercase().as_str() {
            "serif" => "SimSun",
            "sans-serif" => "Microsoft YaHei",
            "monospace" => "Consolas",
            "system-ui" => "Segoe UI",
            _ => s,
        })
        .collect::<Vec<_>>()
        .join(",")
}
impl<'a> Layout<'a> {
    pub(super) fn new(book: &Publication, spec: Spec) -> Self {
        let mut faces = vec![];
        for heading in [false, true] {
            faces.push(Face {
                family: spec.font.family.clone(),
                size: spec.size(heading),
                weight: spec.font.weight_for(heading),
                italic: spec.font.italic,
                underline: false,
            });
        }
        let mut face_ids = vec![];
        if spec.original
            && let Some(styles) = &book.styles
        {
            for st in &styles.items {
                let entry = Face {
                    family: st
                        .family
                        .as_deref()
                        .map(family)
                        .unwrap_or_else(|| spec.font.family.clone()),
                    size: (spec.size(false) as f32 * st.size).round().clamp(6., 256.) as i32,
                    weight: st.weight.unwrap_or(spec.font.weight),
                    italic: st.italic.unwrap_or(spec.font.italic),
                    underline: st.underline,
                };
                // Bound native font handles even when every span has its own style.
                let id = if let Some(id) = faces.iter().position(|v| v == &entry) {
                    id
                } else if faces.len() < 128 {
                    faces.push(entry);
                    faces.len() - 1
                } else {
                    0
                };
                face_ids.push(id as u16);
            }
        }
        Self {
            font: Font::new(&faces),
            faces,
            face_ids,
            spec,
            widths: HashMap::new(),
            pages: vec![],
            image_sizes: HashMap::new(),
        }
    }

    // Return the next UTF-8 offset, including skipped whitespace and invisible runs.
    fn wrap(
        &mut self,
        block: &Block,
        styles: &[Style],
        start: usize,
        limit: i32,
        vertical: bool,
        cells: &mut Vec<Cell>,
    ) -> usize {
        cells.clear();
        let mut k = block.spans.partition_point(|s| s.start <= start);
        let mut last = 0;
        let mut advance = 0;
        let mut next = block.data.len();
        for (i, ch) in block.data[start..].char_indices() {
            let i = i + start;
            while k < block.spans.len() && block.spans[k].start <= i {
                k += 1;
            }
            let style = if k == 0 {
                block.style
            } else {
                block.spans[k - 1].style
            };
            if styles[style as usize].hidden || (cells.is_empty() && ch == ' ') {
                continue;
            }
            let face = self.face_ids[style as usize];
            let width = if vertical {
                self.faces[face as usize].size
            } else {
                self.width(ch, face)
            };
            if let Some(prev) = cells.last() {
                if breakable(prev.ch, ch) {
                    last = cells.len();
                }
                if advance + width > limit {
                    next = i;
                    if ch != ' ' && last > 0 && last < cells.len() {
                        next = cells[last].start;
                        cells.truncate(last);
                    }
                    break;
                }
            }
            cells.push(Cell {
                start: i,
                end: i + ch.len_utf8(),
                ch,
                style,
                width,
                gap: 0,
            });
            advance += width;
        }
        while cells.last().is_some_and(|c| c.ch == ' ') {
            cells.pop();
        }
        next
    }

    pub(super) fn publisher(
        &mut self,
        book: &'a Publication,
        styles: &[Style],
        map: &mut Map,
    ) -> Result<(), Event> {
        let em = self.spec.size(false);
        let (w, h) = (self.spec.w, self.spec.h);
        let pad = (em * 2).min(w / 12).max((w - 38 * em) / 2);
        let top = (em * 3 / 2).min(h / 12);
        let bounds = bx(pad, top, w - 2 * pad, h - 2 * top);
        let mut cursor = Cursor {
            chapter: None,
            used: 0,
            fresh: true,
            writing: Writing::Horizontal,
        };
        let mut cells = Vec::new();
        let mut runs = 0;
        for (index, block) in book.blocks.iter().enumerate() {
            let st = &styles[block.style as usize];
            if block.chapter {
                cursor.fresh = true;
                cursor.chapter = Some(block.start);
            }
            if st.hidden {
                continue;
            }
            let axes = Axes {
                writing: st.writing,
                bounds,
            };
            let vertical = axes.vertical();
            let full = index == 0 && book.has_cover && block.image;
            cursor.fresh |= st.before || cursor.writing != st.writing || full;
            cursor.writing = st.writing;
            if cursor.fresh {
                cursor.used = 0;
            }
            let [mt, mr, mb, ml] = axes.edges(st.margin, em);
            let [pt, pr, pb, pl] = axes.edges(st.padding, em);
            cursor.used += mt;
            let left = ml + pl;
            let available = axes.inline() - left - mr - pr;
            if block.image {
                let mut rect = bx(0, 0, w, h);
                let mut depth = axes.depth();
                if !full {
                    let (iw, ih) = *self
                        .image_sizes
                        .entry(index)
                        .or_insert_with(|| book.image_size(index).unwrap_or((4, 3)));
                    let max_w = if vertical { axes.depth() } else { available };
                    let max_h = if vertical { available } else { axes.depth() };
                    let width = |l: crate::css::Length| l.px(em, max_w).clamp(1, max_w);
                    let target = st
                        .width
                        .map(width)
                        .unwrap_or(max_w)
                        .min(st.max_width.map(width).unwrap_or(max_w));
                    let scale = (target as f64 / iw as f64).min(max_h as f64 / ih as f64);
                    let (a, b) = (
                        (iw as f64 * scale).round().max(1.) as i32,
                        (ih as f64 * scale).round().max(1.) as i32,
                    );
                    let (advance, extent) = if vertical { (b, a) } else { (a, b) };
                    depth = extent;
                    cursor.place(&mut self.pages, map, st, block.start, axes, depth)?;
                    let offset = if st.align == Align::End {
                        available - advance
                    } else {
                        (available - advance) / 2
                    };
                    rect = axes.rect(left + offset, cursor.used, advance, depth);
                } else {
                    cursor.place(&mut self.pages, map, st, block.start, axes, depth)?;
                }
                self.pages.last_mut().unwrap().images.push((index, rect));
                cursor.used += depth + mb;
                cursor.fresh = full || st.after;
                continue;
            }
            let mut start = 0;
            let mut first = true;
            let mut any = false;
            while start < block.data.len() {
                let indent = if first {
                    st.indent.px(em, available).clamp(-left, available / 2)
                } else {
                    0
                };
                let limit = available - indent;
                let next = self.wrap(block, styles, start, limit, vertical, &mut cells);
                debug_assert!(next > start);
                if cells.is_empty() {
                    start = next;
                    continue;
                }
                let mut max_size = 0;
                let mut line = 0;
                let mut width = 0;
                for cell in &cells {
                    let sz = self.faces[self.face_ids[cell.style as usize] as usize].size;
                    max_size = max_size.max(sz);
                    line = line.max((sz as f32 * styles[cell.style as usize].line).round() as i32);
                    width += cell.width;
                }
                let ink = if vertical { max_size } else { max_size * 5 / 4 };
                line = line.max(ink);
                let above = if first { pt } else { 0 };
                let below = if next == block.data.len() { pb } else { 0 };
                let height = above + line + below;
                let page =
                    cursor.place(&mut self.pages, map, st, block.start + start, axes, height)?;
                if let Some(rgb) = st.background {
                    page.fills.push((
                        axes.rect(ml, cursor.used, axes.inline() - ml - mr, height),
                        rgb,
                    ));
                }
                let extra = (limit - width).max(0);
                let mut pos = left
                    + indent
                    + match st.align {
                        Align::Center => extra / 2,
                        Align::End => extra,
                        _ => 0,
                    };
                if st.align == Align::Justify
                    && next < block.data.len()
                    && extra > 0
                    && extra < limit / 3
                {
                    justify(&mut cells, extra);
                }
                let mut from = 0;
                while from < cells.len() {
                    runs += 1;
                    if runs > 1_000_000 {
                        return Err(too_many());
                    }
                    let first_cell = &cells[from];
                    let style = first_cell.style as usize;
                    let face = self.face_ids[style];
                    let size = self.faces[face as usize].size;
                    let mut end = from + 1;
                    let mut advance = first_cell.width;
                    while end < cells.len()
                        && cells[end - 1].gap == 0
                        && cells[end].style == first_cell.style
                        && cells[end].start == cells[end - 1].end
                    {
                        advance += cells[end].width;
                        end += 1;
                    }
                    let baseline = if vertical {
                        (max_size - size) / 2
                    } else {
                        max_size - size
                    };
                    let offset = cursor.used + above + (line - ink) / 2 + baseline;
                    let r = axes.rect(
                        pos,
                        offset,
                        advance,
                        if vertical { size } else { size * 5 / 4 },
                    );
                    let span = &styles[style];
                    if span.background != st.background
                        && let Some(rgb) = span.background
                    {
                        page.fills.push((r, rgb));
                    }
                    page.lines.push(Line {
                        text: &block.data[first_cell.start..cells[end - 1].end],
                        x: r.x,
                        y: r.y,
                        face,
                        color: span.color,
                        vertical,
                    });
                    pos += advance + cells[end - 1].gap;
                    from = end;
                }
                cursor.used += height;
                start = next;
                first = false;
                any = true;
            }
            if any {
                cursor.used += mb;
                cursor.fresh = st.after;
            } else {
                cursor.used -= mt;
            }
        }
        Ok(())
    }
}

// Distribute whole pixels only at legal breaks. Runs end at expanded gaps,
// so selection uses exactly the same pen positions as the paint backend.
fn justify(cells: &mut [Cell], extra: i32) {
    let mut count = cells
        .windows(2)
        .filter(|pair| breakable(pair[0].ch, pair[1].ch))
        .count() as i32;
    let mut remaining = extra;
    for i in 1..cells.len() {
        if count == 0 {
            break;
        }
        if breakable(cells[i - 1].ch, cells[i].ch) {
            let gap = (remaining + count / 2) / count;
            cells[i - 1].gap = gap;
            remaining -= gap;
            count -= 1;
        }
    }
}
