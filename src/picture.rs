//! A temporary full-window view of the original EPUB image. Pan and zoom stay
//! separate from the book's font size, current page and reading history.
use crate::{
    app::{Action, App},
    draw::{Align::*, Layout, PaintUi},
    view::{Box2, bx},
};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

pub struct Picture {
    pub id: u64,
    pub image: Option<Pixmap>,
    scale: Option<f64>,
    offset: (i32, i32),
}
pub fn area(a: &App) -> Box2 {
    let pad = a.d(12);
    bx(
        pad,
        a.toolbar_height() + pad,
        (a.w - 2 * pad).max(1),
        (a.h - 2 * pad - a.toolbar_height() - a.d(30)).max(1),
    )
}
impl Picture {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            image: None,
            scale: None,
            offset: (0, 0),
        }
    }
    pub fn reset(&mut self, actual: bool) {
        self.scale = actual.then_some(1.);
        self.offset = (0, 0);
    }
    fn fit(&self, a: Box2) -> f64 {
        self.image.as_ref().map_or(1., |p| {
            (a.w as f64 / p.width() as f64).min(a.h as f64 / p.height() as f64)
        })
    }
    fn factor(&self, a: Box2) -> f64 {
        self.scale.unwrap_or_else(|| self.fit(a))
    }
    pub fn rect(&self, a: Box2) -> Box2 {
        let Some(p) = &self.image else {
            return Box2::default();
        };
        let k = self.factor(a);
        let w = (k * p.width() as f64).round().max(1.) as i32;
        let h = (k * p.height() as f64).round().max(1.) as i32;
        let pos = |n: i32, m: i32, offset: i32| {
            if n >= m {
                (n - m) / 2
            } else {
                ((n - m) / 2 + offset).clamp(n - m, 0)
            }
        };
        bx(
            a.x + pos(a.w, w, self.offset.0),
            a.y + pos(a.h, h, self.offset.1),
            w,
            h,
        )
    }
    pub fn pan(&mut self, a: Box2, dx: i32, dy: i32) {
        let old = self.rect(a);
        let offset = |pos: i32, span: i32| pos.clamp(-span.max(0), 0) + span.max(0) / 2;
        self.offset = (
            offset(old.x - a.x + dx, old.w - a.w),
            offset(old.y - a.y + dy, old.h - a.h),
        );
    }
    pub fn zoom(&mut self, a: Box2, multiplier: f64, center: Option<(i32, i32)>) {
        if self.image.is_none() {
            return;
        }
        let old = self.rect(a);
        let fit = self.fit(a);
        let new = (self.factor(a) * multiplier).clamp((fit / 8.).min(0.125), 8f64.max(fit * 4.));
        let (px, py) = center
            .filter(|&(x, y)| old.contains(x, y))
            .unwrap_or((a.x + a.w / 2, a.y + a.h / 2));
        self.scale = Some(new);
        self.offset = (0, 0);
        let r = self.rect(a);
        let x = px - ((px - old.x) as f64 * r.w as f64 / old.w as f64).round() as i32;
        let y = py - ((py - old.y) as f64 * r.h as f64 / old.h as f64).round() as i32;
        self.pan(a, x - r.x, y - r.y);
    }
}

pub fn render(a: &App, viewer: &Picture, buf: &mut [u8]) -> Layout {
    use Action::*;
    let mut p = PaintUi::new(a, buf);
    let c = p.palette;
    let d = |n| a.d(n);
    let bounds = area(a);
    let frame = bx(0, 0, a.w, a.h);
    p.rect(frame, c.paper);
    p.zone(frame, PictureBackdrop);
    let h = a.toolbar_height();
    let footer = bx(0, a.h - d(30), a.w, d(30));
    let side = d(28);
    let y = (h - side) / 2;
    if let Some(image) = &viewer.image {
        let r = viewer.rect(bounds);
        let visible = r.intersect(frame);
        p.rect(visible, if a.dark { 0x2b3038 } else { 0xffffff });
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        p.pix.draw_pixmap(
            0,
            0,
            image.as_ref(),
            &paint,
            Transform::from_scale(
                r.w as f32 / image.width() as f32,
                r.h as f32 / image.height() as f32,
            )
            .post_translate(r.x as f32, r.y as f32),
            Option::None,
        );
        p.zone(visible, PictureArea);
    } else {
        p.text(bounds, "正在打开插图…", 14, false, c.sub, Center);
    }
    let bar = bx(0, 0, a.w, h);
    p.rect(bar, c.surface);
    p.rect(footer, c.surface);
    p.zone(bar, None);
    p.zone(footer, None);
    p.rect(bx(0, h - 1, a.w, 1), c.line);
    p.rect(bx(0, footer.y, a.w, 1), c.line);
    p.text(bx(d(15), 0, d(120), h), "插图预览", 13, true, c.fg, Left);
    let right = a.w / 2 + d(34);
    p.button(bx(right - d(68) - side, y, side, side), Minus, false);
    let actual = bx(right - d(68), y, d(68), side);
    if a.hover == Actual {
        p.rounded(actual, 6, c.hover);
    }
    p.text(
        actual,
        format!("{:.0}%", viewer.factor(bounds) * 100.),
        12,
        true,
        c.fg,
        Center,
    );
    p.zone(actual, Actual);
    p.button(bx(right, y, side, side), Plus, false);
    p.button(
        bx(right + side + d(6), y, side, side),
        FitPage,
        viewer.scale.is_none(),
    );
    p.button(bx(a.w - side - d(8), y, side, side), Cancel, false);
    p.text(
        footer,
        "滚轮缩放　·　拖动查看　·　Esc 关闭",
        12,
        false,
        c.sub,
        Center,
    );
    p.layout
}
