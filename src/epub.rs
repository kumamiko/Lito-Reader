//! Paginated, reflowable EPUB. Each page is indexed by its first source byte.
//! Reading anchors survive font, viewport and DPI changes.
use crate::{
    history::{Position, ReadingLayout, Zoom},
    pdf::{Chapter, Event, Info, Task},
    publication::Publication,
    selection::{Direction, PageText},
    typeface::Font,
    view::{Box2, Tile},
};
use hayro::{
    kurbo::{Affine, Rect},
    vello_cpu::Pixmap,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::Duration,
};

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
    pub paired: bool,
}
impl Spec {
    pub fn new(area: Box2, scale: f64, font: &ReaderFont, dark: bool, dual: bool) -> Self {
        let width = (area.w - 2 * (24. * scale) as i32).max(80);
        let column = (width - crate::view::gutter(scale)) / 2;
        // Keep about ten ideographs per column at the selected point size.
        let min_col = (232.0f64.max(font.points as f64 * 96. / 72. * 11.) * scale).round() as i32;
        let paired = dual && column >= min_col;
        Self {
            font: font.clone(),
            w: if paired { column } else { width },
            paired,
            h: (area.h - 2 * (14. * scale).round() as i32).max(50),
            dpi: (96. * scale).round() as i32,
            dark,
        }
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
    anchor: Option<(usize, usize)>,
}
impl Map {
    pub fn effective(&self, requested: ReadingLayout) -> ReadingLayout {
        ReadingLayout {
            paired: self.spec.paired,
            cover: requested.cover && self.has_cover,
            // Column dimensions follow the window, not the orientation of a PDF page.
            wide_alone: false,
            rtl: requested.rtl,
        }
    }
    fn page(&self, offset: usize) -> usize {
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

pub struct Line<'a> {
    pub text: &'a str,
    pub x: i32,
    pub y: i32,
    pub heading: bool,
}
#[derive(Default)]
struct Page<'a> {
    lines: Vec<Line<'a>>,
    image: Option<usize>,
}
struct Layout<'a> {
    spec: Spec,
    font: Font,
    widths: HashMap<(char, bool), i32>,
    pages: Vec<Page<'a>>,
}
fn east(c: char) -> bool {
    matches!(c,'\u{2e80}'..='\u{9fff}'|'\u{ac00}'..='\u{d7af}'|'\u{ff01}'..='\u{ff60}'|'\u{20000}'..='\u{323af}')
}
impl<'a> Layout<'a> {
    fn width(&mut self, c: char, heading: bool) -> i32 {
        *self
            .widths
            .entry((c, heading))
            .or_insert_with(|| self.font.width(c, heading).max(1))
    }
    fn split(&mut self, s: &str, w: i32, heading: bool) -> usize {
        let mut width = 0;
        let mut last = 0;
        let mut prev = ' ';
        for (i, c) in s.char_indices() {
            if i > 0
                && (prev.is_whitespace() || east(c) || east(prev) || prev == '-')
                && !"，。、：？！；）】》」』…’”！,.!?)%".contains(c)
                && !"（【《「『‘“(".contains(prev)
            {
                last = i;
            }
            width += self.width(c, heading);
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
                && p.spec.size(true) == spec.size(true)
        }) {
            prior.pages.clear();
            prior.spec = spec.clone();
            prior
        } else {
            Self {
                font: Font::new(&spec),
                spec: spec.clone(),
                widths: HashMap::new(),
                pages: vec![],
            }
        };
        let mut map = Map {
            has_cover: book.has_cover,
            spec: spec.clone(),
            starts: vec![],
            anchor: None,
        };
        let em = spec.size(false);
        let pad = (em * 2).min(spec.w / 12).max((spec.w - 38 * em) / 2);
        let top = (em * 3 / 2).min(spec.h / 12);
        let mut y = top;
        let mut fresh = true;
        let mut rows = 0;
        for (index, block) in book.blocks.iter().enumerate() {
            if block.chapter {
                fresh = true;
            }
            if block.image {
                layout.pages.push(Page {
                    image: Some(index),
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
                (size * 17 + 5) / 10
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
                if rows > 1_000_000 || layout.pages.len() > 250_000 {
                    return Err(Event::Failed("EPUB 页数过多，无法完成排版。".into()));
                }
                if fresh || y + size * 5 / 4 > spec.h - top {
                    y = top;
                    fresh = false;
                    map.starts.push(block.start + block.data.len() - s.len());
                    layout.pages.push(Page::default());
                }
                let len = layout.split(s, spec.w - 2 * pad - indent, block.heading);
                let text = s[..len].trim_end();
                layout.pages.last_mut().unwrap().lines.push(Line {
                    text,
                    x: pad + indent,
                    y,
                    heading: block.heading,
                });
                y += line_height;
                s = s[len..].trim_start_matches(' ');
                indent = 0;
            }
            y += if block.heading { em * 2 / 3 } else { em / 3 };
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
    fn chars(&self, index: usize) -> Vec<(char, Rect)> {
        let mut out = Vec::new();
        for line in &self.pages[index].lines {
            let mut x = line.x;
            let h = self.spec.size(line.heading) * 5 / 4;
            for c in line.text.chars() {
                let w = self.widths[&(c, line.heading)];
                out.push((
                    c,
                    Rect::new(x as f64, line.y as f64, (x + w) as f64, (line.y + h) as f64),
                ));
                x += w;
            }
        }
        out
    }
    fn paint(
        &self,
        book: &Publication,
        t: Tile,
        cached: &mut Option<(usize, tiny_skia::Pixmap)>,
    ) -> Option<Pixmap> {
        let page = self.pages.get(t.page)?;
        let mut pic = Pixmap::new(t.w as u16, t.h as u16);
        let pixels = pic.data_as_u8_slice_mut();
        let paper = if self.spec.dark {
            [39, 36, 32, 255]
        } else {
            [250, 253, 255, 255]
        };
        for p in pixels.chunks_exact_mut(4) {
            p.copy_from_slice(&paper);
        }
        if let Some(index) = page.image {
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
                let scale = (t.pw as f32 / w).min(t.ph as f32 / h);
                let tx = (t.pw as f32 - scale * w) * 0.5 - t.x as f32;
                let ty = (t.ph as f32 - scale * h) * 0.5 - t.y as f32;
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
                    x: self.spec.size(false),
                    y: t.ph / 2,
                    heading: false,
                };
                self.font.paint(pixels, t, &[msg], self.spec.dark)?;
            }
        } else {
            self.font.paint(pixels, t, &page.lines, self.spec.dark)?;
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
    let book = Publication::open(&path).map_err(|e| Event::Failed(e.into()))?;
    let (mut layout, info) = Layout::paginate(&book, spec, None)?;
    if !emit(Event::Opened(info)) {
        return Ok(());
    }
    let mut cached = None;
    let mut draws = VecDeque::new();
    let mut texts = VecDeque::new();
    let mut search = None;
    let mut pending = None;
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
                    let info;
                    (layout, info) =
                        Layout::paginate(&book, pending.take().unwrap(), Some(layout))?;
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
            None
        };
        for task in first.into_iter().chain(rx.try_iter()) {
            match task {
                Task::Reflow(spec) => {
                    pending = Some(spec);
                    draws.clear();
                    texts.clear();
                    search = None;
                }
                Task::Draw { tiles, .. } => draws = tiles.into(),
                Task::Text(t) => texts = t.into(),
                Task::Find(q) => search = q,
            }
        }
        if pending.is_some() {
            continue;
        }
        let event = if let Some(tile) = draws.pop_front() {
            let pic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                layout.paint(&book, tile, &mut cached)
            }))
            .ok()
            .flatten();
            Event::Image(tile, pic)
        } else if let Some(i) = texts.pop_front() {
            if i >= layout.pages.len() {
                continue;
            }
            let mut out = PageText::default();
            let dir = Direction::new(Affine::IDENTITY, false);
            for (ch, r) in layout.chars(i) {
                out.push(ch, r, dir);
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
