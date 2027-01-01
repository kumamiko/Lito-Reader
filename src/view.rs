//! Continuous page layout, in physical pixels. The stored anchor is relative
//! to the paper, not a pixel offset into a particular desktop or DPI.
use crate::history::{Position, Zoom};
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
}
fn valid_dim(n: f64) -> f64 {
    if n.is_finite() {
        n.clamp(1., 1e6)
    } else {
        600.
    }
}
impl View {
    pub fn new(dims: Vec<(f64, f64)>, area: Box2, dpi: f64, pos: Position) -> Self {
        assert!(!dims.is_empty());
        let mut v = Self {
            dims,
            pages: vec![],
            area,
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
    fn rebuild(&mut self) {
        self.pages.clear();
        self.gap = (14. * self.dpi).round() as i32;
        let extra = (24. * self.dpi) as i32;
        let aw = (self.area.w - 2 * extra).max(80) as f64;
        let ah = (self.area.h - 2 * self.gap).max(50) as f64;
        let mut y = 0i64;
        self.max_pan = 0;
        for i in 0..self.dims.len() {
            let (w, h) = self.size(i);
            let s = match self.zoom {
                Zoom::Width => aw / w,
                Zoom::Page => (aw / w).min(ah / h),
                Zoom::Percent(p) => p.clamp(10., 800.) / 75. * self.dpi,
            };
            let s = s.min(131072. / w.max(h));
            let (w, h) = (
                (w * s).round().max(1.) as i32,
                (h * s).round().max(1.) as i32,
            );
            let pad = if self.zoom == Zoom::Page || self.dims.len() == 1 {
                ((self.area.h - h) / 2).max(self.gap)
            } else {
                self.gap
            };
            if i == 0 {
                y = pad as i64
            } else {
                y += (pad - self.gap) as i64;
            }
            self.pages.push(Paper { y, w, h });
            self.max_pan = self.max_pan.max((w - self.area.w + 2 * extra) / 2);
            y += i64::from(h + pad);
        }
        self.max_y = (y - i64::from(self.area.h)).max(0);
    }
    pub fn page_at(&self, y: i64) -> usize {
        self.pages
            .partition_point(|p| p.y + i64::from(p.h) <= y)
            .min(self.pages.len() - 1)
    }
    pub fn current(&self) -> usize {
        if self.y >= self.max_y && self.max_y > 0 {
            return self.pages.len() - 1;
        }
        self.page_at(self.y + i64::from(self.gap))
    }
    fn page_pan(&self, i: usize) -> i32 {
        let max = ((self.pages[i].w - self.area.w + (48. * self.dpi) as i32) / 2).max(0);
        self.pan.clamp(-max, max)
    }
    pub fn rect(&self, i: usize) -> Box2 {
        let p = self.pages[i];
        bx(
            self.area.x + (self.area.w - p.w) / 2 - self.page_pan(i),
            (p.y - self.y).clamp(-1_000_000, 1_000_000) as i32 + self.area.y,
            p.w,
            p.h,
        )
    }
    pub fn position(&self) -> Position {
        let i = self.current();
        let p = self.pages[i];
        Position {
            page: i + 1,
            in_page: ((self.y + i64::from(self.gap) - p.y) as f64 / p.h as f64).clamp(0., 1.),
            center_x: 0.5 + self.page_pan(i) as f64 / p.w as f64,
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
        let p = self.pages[i];
        let pad = if self.zoom == Zoom::Page || self.pages.len() == 1 {
            ((self.area.h - p.h) / 2).max(self.gap)
        } else {
            self.gap
        };
        p.y - pad as i64
    }
    pub fn restore(&mut self, pos: Position) {
        let i = pos.page.saturating_sub(1).min(self.pages.len() - 1);
        let p = self.pages[i];
        let y = if pos.at_end && pos.page == self.pages.len() {
            self.max_y
        } else {
            self.top(i) + (pos.in_page.clamp(0., 1.) * p.h as f64).round() as i64
        };
        self.scroll(
            y,
            ((pos.center_x.clamp(0., 1.) - 0.5) * p.w as f64).round() as i32,
        );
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
        self.y = y.clamp(0, self.max_y);
        self.pan = x.clamp(-self.max_pan, self.max_pan)
    }
    pub fn go(&mut self, page: usize) {
        self.scroll(self.top(page.min(self.pages.len() - 1)), 0)
    }
    pub fn zoom_at(&mut self, zoom: Zoom, point: Option<(i32, i32)>) {
        let pos = self.position();
        let (x, y) = point.unwrap_or((self.area.x + self.area.w / 2, self.area.y + self.gap));
        let i = self.page_at(self.y + i64::from(y - self.area.y));
        let old = self.rect(i);
        let u = f64::from(x - old.x) / f64::from(old.w);
        let v = f64::from(y - old.y) / f64::from(old.h);
        self.zoom = zoom;
        self.rebuild();
        self.pan = 0;
        if zoom == Zoom::Page {
            self.go(pos.page - 1);
        } else if point.is_none() {
            self.restore(Position {
                at_end: false,
                ..pos
            })
        } else {
            let r = self.rect(i);
            self.scroll(
                self.pages[i].y + (v * r.h as f64).round() as i64 - i64::from(y - self.area.y),
                r.x + (u * r.w as f64).round() as i32 - x,
            );
        }
    }
    pub fn rotate(&mut self) {
        let page = self.current();
        self.rot = (self.rot + 1) % 4;
        self.rebuild();
        self.go(page)
    }
    pub fn visible(&self) -> std::ops::Range<usize> {
        self.page_at(self.y)
            ..self
                .pages
                .partition_point(|p| p.y < self.y + i64::from(self.area.h))
    }
    pub fn tiles(&self) -> Vec<Tile> {
        let mut out = vec![];
        for i in self.visible() {
            let r = self.rect(i);
            let vis = r.intersect(self.area);
            if vis.w == 0 || vis.h == 0 {
                continue;
            }
            // Small and ordinary pages only go through the interpreter once. Large
            // surfaces are split into bands/tiles before any pixels are allocated.
            let (tw, th) = if i64::from(r.w) * i64::from(r.h) <= 2_200_000 && r.w.max(r.h) <= 4096 {
                (r.w, r.h)
            } else if r.w <= 1760 {
                (r.w, 960)
            } else {
                (1024, 960)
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
