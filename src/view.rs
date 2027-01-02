//! Continuous page layout, in physical pixels. The stored anchor is relative
//! to the paper, not a pixel offset into a particular desktop or DPI.
use crate::history::{Position, ReadingLayout, Zoom};
pub fn gutter(dpi: f64) -> i32 {
    (12. * dpi).round() as i32
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Box2 {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
pub const fn bx(x: i32, y: i32, w: i32, h: i32) -> Box2 {
    Box2 { x, y, w, h }
}
impl Box2 {
    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn intersect(self, b: Self) -> Self {
        let x = self.x.max(b.x);
        let y = self.y.max(b.y);
        bx(
            x,
            y,
            (self.right().min(b.right()) - x).max(0),
            (self.bottom().min(b.bottom()) - y).max(0),
        )
    }
    pub fn grow(self, d: i32) -> Self {
        bx(self.x - d, self.y - d, self.w + 2 * d, self.h + 2 * d)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tile {
    pub page: usize,
    pub pw: i32,
    pub ph: i32,
    pub rot: u8,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Tile {
    // Map both edges using the same rounding rule. Neighbouring tiles meet
    // exactly even at fractional zoom and with a clipped first or last tile.
    pub fn projected(self, r: Box2) -> Box2 {
        let edge = |v: i32, size: i32, full: i32| {
            ((v as i64 * size as i64 + full as i64 / 2) / full as i64) as i32
        };
        let x = edge(self.x, r.w, self.pw);
        let y = edge(self.y, r.h, self.ph);
        bx(
            r.x + x,
            r.y + y,
            edge(self.x + self.w, r.w, self.pw) - x,
            edge(self.y + self.h, r.h, self.ph) - y,
        )
    }

    pub fn bytes(self) -> usize {
        self.w as usize * self.h as usize * 4
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Paper {
    pub y: i64,
    pub w: i32,
    pub h: i32,
}
#[derive(Clone, Copy)]
pub enum ZoomAnchor {
    Position(Position),
    Point {
        page: usize,
        x: i32,
        y: i32,
        u: f64,
        v: f64,
    },
}

pub struct View {
    pub dims: Vec<(f64, f64)>,
    pub pages: Vec<Paper>,
    pub area: Box2,
    pub y: i64,
    pub max_y: i64,
    pub pan: i32,
    max_pan: i32,
    pub zoom: Zoom,
    pub rot: u8,
    pub dpi: f64,
    gap: i32,
    pub layout: ReadingLayout,
    // A document has only two possible sets of displayed aspect ratios.
    wide_limits: [Option<f64>; 2],
    focus: Option<usize>,
    anchor: Option<f64>,
}
fn valid_dim(n: f64) -> f64 {
    if n.is_finite() {
        n.clamp(1., 1e6)
    } else {
        600.
    }
}
impl View {
    #[cfg(test)]
    pub fn new(dims: Vec<(f64, f64)>, area: Box2, dpi: f64, pos: Position) -> Self {
        Self::with_layout(dims, area, dpi, pos, ReadingLayout::default())
    }
    pub fn with_layout(
        dims: Vec<(f64, f64)>,
        area: Box2,
        dpi: f64,
        pos: Position,
        layout: ReadingLayout,
    ) -> Self {
        assert!(!dims.is_empty());
        let mut v = Self {
            dims,
            pages: Vec::new(),
            area,
            layout,
            wide_limits: [None; 2],
            focus: None,
            anchor: None,
            y: 0,
            max_y: 0,
            pan: 0,
            max_pan: 0,
            zoom: pos.zoom,
            rot: pos.rotation % 4,
            dpi,
            gap: 0,
        };
        v.rebuild();
        v.restore(pos);
        v
    }
    fn size(&self, i: usize) -> (f64, f64) {
        let (w, h) = self.dims[i];
        if self.rot % 2 == 0 {
            (valid_dim(w), valid_dim(h))
        } else {
            (valid_dim(h), valid_dim(w))
        }
    }
    pub fn percent(&self) -> f64 {
        let i = self.current();
        self.pages[i].w as f64 / self.size(i).0 / self.dpi * 75.
    }
    pub fn set_layout(&mut self, layout: ReadingLayout) {
        if self.layout == layout {
            return;
        }
        let old = self.position();
        let regroup = self.layout.paired != layout.paired
            || (layout.paired
                && (self.layout.cover != layout.cover
                    || self.layout.wide_alone != layout.wide_alone));
        let flip = self.rtl() != (layout.paired && layout.rtl);
        let i = old.page - 1;
        let x = self.rect(i).x;
        self.layout = layout;
        if regroup {
            self.rebuild();
            self.restore(Position {
                at_end: false,
                center_x: 0.5,
                anchored: old.in_page > 0.,
                ..old
            });
            self.reveal_x(i);
        } else if flip && self.row_size(i).0 > self.area.w {
            // Keep the same point on a magnified page when swapping sides.
            self.pan = (self.page_pan(i) + self.rect(i).x - x).clamp(-self.max_pan, self.max_pan);
        }
    }
    pub fn rtl(&self) -> bool {
        self.layout.paired && self.layout.rtl
    }
    // Each row starts strictly below the preceding one. Only partners share
    // a top coordinate, so the page geometry doubles as our spread index.
    pub fn spread(&self, i: usize) -> std::ops::Range<usize> {
        if self.layout.paired {
            let y = self.pages[i].y;
            if i > 0 && self.pages[i - 1].y == y {
                return i - 1..i + 1;
            }
            if self.pages.get(i + 1).is_some_and(|p| p.y == y) {
                return i..i + 2;
            }
        }
        i..i + 1
    }
    fn row_size(&self, i: usize) -> (i32, i32) {
        let row = self.spread(i);
        let p = self.pages[row.start];
        if row.len() == 1 {
            return (p.w, p.h);
        }
        let q = self.pages[row.start + 1];
        (p.w + q.w + gutter(self.dpi), p.h.max(q.h))
    }
    fn padding(&self, h: i32) -> i32 {
        if self.layout.paired || self.zoom == Zoom::Page || self.dims.len() == 1 {
            ((self.area.h - h) / 2).max(self.gap)
        } else {
            self.gap
        }
    }
    fn relative_wide_limit(&mut self) -> f64 {
        let axis = usize::from(self.rot % 2);
        if let Some(limit) = self.wide_limits[axis] {
            return limit;
        }
        // Two narrow pages scanned together can still be taller than wide.
        // Compare widths at equal height. The lower quartile tolerates a few
        // unusually narrow inserts and books with alternating page formats.
        let mut ratios: Vec<_> = (0..self.dims.len())
            .map(|i| self.size(i))
            .filter(|&(w, h)| w <= h)
            .map(|(w, h)| w / h)
            .collect();
        let q = ratios.len() / 4;
        let limit = if ratios.len() < 2 {
            f64::INFINITY
        } else {
            let (_, narrow, _) = ratios.select_nth_unstable_by(q, f64::total_cmp);
            *narrow * 1.5
        };
        self.wide_limits[axis] = Some(limit);
        limit
    }
    fn rebuild(&mut self) {
        self.pages.clear();
        self.focus = None;
        self.anchor = None;
        self.gap = (14. * self.dpi).round() as i32;
        let extra = (24. * self.dpi) as i32;
        let width = (self.area.w - 2 * extra).max(80);
        let ah = (self.area.h - 2 * self.gap).max(50) as f64;
        let mut y = 0i64;
        self.max_pan = 0;
        // Hayro includes the visible crop and intrinsic rotation. size() adds
        // the reader's rotation. No screen dimensions enter the decision.
        let separate = self.layout.paired && self.layout.wide_alone;
        let limit = separate.then(|| self.relative_wide_limit());
        let is_wide = |w: f64, h: f64| limit.is_some_and(|r| w > h || w / h >= r);
        let mut i = 0;
        while i < self.dims.len() {
            let (w, h) = self.size(i);
            let wide = is_wide(w, h);
            let partner = (self.layout.paired
                && !wide
                && !(self.layout.cover && i == 0)
                && i + 1 < self.dims.len())
            .then(|| self.size(i + 1))
            .filter(|&(w, h)| !is_wide(w, h));
            let (w2, h2) = partner.unwrap_or_default();
            // A wide page can use both slots and the gutter.
            // Other lone pages retain the width of a normal portrait slot.
            let aw = if self.layout.paired && !wide {
                let available = (width - gutter(self.dpi)).max(2);
                if partner.is_none() {
                    available / 2
                } else {
                    available
                }
            } else {
                width
            } as f64;
            let s = match self.zoom {
                Zoom::Width => aw / (w + w2),
                Zoom::Page => (aw / (w + w2)).min(ah / h.max(h2)),
                Zoom::Percent(p) => p.clamp(10., 800.) / 75. * self.dpi,
            }
            .min(131072. / w.max(w2).max(h).max(h2));
            let dim = |n: f64| (n * s).round().max(1.) as i32;
            let height = dim(h.max(h2));
            let pad = self.padding(height);
            if i == 0 {
                y = i64::from(pad)
            } else {
                y += i64::from(pad - self.gap);
            }
            self.pages.push(Paper {
                y,
                w: dim(w),
                h: dim(h),
            });
            if partner.is_some() {
                self.pages.push(Paper {
                    y,
                    w: dim(w2),
                    h: dim(h2),
                });
            }
            let span = self.row_size(i).0;
            self.max_pan = self.max_pan.max((span - self.area.w + 2 * extra) / 2);
            y += i64::from(height + pad);
            i += 1 + usize::from(partner.is_some());
        }
        self.max_y = (y - i64::from(self.area.h)).max(0);
    }
    // Only the tops are ordered for mixed page sizes. In a gap, return the
    // following row just as in single-page mode.
    pub fn page_at(&self, y: i64) -> usize {
        if !self.layout.paired {
            return self
                .pages
                .partition_point(|p| p.y + i64::from(p.h) <= y)
                .min(self.pages.len() - 1);
        }
        let i = self.pages.partition_point(|p| p.y <= y).saturating_sub(1);
        let row = self.spread(i);
        if row.end < self.pages.len() && self.pages[i].y + i64::from(self.row_size(i).1) <= y {
            row.end
        } else {
            row.start
        }
    }
    pub fn current(&self) -> usize {
        if let Some(i) = self.focus {
            return i;
        }
        if self.y >= self.max_y && self.max_y > 0 {
            return self.spread(self.pages.len() - 1).start;
        }
        self.page_at(self.y + i64::from(self.gap))
    }
    pub fn page_label(&self) -> String {
        let row = self.spread(self.current());
        if row.len() == 2 {
            format!("{}–{}", row.start + 1, row.end)
        } else {
            (row.start + 1).to_string()
        }
    }
    fn page_pan(&self, i: usize) -> i32 {
        let max = ((self.row_size(i).0 - self.area.w + (48. * self.dpi) as i32) / 2).max(0);
        self.pan.clamp(-max, max)
    }
    pub fn rect(&self, i: usize) -> Box2 {
        let p = self.pages[i];
        let row = self.spread(i);
        let width = self.row_size(i).0;
        let right = row.len() == 2 && (i != row.start) != self.rtl();
        bx(
            self.area.x + (self.area.w - width) / 2 - self.page_pan(i)
                + if right { width - p.w } else { 0 },
            (p.y - self.y).clamp(-1_000_000, 1_000_000) as i32 + self.area.y,
            p.w,
            p.h,
        )
    }
    pub fn hit_page(&self, x: i32, y: i32) -> Option<usize> {
        if !self.area.contains(x, y) {
            return None;
        }
        let i = self.page_at(self.y + i64::from(y - self.area.y));
        self.spread(i).find(|&j| self.rect(j).contains(x, y))
    }
    pub fn nearest_page(&self, x: i32, y: i32) -> usize {
        let i = self.page_at(self.y + i64::from(y - self.area.y));
        self.spread(i)
            .min_by_key(|&j| {
                let r = self.rect(j);
                (x - x.clamp(r.x, r.right())).abs()
            })
            .unwrap()
    }
    pub fn focus_page(&mut self, i: usize) {
        if i != self.current() {
            self.anchor = None;
        }
        self.focus = Some(i.min(self.pages.len() - 1))
    }
    pub fn focus_at(&mut self, x: i32, y: i32) {
        if self.layout.paired
            && let Some(i) = self.hit_page(x, y)
        {
            self.focus_page(i);
        }
    }
    pub fn position(&self) -> Position {
        let i = self.current();
        let (w, h) = self.row_size(i);
        Position {
            page: i + 1,
            in_page: self
                .anchor
                .unwrap_or_else(|| ((self.y - self.top(i)) as f64 / h as f64).clamp(0., 1.)),
            anchored: self.anchor.is_some(),
            center_x: 0.5 + self.page_pan(i) as f64 / w as f64,
            zoom: self.zoom,
            rotation: self.rot,
            at_end: self.y >= self.max_y && self.max_y > 0,
        }
    }
    pub fn progress(&self) -> f64 {
        let s = self.position();
        if s.at_end || self.max_y == 0 {
            return 100.;
        }
        (100. * (s.page as f64 - 1. + s.in_page) / self.pages.len() as f64).clamp(0., 99.9)
    }
    fn top(&self, i: usize) -> i64 {
        self.pages[i].y - i64::from(self.padding(self.row_size(i).1))
    }
    // The normal history position is relative to the entire spread. A
    // bookmark must also work if that spread is split or mirrored later.
    fn spread_geometry(&self, i: usize) -> (f64, f64, f64) {
        let (w, h) = self.row_size(i);
        let p = self.pages[i];
        let left = if (i != self.spread(i).start) != self.rtl() {
            w - p.w
        } else {
            0
        };
        (
            left as f64 / w as f64,
            p.w as f64 / w as f64,
            p.h as f64 / h as f64,
        )
    }
    pub fn page_position(&self) -> Position {
        let mut pos = self.position();
        let i = pos.page - 1;
        if self.spread(i).len() == 2 {
            let (x, w, h) = self.spread_geometry(i);
            pos.center_x = if self.row_size(i).0 <= self.area.w {
                0.5
            } else {
                (pos.center_x - x) / w
            };
            pos.in_page /= h;
        }
        pos
    }
    pub fn resume(&mut self, mut pos: Position) {
        // Bookmarks and return points retain zoom and orientation. Keep
        // current single/spread preferences and the current window geometry.
        if let Zoom::Percent(p) = pos.zoom {
            pos.zoom = Zoom::Percent(p.clamp(10., 800.));
        }
        if self.zoom != pos.zoom || self.rot != pos.rotation % 4 {
            self.zoom = pos.zoom;
            self.rot = pos.rotation % 4;
            self.rebuild();
        }
        let i = pos.page.saturating_sub(1).min(self.pages.len() - 1);
        if self.spread(i).len() == 2 {
            let (x, w, h) = self.spread_geometry(i);
            pos.center_x = x + pos.center_x * w;
            pos.in_page *= h;
        }
        if pos.in_page > 0. && !pos.at_end {
            pos.anchored = true;
        }
        self.restore(pos);
    }
    pub fn restore(&mut self, pos: Position) {
        let i = pos.page.saturating_sub(1).min(self.pages.len() - 1);
        let (w, h) = self.row_size(i);
        let anchor = pos.anchored && h + 2 * self.gap <= self.area.h;
        let y = if anchor {
            self.top(i)
        } else if pos.at_end && !pos.anchored && self.spread(i).end == self.pages.len() {
            self.max_y
        } else {
            self.top(i) + (pos.in_page.clamp(0., 1.) * h as f64).round() as i64
        };
        self.scroll(
            y,
            ((pos.center_x.clamp(0., 1.) - 0.5) * w as f64).round() as i32,
        );
        self.focus = Some(i);
        self.anchor = anchor.then_some(pos.in_page.clamp(0., 1.));
        if self.rect(i).intersect(self.area).w == 0 {
            self.reveal_x(i);
        }
    }
    pub fn resize(&mut self, area: Box2, dpi: f64) {
        if area != self.area || self.dpi != dpi {
            let pos = self.position();
            self.area = area;
            self.dpi = dpi;
            self.rebuild();
            self.restore(pos);
        }
    }
    pub fn scroll(&mut self, y: i64, x: i32) {
        let next = y.clamp(0, self.max_y);
        if self.y != next {
            self.anchor = None;
            self.focus = self
                .focus
                .filter(|&i| self.spread(i).start == self.page_at(next + i64::from(self.gap)));
        }
        self.y = next;
        self.pan = x.clamp(-self.max_pan, self.max_pan);
        if self.layout.paired {
            let i = self.current();
            if self.rect(i).intersect(self.area).w == 0 {
                self.anchor = None;
                self.focus = self
                    .spread(i)
                    .find(|&j| self.rect(j).intersect(self.area).w > 0);
            }
        }
    }
    pub fn go(&mut self, page: usize) {
        self.anchor = None;
        let i = page.min(self.pages.len() - 1);
        self.scroll(self.top(i), 0);
        self.focus = Some(i);
        self.reveal_x(i);
    }
    fn reveal_x(&mut self, i: usize) {
        if self.spread(i).len() == 2 && self.row_size(i).0 > self.area.w {
            let r = self.rect(i);
            let x = r.x + r.w / 2 - self.area.x - self.area.w / 2;
            self.pan = (self.pan + x).clamp(-self.max_pan, self.max_pan);
        }
    }
    pub fn turn(&mut self, steps: i32) {
        let mut row = self.spread(self.current());
        let start = row.start;
        for _ in 0..steps.unsigned_abs() {
            row = if steps < 0 && row.start > 0 {
                self.spread(row.start - 1)
            } else if steps > 0 && row.end < self.pages.len() {
                self.spread(row.end)
            } else {
                break;
            };
        }
        if row.start != start {
            self.go(row.start);
        }
    }
    pub fn seek(&mut self, fraction: f64) {
        let f = fraction.clamp(0., 1.);
        if f >= 1. {
            self.go(self.pages.len() - 1);
            self.scroll(self.max_y, self.pan);
        } else {
            let p = f * self.pages.len() as f64;
            let i = p as usize;
            self.go(i);
            if self.zoom != Zoom::Page {
                self.scroll(
                    self.y + (self.row_size(i).1 as f64 * p.fract()) as i64,
                    self.pan,
                )
            }
        }
    }
    pub fn zoom_anchor(&self, point: Option<(i32, i32)>) -> ZoomAnchor {
        let Some((x, y)) = point else {
            return ZoomAnchor::Position(self.position());
        };
        let page = self.nearest_page(x, y);
        let old = self.rect(page);
        ZoomAnchor::Point {
            page,
            x,
            y,
            u: f64::from(x - old.x) / f64::from(old.w),
            v: f64::from(y - old.y) / f64::from(old.h),
        }
    }

    pub fn zoom_at(&mut self, zoom: Zoom, point: Option<(i32, i32)>) {
        self.zoom_from(zoom, self.zoom_anchor(point));
    }

    pub fn zoom_from(&mut self, zoom: Zoom, anchor: ZoomAnchor) {
        let current = self.current();
        self.zoom = zoom;
        self.rebuild();
        self.pan = 0;
        match anchor {
            _ if zoom == Zoom::Page => self.go(current),
            ZoomAnchor::Position(pos) => self.restore(Position {
                at_end: false,
                ..pos
            }),
            ZoomAnchor::Point { page, x, y, u, v } => {
                let r = self.rect(page);
                self.scroll(
                    self.pages[page].y + (v * r.h as f64).round() as i64
                        - i64::from(y - self.area.y),
                    r.x + (u * r.w as f64).round() as i32 - x,
                );
                if self.layout.paired && self.rect(page).intersect(self.area).h > 0 {
                    self.focus = Some(page);
                }
            }
        }
    }
    pub fn horizontal_limit(&self) -> i32 {
        ((self.row_size(self.current()).0 - self.area.w + (48. * self.dpi) as i32) / 2).max(0)
    }
    pub fn rotate(&mut self) {
        let page = self.current();
        self.rot = (self.rot + 1) % 4;
        self.rebuild();
        self.go(page);
    }
    pub fn visible(&self) -> std::ops::Range<usize> {
        self.page_at(self.y)
            ..self
                .pages
                .partition_point(|p| p.y < self.y + i64::from(self.area.h))
    }
    pub fn tiles(&self) -> Vec<Tile> {
        self.tiles_in(self.area)
    }
    // Restrict read-ahead to the strip just beyond the leading edge.
    pub fn ahead(&self, dx: i32, dy: i64) -> Vec<Tile> {
        let a = self.area;
        let reach = (320. * self.dpi) as i32;
        let strip = if dy.abs() >= i64::from(dx).abs() {
            let h = reach.min(a.h / 2);
            bx(a.x, if dy < 0 { a.y - h } else { a.bottom() }, a.w, h)
        } else {
            let w = reach.min(a.w / 2);
            bx(if dx < 0 { a.x - w } else { a.right() }, a.y, w, a.h)
        };
        self.tiles_in(strip)
    }
    fn tiles_in(&self, area: Box2) -> Vec<Tile> {
        let mut out = vec![];
        let y = self.y + i64::from(area.y - self.area.y);
        let end = self.pages.partition_point(|p| p.y < y + i64::from(area.h));
        for i in self.page_at(y)..end {
            let r = self.rect(i);
            let vis = r.intersect(area);
            if vis.w == 0 || vis.h == 0 {
                continue;
            }
            // Small and ordinary pages only go through the interpreter once. Large
            // surfaces are split into bands/tiles before any pixels are allocated.
            let (tw, th) = if i64::from(r.w) * i64::from(r.h) <= 2_200_000 && r.w.max(r.h) <= 4096 {
                (r.w, r.h)
            } else if r.w <= 1760 {
                (r.w, 960)
            } else if r.w <= 2048 {
                // A full-width HD strip visits the PDF interpreter once.
                // Two strips cover a typical 1080p viewport in at most 10 MiB.
                (r.w, 640)
            } else {
                // Three rows cover 4K height plus a short scroll even when
                // the visible pixels already exhaust the read-ahead budget.
                (1024, 864)
            };
            let mut y = (vis.y - r.y) / th * th;
            while y < vis.bottom() - r.y {
                let mut x = (vis.x - r.x) / tw * tw;
                while x < vis.right() - r.x {
                    out.push(Tile {
                        page: i,
                        pw: r.w,
                        ph: r.h,
                        rot: self.rot,
                        x,
                        y,
                        w: tw.min(r.w - x),
                        h: th.min(r.h - y),
                    });
                    x += tw;
                }
                y += th;
            }
        }
        out
    }
}
