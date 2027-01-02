//! Paginated, reflowable EPUB. Each page is indexed by its first source byte.
//! Reading anchors survive font, viewport and DPI changes.
use crate::{
    history::{Position, ReadingLayout, Zoom},
    pdf::{Chapter, Event, Info, Task},
    publication::Publication,
    raster::Raster,
    selection::{Direction, PageText},
    typeface::{Face, Font},
    view::{Box2, Tile, bx},
};
use hayro::kurbo::{Affine, Rect};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::Duration,
};

mod flow;
pub fn is_epub(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("epub"))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderFont {
    pub family: String,
    pub points: u16,
    pub weight: i32,
    pub italic: bool,
}
impl Default for ReaderFont {
    fn default() -> Self {
        Self {
            family: "Microsoft YaHei".into(),
            points: 15,
            weight: 400,
            italic: false,
        }
    }
}
impl ReaderFont {
    pub fn checked(mut self) -> Self {
        if self.family.trim().is_empty()
            || self.family.contains('\0')
            || self.family.encode_utf16().count() > 31
        {
            self.family = Self::default().family;
        }
        self.points = self.points.clamp(9, 36);
        if !(1..=1000).contains(&self.weight) {
            self.weight = Self::default().weight;
        }
        self
    }
    pub fn weight_for(&self, title: bool) -> i32 {
        if title {
            self.weight.max(600)
        } else {
            self.weight
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Spec {
    pub font: ReaderFont,
    w: i32,
    h: i32,
    dpi: i32,
    dark: bool,
    spacing: crate::settings::Spacing,
    pub paired: bool,
    pub original: bool,
}
impl Spec {
    pub fn new(
        area: Box2,
        scale: f64,
        font: &ReaderFont,
        dark: bool,
        layout: ReadingLayout,
    ) -> Self {
        let width = (area.w - 2 * (24. * scale) as i32).max(80);
        let column = (width - crate::view::gutter(scale)) / 2;
        // Keep about ten ideographs per column at the selected point size.
        let min_col = (232.0f64.max(font.points as f64 * 96. / 72. * 11.) * scale).round() as i32;
        let paired = layout.paired && column >= min_col;
        Self {
            font: font.clone(),
            w: if paired { column } else { width },
            paired,
            original: layout.original_epub(),
            h: (area.h - 2 * (14. * scale).round() as i32).max(50),
            dpi: (96. * scale).round() as i32,
            dark,
            spacing: Default::default(),
        }
    }
    pub fn with_spacing(mut self, spacing: crate::settings::Spacing) -> Self {
        // Original layout always follows the publisher's spacing.
        if !self.original {
            self.spacing = spacing;
        }
        self
    }
    pub fn size(&self, heading: bool) -> i32 {
        let px = (self.font.points as i32 * self.dpi + 36) / 72;
        if heading {
            (px * 7 / 5).min(self.w / 3)
        } else {
            px
        }
        .max(1)
    }
}
pub struct Map {
    pub has_cover: bool,
    pub spec: Spec,
    starts: Vec<usize>,
    images: Vec<(usize, usize, Box2)>,
    anchor: Option<(usize, usize)>,
}
impl Map {
    pub fn illustrations(
        &self,
        page: usize,
        rect: Box2,
    ) -> impl Iterator<Item = (usize, Box2)> + '_ {
        let first = self.images.partition_point(|&(i, _, _)| i < page);
        self.images[first..]
            .iter()
            .take_while(move |&&(i, _, _)| i == page)
            .map(move |&(_, index, b)| {
                let tile = Tile {
                    page,
                    pw: self.spec.w,
                    ph: self.spec.h,
                    rot: 0,
                    x: b.x,
                    y: b.y,
                    w: b.w,
                    h: b.h,
                };
                (index, tile.projected(rect))
            })
    }

    pub fn effective(&self, requested: ReadingLayout) -> ReadingLayout {
        ReadingLayout {
            paired: self.spec.paired,
            cover: requested.cover && self.has_cover,
            // Column dimensions follow the window, not the orientation of a PDF page.
            wide_alone: false,
            original: Some(self.spec.original),
            rtl: requested.rtl,
        }
    }
    pub(crate) fn page(&self, offset: usize) -> usize {
        self.starts
            .partition_point(|o| *o <= offset)
            .saturating_sub(1)
    }
    pub fn offset(&self, current: usize) -> usize {
        self.anchor
            .filter(|(i, _)| *i == current)
            .map_or(self.starts[current], |(_, o)| o)
    }
    pub fn restore(&mut self, offset: usize) -> Position {
        let i = self.page(offset);
        self.anchor = Some((i, offset));
        Position {
            page: i + 1,
            zoom: Zoom::Page,
            ..Default::default()
        }
    }
    pub fn moved(&mut self, current: usize) {
        if self.anchor.is_some_and(|(page, _)| page != current) {
            self.anchor = None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Orientation {
    Row,
    Column,
    Sideways,
    Pair,
}
#[derive(Clone, Copy)]
pub struct Line<'a> {
    pub text: &'a str,
    pub x: i32,
    pub y: i32,
    pub face: u16,
    pub color: Option<u32>,
    pub orientation: Orientation,
    pub note: bool,
}
#[derive(Default)]
struct Page<'a> {
    lines: Vec<Line<'a>>,
    images: Vec<(usize, Box2)>,
    paper: Option<u32>,
    fills: Vec<(Box2, u32)>,
    vertical: bool,
}
struct Layout<'a> {
    spec: Spec,
    font: Font,
    faces: Vec<Face>,
    face_ids: Vec<u16>,
    image_sizes: HashMap<usize, (i32, i32)>,
    widths: HashMap<(char, u16), i32>,
    pages: Vec<Page<'a>>,
}
fn east(c: char) -> bool {
    matches!(c,'\u{2e80}'..='\u{9fff}'|'\u{ac00}'..='\u{d7af}'|'\u{ff01}'..='\u{ff60}'|'\u{20000}'..='\u{323af}')
}
fn breakable(prev: char, c: char) -> bool {
    (prev.is_whitespace() || east(c) || east(prev) || prev == '-')
        && !"，。、：？！；）】》」』…’”！,.!?)%".contains(c)
        && !"（【《「『‘“(".contains(prev)
}
impl<'a> Layout<'a> {
    fn width(&mut self, c: char, face: u16) -> i32 {
        *self
            .widths
            .entry((c, face))
            .or_insert_with(|| self.font.width(c, face).max(1))
    }
    fn split(&mut self, s: &str, w: i32, heading: bool) -> usize {
        let mut width = 0;
        let mut last = 0;
        let mut prev = ' ';
        for (i, c) in s.char_indices() {
            if i > 0 && breakable(prev, c) {
                last = i;
            }
            width += self.width(c, heading as u16);
            if width > w && i > 0 {
                return if last > 0 { last } else { i };
            }
            prev = c;
        }
        s.len()
    }
    fn paginate(
        book: &'a Publication,
        spec: Spec,
        previous: Option<Self>,
    ) -> Result<(Self, Info), Event> {
        // Keep measured advances while resizing. Borrow line slices directly
        // from the publication instead of allocating another copy of the book.
        let mut layout = if let Some(mut prior) = previous.filter(|p| {
            p.spec.font == spec.font
                && p.spec.dpi == spec.dpi
                && p.spec.original == spec.original
                && p.spec.size(true) == spec.size(true)
        }) {
            prior.pages.clear();
            prior.spec = spec.clone();
            prior
        } else {
            Self::new(book, spec.clone())
        };
        let mut map = Map {
            has_cover: book.has_cover,
            spec: spec.clone(),
            starts: vec![],
            images: vec![],
            anchor: None,
        };
        if spec.original
            && let Some(styles) = &book.styles
        {
            layout.publisher(book, &styles.items, &mut map)?;
        }
        // A book with every element hidden still has a readable fallback.
        if layout.pages.is_empty() {
            layout.simple(book, &spec, &mut map)?;
        }
        // Keep only the painted image area interactive, including in paired
        // layouts, simple mode and full-page covers with white margins.
        for (i, page) in layout.pages.iter().enumerate() {
            for &(index, b) in &page.images {
                let (w, h) = *layout
                    .image_sizes
                    .entry(index)
                    .or_insert_with(|| book.image_size(index).unwrap_or((b.w, b.h)));
                let scale = (b.w as f64 / w as f64).min(b.h as f64 / h as f64);
                let (width, height) = (
                    (w as f64 * scale).round() as i32,
                    (h as f64 * scale).round() as i32,
                );
                map.images.push((
                    i,
                    index,
                    bx(
                        b.x + (b.w - width) / 2,
                        b.y + (b.h - height) / 2,
                        width,
                        height,
                    ),
                ));
            }
        }
        let toc = book
            .toc
            .iter()
            .map(|(title, offset, level)| Chapter {
                title: title.clone(),
                level: *level,
                page: map.page(*offset),
                destination: crate::pdf::Destination::Epub(*offset),
            })
            .collect();
        let dims = vec![(spec.w as f64, spec.h as f64); map.starts.len()];
        Ok((
            layout,
            Info {
                dims,
                toc,
                epub: Some(map),
            },
        ))
    }
    fn simple(&mut self, book: &'a Publication, spec: &Spec, map: &mut Map) -> Result<(), Event> {
        let em = spec.size(false);
        let spacing = spec.spacing;
        let edge = spacing.margin.choose([em, 2 * em, 3 * em]);
        let divisor = spacing.margin.choose([18, 12, 8]);
        let measure = spacing.margin.choose([44, 38, 32]);
        let pad = edge.min(spec.w / divisor).max((spec.w - measure * em) / 2);
        let top = (edge * 3 / 4).min(spec.h / divisor);
        let mut y = top;
        let mut fresh = true;
        let mut rows = 0;
        for (index, block) in book.blocks.iter().enumerate() {
            if block.chapter {
                fresh = true;
            }
            if block.image {
                self.pages.push(Page {
                    images: vec![(index, bx(0, 0, spec.w, spec.h))],
                    ..Default::default()
                });
                map.starts.push(block.start);
                fresh = true;
                continue;
            }
            let mut s = block.data.as_str();
            let size = spec.size(block.heading);
            let line_height = if block.heading {
                size * 3 / 2
            } else {
                (size * spacing.line.choose([14, 17, 20]) + 5) / 10
            };
            let mut indent = if !block.heading
                && s.chars()
                    .next()
                    .is_some_and(|c| (east(c) || "“‘".contains(c)) && !c.is_whitespace())
                && spec.w - 2 * pad > 10 * em
            {
                2 * em
            } else {
                0
            };
            while !s.is_empty() {
                rows += 1;
                if rows > 1_000_000 || self.pages.len() > 250_000 {
                    return Err(Event::Failed("EPUB 页数过多，无法完成排版。".into()));
                }
                if fresh || y + size * 5 / 4 > spec.h - top {
                    y = top;
                    fresh = false;
                    map.starts.push(block.start + block.data.len() - s.len());
                    self.pages.push(Page::default());
                }
                let len = self.split(s, spec.w - 2 * pad - indent, block.heading);
                let text = s[..len].trim_end();
                self.pages.last_mut().unwrap().lines.push(Line {
                    text,
                    x: pad + indent,
                    y,
                    face: block.heading as u16,
                    color: None,
                    orientation: Orientation::Row,
                    note: false,
                });
                y += line_height;
                s = s[len..].trim_start_matches(' ');
                indent = 0;
            }
            y += if block.heading {
                em * 2 / 3
            } else {
                spacing.paragraph.choose([0, em / 3, em * 2 / 3])
            };
        }
        Ok(())
    }
    fn chars(&self, index: usize) -> Vec<(char, Rect)> {
        let mut out = Vec::new();
        for line in &self.pages[index].lines {
            if line.note {
                continue;
            }
            let (mut x, mut y) = (line.x, line.y);
            let size = self.faces[line.face as usize].size;
            for (i, c) in line.text.chars().enumerate() {
                let (w, h) = match line.orientation {
                    Orientation::Row => (self.widths[&(c, line.face)], size * 5 / 4),
                    Orientation::Column => (size, size),
                    Orientation::Sideways => (size, self.widths[&(c, line.face)]),
                    // Keep both source characters in top-to-bottom selection order.
                    Orientation::Pair => (size, if i == 0 { size / 2 } else { size - size / 2 }),
                };
                out.push((
                    c,
                    Rect::new(x as f64, y as f64, (x + w) as f64, (y + h) as f64),
                ));
                if line.orientation == Orientation::Row {
                    x += w
                } else {
                    y += h
                }
            }
        }
        out
    }
    fn paint(
        &self,
        book: &Publication,
        t: Tile,
        cached: &mut Option<(usize, tiny_skia::Pixmap)>,
        custom: Option<u32>,
    ) -> Option<Raster> {
        let page = self.pages.get(t.page)?;
        let mut pic = Raster::new(t.w as u16, t.h as u16);
        let pixels = pic.pixels_mut();
        let ink = custom.map(crate::settings::ink);
        let paper = if let Some(rgb) = custom {
            (rgb | 0xff000000).to_le_bytes()
        } else if self.spec.dark {
            [39, 36, 32, 255]
        } else {
            (page.paper.unwrap_or(0xfffdfa) | 0xff000000).to_le_bytes()
        };
        for p in pixels.chunks_exact_mut(4) {
            p.copy_from_slice(&paper);
        }
        let clip = bx(t.x, t.y, t.w, t.h);
        for &(area, rgb) in page.fills.iter().filter(|_| custom.is_none()) {
            let rect = area.intersect(clip);
            if rect.w == 0 || rect.h == 0 {
                continue;
            }
            let fill = if self.spec.dark {
                [58, 53, 48, 255]
            } else {
                (rgb | 0xff000000).to_le_bytes()
            };
            for y in rect.y..rect.bottom() {
                let start = (((y - t.y) * t.w + (rect.x - t.x)) * 4) as usize;
                for pixel in pixels[start..start + rect.w as usize * 4].chunks_exact_mut(4) {
                    pixel.copy_from_slice(&fill);
                }
            }
        }
        for &(index, bounds) in &page.images {
            let visible = clip.intersect(bounds);
            if visible.w == 0 || visible.h == 0 {
                continue;
            }

            if cached.as_ref().is_none_or(|(key, _)| *key != index) {
                *cached = None;
                *cached = book
                    .image(index)
                    .and_then(|b| decode_image(&b))
                    .map(|p| (index, p));
            }
            if let Some((_, image)) = cached.as_ref() {
                let mut target = tiny_skia::PixmapMut::from_bytes(pixels, t.w as u32, t.h as u32)?;
                let w = image.width() as f32;
                let h = image.height() as f32;
                let scale = (bounds.w as f32 / w).min(bounds.h as f32 / h);
                let tx = bounds.x as f32 + (bounds.w as f32 - scale * w) * 0.5 - t.x as f32;
                let ty = bounds.y as f32 + (bounds.h as f32 - scale * h) * 0.5 - t.y as f32;
                let paint = tiny_skia::PixmapPaint {
                    quality: tiny_skia::FilterQuality::Bilinear,
                    ..Default::default()
                };
                target.draw_pixmap(
                    0,
                    0,
                    image.as_ref(),
                    &paint,
                    tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty),
                    None,
                );
            } else {
                let msg = Line {
                    text: "图片格式不受支持或文件损坏",
                    x: bounds.x,
                    y: bounds.y + bounds.h / 2,
                    face: 0,
                    color: ink,
                    orientation: Orientation::Row,
                    note: false,
                };
                self.font
                    .paint(pixels, t, &[msg], self.spec.dark && custom.is_none())?;
            }
        }
        if !page.lines.is_empty() {
            if let Some(color) = ink {
                // Change only text and paper. Covers and illustrations retain
                // their colors, and the original styled lines remain available.
                let lines: Vec<_> = page
                    .lines
                    .iter()
                    .map(|line| Line {
                        color: Some(color),
                        ..*line
                    })
                    .collect();
                self.font.paint(pixels, t, &lines, false)?;
            } else {
                self.font.paint(pixels, t, &page.lines, self.spec.dark)?;
            }
        }
        Some(pic)
    }
}
// PNG and JPEG are decoded only for displayed images, to premultiplied BGRA.
pub fn decode_image(bytes: &[u8]) -> Option<tiny_skia::Pixmap> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let valid = |w: u32, h: u32| {
        w > 0 && h > 0 && w <= 16384 && h <= 16384 && w as u64 * h as u64 <= 20_000_000
    };
    let (data, w, h, n) = if bytes.starts_with(b"\x89PNG") {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let info = reader.info();
        if !valid(info.width, info.height) {
            return None;
        }
        let mut data = vec![0; reader.output_buffer_size()?];
        let f = reader.next_frame(&mut data).ok()?;
        (data, f.width, f.height, f.color_type.samples())
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        let opts = DecoderOptions::default()
            .set_max_width(16384)
            .set_max_height(16384)
            .jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), opts);
        decoder.decode_headers().ok()?;
        let j = decoder.info()?;
        let (w, h) = (j.width as u32, j.height as u32);
        if !valid(w, h) {
            return None;
        }
        let data = decoder.decode().ok()?;
        let n = data.len() / (w * h) as usize;
        (data, w, h, n)
    } else {
        return None;
    };
    if !(1..=4).contains(&n) {
        return None;
    }
    let mut img = tiny_skia::Pixmap::new(w, h)?;
    for (p, s) in img.data_mut().chunks_exact_mut(4).zip(data.chunks_exact(n)) {
        let (r, g, b, a) = match s {
            [v] => (*v, *v, *v, 255),
            [v, a] => (*v, *v, *v, *a),
            [r, g, b] => (*r, *g, *b, 255),
            [r, g, b, a] => (*r, *g, *b, *a),
            _ => return None,
        };
        let mul = |x: u8| ((x as u16 * a as u16 + 127) / 255) as u8;
        p.copy_from_slice(&[mul(b), mul(g), mul(r), a]);
    }
    Some(img)
}
pub fn work(
    path: PathBuf,
    spec: Spec,
    rx: Receiver<Task>,
    emit: &impl Fn(Event) -> bool,
) -> Result<(), Event> {
    let mut book = Publication::open(&path, spec.original).map_err(|e| Event::Failed(e.into()))?;
    let (mut layout, info) = Layout::paginate(&book, spec, None)?;
    if !emit(Event::Opened(info)) {
        return Ok(());
    }
    let mut cached = None;
    let mut draws = VecDeque::new();
    let mut texts = VecDeque::new();
    let mut search = None;
    let mut pending: Option<Spec> = None;
    let mut paper = None;
    loop {
        if draws.is_empty() {
            cached = None;
        }
        let first = if pending.is_some() {
            // Coalesce WM_SIZE events during a live resize. No timer while idle.
            match rx.recv_timeout(Duration::from_millis(55)) {
                Ok(t) => Some(t),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let next = pending.take().unwrap();
                    let info;
                    if next.original && book.styles.is_none() {
                        drop(layout);
                        book = book.with_styles().map_err(|e| Event::Failed(e.into()))?;
                        (layout, info) = Layout::paginate(&book, next, None)?;
                    } else {
                        (layout, info) = Layout::paginate(&book, next, Some(layout))?;
                    }
                    if !emit(Event::Opened(info)) {
                        break;
                    }
                    continue;
                }
            }
        } else if draws.is_empty() && texts.is_empty() && search.is_none() {
            match rx.recv() {
                Ok(t) => Some(t),
                Err(_) => break,
            }
        } else {
            // Stop searches, including misses, as soon as the book is closed.
            match rx.try_recv() {
                Ok(t) => Some(t),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => break,
            }
        };
        for task in first.into_iter().chain(rx.try_iter()) {
            match task {
                Task::BookmarkTitle(id, i) => {
                    let text = layout
                        .pages
                        .get(i)
                        .map(|p| {
                            p.lines
                                .iter()
                                .filter(|line| !line.note)
                                .flat_map(|line| line.text.chars())
                                .take(60)
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    if !emit(Event::BookmarkTitle(id, text)) {
                        return Ok(());
                    }
                }
                Task::Picture(id, index) => {
                    let img = if cached.as_ref().is_some_and(|(idx, _)| *idx == index) {
                        cached.take().map(|(_, img)| img)
                    } else {
                        cached = None;
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            book.image(index).and_then(|bytes| decode_image(&bytes))
                        }))
                        .ok()
                        .flatten()
                    };
                    if !emit(Event::Picture(id, img)) {
                        return Ok(());
                    }
                }
                Task::Reflow(spec) => {
                    pending = Some(spec);
                    draws.clear();
                    texts.clear();
                    search = None;
                }
                Task::Draw {
                    tiles,
                    paper: color,
                    ..
                } => {
                    paper = color;
                    draws = tiles.into()
                }
                Task::Text(t) => texts = t.into(),
                Task::Find(q) => search = q,
            }
        }
        if pending.is_some() {
            continue;
        }
        let event = if let Some(tile) = draws.pop_front() {
            let pic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                layout.paint(&book, tile, &mut cached, paper)
            }))
            .ok()
            .flatten();
            Event::Image(tile, pic, paper)
        } else if let Some(i) = texts.pop_front() {
            if i >= layout.pages.len() {
                continue;
            }
            let mut out = PageText::default();
            let dir = if layout.pages[i].vertical {
                Direction::new(Affine::scale_non_uniform(1., -1.), true)
            } else {
                Direction::new(Affine::IDENTITY, false)
            };
            for (ch, r) in layout.chars(i) {
                out.push_epub(ch, r, dir);
            }
            Event::Text(i, out)
        } else if let Some(mut q) = search.take() {
            let n = layout.pages.len();
            let i = q.page(n);
            let hit = q.scan_epub(i, layout.chars(i));
            q.step += 1;
            if hit.is_none() && q.step <= n && (q.step < n || q.after.is_some()) {
                search = Some(q);
                continue;
            }
            Event::Found(q.id, hit)
        } else {
            continue;
        };
        if !emit(event) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod typography_tests {
    use super::*;
    use crate::tests::{Temp, typography_fixture};

    fn book(t: &Temp, h: &str, v: &str) -> Publication {
        let path = t.0.join("typography.epub");
        std::fs::write(&path, typography_fixture(h, v)).unwrap();
        Publication::open(&path, true).unwrap()
    }
    fn spec(height: i32) -> Spec {
        Spec::new(
            bx(0, 0, 560, height),
            1.,
            &ReaderFont::default(),
            false,
            ReadingLayout::default(),
        )
    }
    #[test]
    fn ruby_sits_above_rows_and_right_of_columns() {
        let t = Temp::new();
        let publication = book(
            &t,
            "<p>青い<ruby>海<rt>うみ</rt></ruby>。</p>",
            "<p>第12章<ruby>海<rt>うみ</rt></ruby>「ABC」2027年</p>",
        );
        let (layout, _) = Layout::paginate(&publication, spec(720), None)
            .ok()
            .unwrap();
        for (i, page) in layout.pages.iter().enumerate() {
            let base = page.lines.iter().find(|l| l.text == "海").unwrap();
            let rt = page.lines.iter().find(|l| l.note).unwrap();
            assert_eq!(rt.text, "うみ");
            let small = layout.faces[rt.face as usize].size;
            let big = layout.faces[base.face as usize].size;
            assert_eq!(small * 2, big);
            if i == 0 {
                assert!(rt.y + small <= base.y);
            } else {
                assert!(rt.x >= base.x + big);
                for (word, expected) in [
                    ("12", Orientation::Pair),
                    ("ABC", Orientation::Sideways),
                    ("2027", Orientation::Sideways),
                ] {
                    assert!(
                        page.lines
                            .iter()
                            .any(|l| l.text == word && l.orientation == expected)
                    );
                }
            }
            assert_eq!(
                layout.chars(i).iter().map(|(c, _)| *c).collect::<String>(),
                publication.blocks[i].data
            );
        }
    }
    #[test]
    fn embedded_outlines_match_layout_metrics_and_bad_fonts_fall_back() {
        let t = Temp::new();
        let publication = book(
            &t,
            "<p class='logo'>LITO海</p><p class='logo' style='font-weight:bold'>TEST</p>",
            "<p>海</p>",
        );
        let (layout, _) = Layout::paginate(&publication, spec(480), None)
            .ok()
            .unwrap();
        let line = &layout.pages[0].lines[0];
        let face = &layout.faces[line.face as usize];
        assert_eq!(face.embedded.as_deref(), Some("OEBPS/Fonts/test face.ttf"));
        assert_eq!(layout.widths[&('I', line.face)], face.size);
        assert!(layout.widths[&('海', line.face)] > 0);
        assert_eq!(
            layout.faces[layout.pages[0].lines[1].face as usize]
                .embedded
                .as_deref(),
            Some("OEBPS/Fonts/bad.otf")
        );
        let tile = Tile {
            page: 0,
            pw: layout.spec.w,
            ph: layout.spec.h,
            x: 0,
            y: 0,
            w: layout.spec.w,
            h: layout.spec.h,
            rot: 0,
        };
        let pix = layout.paint(&publication, tile, &mut None, None).unwrap();
        let pixel = |x: i32, y: i32| {
            let i = ((line.y + y) * tile.w + line.x + x) as usize * 4;
            &pix.pixels()[i..i + 4]
        };
        assert_eq!(pixel(5, 8), [83, 120, 6, 255]);
        assert_ne!(pixel(13, 8), [83, 120, 6, 255]);
        assert_eq!(pixel(30, 8), [83, 120, 6, 255]);
    }
    #[test]
    fn narrow_reflow_preserves_base_even_when_ruby_does_not_fit() {
        let t = Temp::new();
        let story = format!(
            "<p>山<ruby>東京<rt>{}</rt></ruby>駅<ruby>空<rt>そら</rt></ruby>港</p>",
            "と".repeat(80)
        );
        let publication = book(&t, &story, "<p>海</p>");
        let mut spec = spec(185);
        spec.w = 100;
        let (layout, _) = Layout::paginate(&publication, spec, None).ok().unwrap();
        assert_eq!(
            layout
                .pages
                .iter()
                .flat_map(|p| p.lines.iter())
                .filter(|l| l.note)
                .map(|l| l.text)
                .collect::<Vec<_>>(),
            ["そら"]
        );
        let text: String = (0..layout.pages.len())
            .flat_map(|i| layout.chars(i))
            .map(|(ch, _)| ch)
            .collect();
        assert_eq!(text, "山東京駅空港海");
    }

    #[test]
    fn page_break_moves_three_line_paragraph_together() {
        let t = Temp::new();
        let publication = book(
            &t,
            "<p>A</p><p>B</p><p>C</p><p class='logo'>LITOLITOLITO</p>",
            "<p>End</p>",
        );
        let mut spec = spec(228);
        spec.w = 114; // Four of the 20 px glyphs fit between the margins.
        let (layout, _) = Layout::paginate(&publication, spec, None).ok().unwrap();
        assert_eq!(layout.pages[0].lines.len(), 3);
        assert_eq!(
            layout.pages[1]
                .lines
                .iter()
                .map(|l| l.text)
                .collect::<Vec<_>>(),
            ["LITO"; 3]
        );
    }

    #[test]
    fn heading_stays_with_body_and_margins_collapse() {
        let t = Temp::new();
        let publication = book(
            &t,
            "<p>A</p><p>B</p><p>C</p><p>D</p><h2>Title</h2><p>Body</p><p style='margin-bottom:1em'>E</p><p style='margin-top:1em'>F</p>",
            "<p>Fin</p>",
        );
        let (layout, _) = Layout::paginate(&publication, spec(228), None)
            .ok()
            .unwrap();
        let lines = &layout.pages[1].lines;
        assert_eq!(
            lines.iter().map(|l| l.text).collect::<Vec<_>>(),
            ["Title", "Body", "E", "F"]
        );
        assert_eq!(lines[3].y - lines[2].y, 50);
    }
}
