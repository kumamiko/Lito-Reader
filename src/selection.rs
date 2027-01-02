//! Geometry stays in PDF page coordinates. Only the visible pages keep their
//! glyphs. When a range spans offscreen pages, copy streams those one at a time.
use crate::{
    pdf,
    view::{Box2, View, bx},
};
use hayro::kurbo::{Affine, Point, Rect};
use std::{collections::BTreeMap, ops::Range};

#[derive(Clone, Copy, PartialEq)]
pub struct Direction {
    vertical: bool,
    reverse: bool,
}
impl Direction {
    pub fn new(t: Affine, vertical: bool) -> Self {
        let [a, b, c, d, _, _] = t.as_coeffs();
        let (dx, dy) = if vertical { (-c, -d) } else { (a, b) };
        let vertical = dy.abs() > dx.abs();
        Self {
            vertical,
            reverse: if vertical { dy < 0. } else { dx < 0. },
        }
    }
    fn along(self, p: Point) -> f64 {
        let pos = if self.vertical { p.y } else { p.x };
        if self.reverse { -pos } else { pos }
    }
    fn across(self, p: Point) -> f64 {
        if self.vertical { p.x } else { p.y }
    }
    fn size(self, r: Rect) -> f64 {
        if self.vertical { r.width() } else { r.height() }
    }
    fn advance(self, r: Rect) -> f64 {
        if self.vertical { r.height() } else { r.width() }
    }
    pub fn part(self, mut r: Rect, i: usize, n: usize) -> Rect {
        let j = if self.reverse { n - 1 - i } else { i };
        let d = self.advance(r) / n as f64;
        if self.vertical {
            r.y0 += j as f64 * d;
            r.y1 = r.y0 + d;
        } else {
            r.x0 += j as f64 * d;
            r.x1 = r.x0 + d;
        }
        r
    }
}

struct Line {
    dir: Direction,
    bounds: Rect,
    chars: Range<usize>,
}
#[derive(Default)]
pub struct PageText {
    cells: Vec<(char, Rect)>,
    lines: Vec<Line>,
    failed: bool,
}
impl PageText {
    pub fn failed() -> Self {
        Self {
            failed: true,
            ..Self::default()
        }
    }
    pub fn push(&mut self, ch: char, r: Rect, dir: Direction) {
        self.add_cell(ch, r, dir, true);
    }
    // EPUB already has explicit spaces. Ruby and justification can add
    // visual spacing between glyphs without changing the source string.
    pub fn push_epub(&mut self, ch: char, r: Rect, dir: Direction) {
        self.add_cell(ch, r, dir, false);
    }
    fn add_cell(&mut self, ch: char, r: Rect, dir: Direction, infer_spaces: bool) {
        if self.failed || ch.is_control() {
            return;
        }
        // Never silently copy a truncated page or exhaust memory on junk.
        if self.cells.len() >= 120_000 {
            *self = Self::failed();
            return;
        }
        let mut join = false;
        if let Some(line) = self.lines.last()
            && line.dir == dir
            && let Some(&(prev, b)) = self.cells.last()
        {
            let height = dir.size(r).max(dir.size(b));
            let delta = dir.along(r.center()) - dir.along(b.center());
            let gap = delta - (dir.advance(b) + dir.advance(r)) * 0.5;
            join = (dir.across(b.center()) - dir.across(r.center())).abs() < height * 0.45
                && delta >= -height * 0.35
                && gap <= height * 1.6;
            // Some PDF producers place words with TJ spacing and no space glyph.
            if infer_spaces
                && join
                && gap > height * 0.17
                && !prev.is_whitespace()
                && !ch.is_whitespace()
            {
                self.cells.push((' ', b.union(r)));
            }
        }
        if !join {
            let offset = self.cells.len();
            self.lines.push(Line {
                dir,
                bounds: r,
                chars: offset..offset,
            });
        }
        self.cells.push((ch, r));
        let line = self.lines.last_mut().unwrap();
        line.bounds = line.bounds.union(r);
        line.chars.end = self.cells.len();
    }
    // Map to the nearest insertion boundary, not just the nearest glyph.
    fn caret(&self, p: Point) -> usize {
        let distance = |l: &Line| {
            let d = l.dir;
            let r = l.bounds;
            let cross = ((d.across(p) - d.across(r.center())).abs() - d.size(r) * 0.5).max(0.);
            let along = ((d.along(p) - d.along(r.center())).abs() - d.advance(r) * 0.5).max(0.);
            cross * cross + 0.02 * along * along
        };
        let Some(line) = self
            .lines
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        else {
            return 0;
        };
        let d = line.dir;
        if !d.vertical {
            if p.y < line.bounds.y0 && line.chars.start == 0 {
                return 0;
            }
            if p.y > line.bounds.y1 && line.chars.end == self.cells.len() {
                return self.cells.len();
            }
        }
        let pos = d.along(p);
        line.chars
            .clone()
            .find(|&i| d.along(self.cells[i].1.center()) >= pos)
            .unwrap_or(line.chars.end)
    }
    pub fn excerpt(&self) -> String {
        self.lines
            .iter()
            .find_map(|line| {
                let text: String = self.cells[line.chars.clone()]
                    .iter()
                    .take(100)
                    .map(|(c, _)| *c)
                    .collect();
                (!text.trim().is_empty()).then_some(text)
            })
            .unwrap_or_default()
    }
    fn slices(&self, range: Range<usize>) -> impl Iterator<Item = &[(char, Rect)]> {
        self.lines.iter().filter_map(move |line| {
            let start = range.start.max(line.chars.start);
            let end = range.end.min(line.chars.end);
            (start < end).then(|| &self.cells[start..end])
        })
    }
    fn append(&self, range: Range<usize>, out: &mut String) {
        for row in self.slices(range) {
            if !out.is_empty() {
                out.push_str("\r\n");
            }
            out.extend(row.iter().map(|(c, _)| *c));
        }
    }
}

fn transform(view: &View, index: usize) -> Affine {
    let page = view.rect(index);
    let (w, h) = view.dims[index];
    let (rw, rh) = if view.rot % 2 == 0 { (w, h) } else { (h, w) };
    Affine::translate((page.x as f64, page.y as f64))
        * Affine::scale_non_uniform(page.w as f64 / rw.max(1.), page.h as f64 / rh.max(1.))
        * pdf::turn(view.rot, w, h)
}

#[derive(Clone, Copy, PartialEq)]
struct Mark {
    page: usize,
    point: Point,
}
impl Mark {
    fn at(view: &View, x: i32, y: i32) -> Self {
        let x = x.clamp(view.area.x, view.area.right() - 1);
        let y = y.clamp(view.area.y, view.area.bottom() - 1);
        let page = view.nearest_page(x, y);
        let point = transform(view, page).inverse() * Point::new(x as f64, y as f64);
        Self { page, point }
    }
}
#[derive(Clone, Copy)]
struct Span {
    anchor: Mark,
    tip: Mark,
}
impl Span {
    fn ordered(self) -> (Mark, Mark) {
        if self.anchor.page <= self.tip.page {
            (self.anchor, self.tip)
        } else {
            (self.tip, self.anchor)
        }
    }
    fn indices(self, index: usize, page: &PageText) -> Range<usize> {
        let (a, b) = self.ordered();
        let start = if a.page == index {
            page.caret(a.point)
        } else {
            0
        };
        let end = if b.page == index {
            page.caret(b.point)
        } else {
            page.cells.len()
        };
        start.min(end)..start.max(end)
    }
}

struct CopyJob {
    next: usize,
    last: usize,
    text: String,
}
#[derive(Default)]
pub struct Selection {
    span: Option<Span>,
    pages: BTreeMap<usize, PageText>,
    waiting: Vec<usize>,
    copy: Option<CopyJob>,
    ready: Option<Result<String, &'static str>>,
}
impl Selection {
    pub fn clear(&mut self) {
        self.span = None;
        self.copy = None;
        self.ready = None;
    }
    pub fn has_range(&self) -> bool {
        self.span.is_some_and(|s| s.anchor != s.tip)
    }
    pub fn begin(&mut self, view: &View, x: i32, y: i32) {
        self.clear();
        if view.layout.paired && view.hit_page(x, y).is_none() {
            return;
        }
        let anchor = Mark::at(view, x, y);
        self.span = Some(Span {
            anchor,
            tip: anchor,
        });
    }
    pub fn extend(&mut self, view: &View, x: i32, y: i32) {
        if let Some(s) = &mut self.span {
            let tip = Mark::at(view, x, y);
            if s.tip != tip {
                s.tip = tip;
                self.copy = None;
                self.ready = None;
            }
        }
    }
    pub fn hint(&self, i: usize) -> &'static str {
        if self.copy.is_some() {
            return "正在提取选中文字…";
        }
        match self.pages.get(&i) {
            None => "正在读取文字…",
            Some(p) if p.failed => "此页文字提取失败    V 退出",
            Some(p) if p.cells.is_empty() => "此页没有可选文字    V 退出",
            _ if self.has_range() => "文本选择    Ctrl + C 复制    Esc 清除选区",
            _ => "文本选择    拖选后 Ctrl + C 复制    V 退出",
        }
    }
    pub fn receive(&mut self, i: usize, page: PageText) {
        self.waiting.retain(|&id| id != i);
        self.pages.insert(i, page);
    }
    pub fn request_copy(&mut self) {
        if let Some(s) = self.span
            && self.has_range()
        {
            let (a, b) = s.ordered();
            self.ready = None;
            self.copy = Some(CopyJob {
                next: a.page,
                last: b.page,
                text: String::new(),
            });
        } else {
            self.ready = Some(Err("请先拖选需要复制的文字。"));
        }
    }
    pub fn take_copy(&mut self) -> Option<Result<String, &'static str>> {
        self.ready.take()
    }
    fn advance_copy(&mut self) {
        let (Some(span), Some(mut job)) = (self.span, self.copy.take()) else {
            return;
        };
        while job.next <= job.last {
            let Some(page) = self.pages.get(&job.next) else {
                self.copy = Some(job);
                return;
            };
            if page.failed {
                self.ready = Some(Err("部分页面文字提取失败，未复制。"));
                return;
            }
            page.append(span.indices(job.next, page), &mut job.text);
            job.next += 1;
        }
        self.ready = Some(if job.text.trim().is_empty() {
            Err("选区中没有可复制的文字。")
        } else {
            Ok(job.text)
        });
    }
    pub fn requests(&mut self, view: &View) -> Option<Vec<usize>> {
        self.advance_copy();
        let visible = view.visible();
        self.pages.retain(|i, _| visible.contains(i));
        let mut need = Vec::new();
        if let Some(job) = &self.copy {
            need.push(job.next)
        }
        for i in visible {
            let clip = view.rect(i).intersect(view.area);
            if clip.w > 0 && clip.h > 0 && !self.pages.contains_key(&i) && need.first() != Some(&i)
            {
                need.push(i);
            }
        }
        if need == self.waiting {
            return None;
        }
        self.waiting.clone_from(&need);
        Some(need)
    }
    pub fn rects(&self, view: &View) -> Vec<Box2> {
        let Some(s) = self.span.filter(|s| s.anchor != s.tip) else {
            return vec![];
        };
        let (a, b) = s.ordered();
        let mut out = Vec::new();
        for (&i, page) in self.pages.range(a.page..=b.page) {
            let map = transform(view, i);
            let clip = view.rect(i).intersect(view.area);
            for slice in page.slices(s.indices(i, page)) {
                let rect = slice
                    .iter()
                    .map(|(_, r)| *r)
                    .reduce(|a, b| a.union(b))
                    .unwrap();
                let r = map.transform_rect_bbox(rect);
                let x = r.x0.floor().clamp(clip.x as f64, clip.right() as f64) as i32;
                let y = r.y0.floor().clamp(clip.y as f64, clip.bottom() as f64) as i32;
                let w = (r.x1.ceil() as i32).min(clip.right()).saturating_sub(x);
                let h = (r.y1.ceil() as i32).min(clip.bottom()).saturating_sub(y);
                if w > 0 && h > 0 {
                    out.push(bx(x, y, w, h));
                }
            }
        }
        out
    }
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.waiting.is_empty() && self.copy.is_none()
    }
}
