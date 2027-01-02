//! Small vector controls. PDF pixels and UI share one top-down DIB. The host
//! draws labels using the installed UI font including native CJK fallback.
use crate::{
    app::{Action, App},
    view::{Box2, bx},
};
use hayro::kurbo::{BezPath, PathEl};
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke,
    Transform,
};
#[derive(Copy, Clone)]
pub struct Palette {
    pub bg: u32,
    pub surface: u32,
    pub paper: u32,
    pub fg: u32,
    pub sub: u32,
    pub line: u32,
    pub accent: u32,
    pub soft: u32,
    pub hover: u32,
    pub warn: u32,
    pub hero: u32,
    pub rail: u32,
}
pub const PRIMARY: u32 = 0x245db8;
pub fn colors(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: 0x171b22,
            surface: 0x202630,
            paper: 0x131618,
            fg: 0xf2f6fc,
            sub: 0xb5c2d5,
            line: 0x353f50,
            accent: 0x9ec6ff,
            soft: 0x2c4870,
            hover: 0x2b3647,
            warn: 0xff9689,
            hero: 0x243955,
            rail: 0x536078,
        }
    } else {
        Palette {
            bg: 0xf6f8fc,
            surface: 0xffffff,
            paper: 0xe8ecee,
            fg: 0x192b44,
            sub: 0x596b83,
            line: 0xdfe6f0,
            accent: 0x2354a0,
            soft: 0xdae8ff,
            hover: 0xe9eff8,
            warn: 0xb64239,
            hero: 0xe7f0ff,
            rail: 0xb5c1d1,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}
pub struct Label {
    pub rect: Box2,
    pub text: String,
    pub size: i32,
    pub bold: bool,
    pub color: u32,
    pub align: Align,
}
#[derive(Default)]
pub struct Layout {
    pub labels: Vec<Label>,
    pub zones: Vec<(Box2, Action)>,
    pub edit: Box2,
}
impl Layout {
    pub fn at(&self, x: i32, y: i32) -> Action {
        self.zones
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|a| a.1)
            .unwrap_or_default()
    }
    pub fn rect(&self, a: Action) -> Box2 {
        self.zones
            .iter()
            .find(|(_, v)| *v == a)
            .map(|k| k.0)
            .unwrap_or_default()
    }
    pub fn clear_band(&mut self, b: Box2) {
        self.labels.retain(|l| l.rect.intersect(b).h == 0);
        self.zones
            .retain(|(r, _)| r.intersect(b).h == 0 || r.h > b.h * 2);
    }
}
pub struct PaintUi<'a> {
    pub a: &'a App,
    pub palette: Palette,
    pub layout: Layout,
    pub pix: PixmapMut<'a>,
}
struct Icon {
    path: &'static str,
    color: u32,
    size: i32,
    image: tiny_skia::Pixmap,
}
thread_local! {
    // Reuse the antialiased glyphs while scrolling. Include physical size
    // and ink so DPI and theme changes never stretch or recolor an old icon.
    static ICONS: std::cell::RefCell<Vec<Icon>> = const { std::cell::RefCell::new(Vec::new()) };
}
fn color(c: u32, alpha: u8) -> Color {
    Color::from_rgba8(c as u8, (c >> 8) as u8, (c >> 16) as u8, alpha)
}
fn ink(c: u32, alpha: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(c, alpha));
    p
}
impl<'a> PaintUi<'a> {
    pub fn new(a: &'a App, buf: &'a mut [u8]) -> Self {
        Self {
            a,
            palette: colors(a.dark),
            layout: Layout::default(),
            pix: PixmapMut::from_bytes(buf, a.w as u32, a.h as u32).unwrap(),
        }
    }
    pub fn d(&self, n: i32) -> i32 {
        self.a.d(n)
    }
    pub fn text(
        &mut self,
        r: Box2,
        s: impl Into<String>,
        size: i32,
        bold: bool,
        c: u32,
        align: Align,
    ) {
        if r.w > 1 && r.h > 1 {
            self.layout.labels.push(Label {
                rect: r,
                text: s.into(),
                size: self.d(size),
                bold,
                color: c,
                align,
            })
        }
    }
    pub fn zone(&mut self, r: Box2, a: Action) {
        self.layout.zones.push((r, a))
    }
    // Sample the cached page directly into the visible rectangle while the
    // worker rasterizes the new zoom. Both buffers are opaque BGRA.
    pub fn preview(&mut self, page: Box2, viewport: Box2, image: &crate::raster::Raster) {
        let viewport = viewport.intersect(bx(0, 0, self.a.w, self.a.h));
        crate::preview::blit(
            self.pix.data_mut(),
            self.a.w as usize,
            page,
            viewport,
            image,
        );
    }
    pub fn rect(&mut self, r: Box2, c: u32) {
        let r = r.intersect(bx(0, 0, self.a.w, self.a.h));
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let stride = self.a.w as usize;
        let pixels = self.pix.pixels_mut();
        let ink = color(c, 255).premultiply().to_color_u8();
        let offset = r.y as usize * stride;
        let rows = &mut pixels[offset..offset + r.h as usize * stride];
        if r.w as usize == stride {
            rows.fill(ink);
        } else {
            for row in rows.chunks_exact_mut(stride) {
                row[r.x as usize..r.right() as usize].fill(ink);
            }
        }
    }
    // The page itself is opaque. Only blend the narrow rim outside the paper.
    pub fn shadow(&mut self, r: Box2, area: Box2, width: i32, alpha: u8) {
        let outer = r.grow(width);
        for edge in [
            bx(outer.x, outer.y, outer.w, width),
            bx(outer.x, r.bottom(), outer.w, width),
            bx(outer.x, r.y, width, r.h),
            bx(r.right(), r.y, width, r.h),
        ] {
            self.wash(edge.intersect(area), 0x152324, alpha)
        }
    }
    pub fn wash(&mut self, r: Box2, c: u32, alpha: u8) {
        if let Some(rect) =
            tiny_skia::Rect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
        {
            let mut p = ink(c, alpha);
            p.anti_alias = false;
            self.pix.fill_rect(rect, &p, Transform::identity(), None);
        }
    }
    pub fn rounded(&mut self, rect: Box2, radius: i32, c: u32) {
        if rect.w < 1 || rect.h < 1 {
            return;
        }
        let (x, y, x2, y2) = (
            rect.x as f32,
            rect.y as f32,
            rect.right() as f32,
            rect.bottom() as f32,
        );
        let r = (self.d(radius) as f32)
            .min((x2 - x) * 0.5)
            .min((y2 - y) * 0.5);
        let k = r * 0.448;
        let mut b = PathBuilder::new();
        b.move_to(x + r, y);
        b.line_to(x2 - r, y);
        b.cubic_to(x2 - k, y, x2, y + k, x2, y + r);
        b.line_to(x2, y2 - r);
        b.cubic_to(x2, y2 - k, x2 - k, y2, x2 - r, y2);
        b.line_to(x + r, y2);
        b.cubic_to(x + k, y2, x, y2 - k, x, y2 - r);
        b.line_to(x, y + r);
        b.cubic_to(x, y + k, x + k, y, x + r, y);
        b.close();
        if let Some(p) = b.finish() {
            self.pix.fill_path(
                &p,
                &ink(c, 255),
                FillRule::Winding,
                Transform::identity(),
                None,
            )
        }
    }
    pub fn vector(&mut self, svg: &str, r: Box2, unit: f32, c: u32, stroke: f32) {
        Self::paint_vector(&mut self.pix, svg, r, unit, c, stroke);
    }
    fn paint_vector(pix: &mut PixmapMut<'_>, svg: &str, r: Box2, unit: f32, c: u32, stroke: f32) {
        let Ok(v) = BezPath::from_svg(svg) else {
            return;
        };
        let mut p = PathBuilder::new();
        for el in v.elements() {
            match el {
                PathEl::MoveTo(a) => p.move_to(a.x as f32, a.y as f32),
                PathEl::LineTo(a) => p.line_to(a.x as f32, a.y as f32),
                PathEl::QuadTo(a, b) => p.quad_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32),
                PathEl::CurveTo(a, b, d) => p.cubic_to(
                    a.x as f32, a.y as f32, b.x as f32, b.y as f32, d.x as f32, d.y as f32,
                ),
                PathEl::ClosePath => p.close(),
            }
        }
        let Some(p) = p.finish() else { return };
        let t = Transform::from_row(
            r.w as f32 / unit,
            0.,
            0.,
            r.h as f32 / unit,
            r.x as f32,
            r.y as f32,
        );
        if stroke > 0. {
            pix.stroke_path(
                &p,
                &ink(c, 255),
                &Stroke {
                    width: stroke,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                t,
                None,
            )
        } else {
            pix.fill_path(&p, &ink(c, 255), FillRule::Winding, t, None)
        }
    }
    pub fn logo(&mut self, r: Box2) {
        static LOGO: std::sync::OnceLock<tiny_skia::Pixmap> = std::sync::OnceLock::new();
        let image = LOGO.get_or_init(|| {
            crate::epub::decode_image(include_bytes!("../assets/logo.png")).expect("embedded icon")
        });
        let scale = r.w as f32 / image.width() as f32;
        let paint = tiny_skia::PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..Default::default()
        };
        self.pix.draw_pixmap(
            0,
            0,
            image.as_ref(),
            &paint,
            Transform::from_scale(scale, scale).post_translate(r.x as f32, r.y as f32),
            None,
        );
    }
    pub fn landscape(&mut self, r: Box2) {
        // Pocket-book cover, with a valley, a winding river and a ribbon.
        for (path, col) in [
            ("M17 11 L83 4 L92 85 L25 92 Z", 0xa2bce6),
            ("M19 13 L81 7 L89 83 L26 89 Z", 0xfbfdf7),
            (
                "M10 12 Q10 8 15 8 H79 Q83 8 83 12 V89 Q83 93 79 93 H15 Q10 93 10 89 Z",
                0x1b478b,
            ),
            ("M15 8 H79 Q83 8 83 12 V89 Q83 93 79 93 H15 Z", 0x336cc2),
            ("M22 85 V44 C22 5 76 5 76 44 V85 Z", 0xffedcc),
            ("M49 35 C49 46 66 46 66 35 C66 24 49 24 49 35 Z", 0xf28e51),
            ("M22 57 L38 38 L52 51 L64 43 L76 53 V85 H22 Z", 0xa8caee),
            ("M22 48 L32 52 L49 65 L76 47 V85 H22 Z", 0x588ad1),
            ("M22 62 Q42 77 76 60 V85 H22 Z", 0x1e4c92),
            (
                "M22 62 C48 66 63 67 51 71 C42 75 51 76 66 85 H44 C27 74 65 71 42 67 Z",
                0xf9eac3,
            ),
            ("M26 5 H35 V37 L30 32 L26 37 Z", 0xf9aa63),
            ("M12 11 H14 V89 H12 Z", 0x508cde),
        ] {
            self.vector(path, r, 100., col, 0.)
        }
        self.vector(
            "M41 28 q3 -1 5 2 q2 -3 5 -3 M54 21 q2 0 3 1 q2 -2 4 -2",
            r,
            100.,
            0x254773,
            1.,
        );
    }
    pub fn icon(&mut self, r: Box2, action: Action, c: u32, size: i32) {
        use Action::*;
        let s = self.d(size);
        let r = bx(r.x + (r.w - s) / 2, r.y + (r.h - s) / 2, s, s);
        let path = match action {
            Open => {
                "M3 18 V5 Q3 4 4 4 H9 L12 7 H19 Q21 7 21 9 V10 M3 19 L5.5 11 H22 L19.5 19 Q19 20 18 20 H4 Q3 20 3 19Z"
            }
            History => "M3 4 V10 H9 M3.5 10 C6 0 21 1 21 12 C21 22 8 24 4 16 M12 7 V12 L15.5 14.5",
            Sidebar => {
                "M4 3.5 H20 Q21 3.5 21 5 V19 Q21 20.5 19.5 20.5 H4 Q3 20.5 3 19 V5 Q3 3.5 4 3.5 Z M9 4 V20"
            }
            ToggleBookmark => "M6 4 Q6 3 7 3 H17 Q18 3 18 4 V21 L12 17 L6 21 Z",
            RenameBookmark(_) => {
                "M4 16 L16 4 Q17 3 18 4 L20 6 Q21 7 20 8 L8 20 L3 21 Z M14 6 L18 10"
            }
            DeleteBookmark(_) => {
                "M4 6 H20 M9 6 V3 H15 V6 M6 6 L7 20 H17 L18 6 M10 10 V16 M14 10 V16"
            }
            PageLayout => {
                "M12 6 C9 4 6 3.5 2 4 V18 Q7 17 12 20 Q17 17 22 18 V4 C18 3.5 15 4 12 6 V20"
            }
            Pair(false) => "M5 3 H19 V21 H5 Z M8 8 H16 M8 12 H16",
            Pair(true) => "M2 4 H10 V20 H2 Z M14 4 H22 V20 H14 Z",
            Original(false) => "M4 5 H20 M4 10 H16 M4 15 H20 M4 20 H13",
            Original(true) => "M3 4 H21 V20 H3 Z M6 8 H12 V13 H6 Z M15 8 H18 M15 12 H18 M6 16 H18",
            Cover => "M5 4 Q5 2 7 2 H19 V22 H7 Q5 22 5 20 Z M5 18 H19 M10 7 H15",
            WideAlone => {
                "M4 5 H20 Q22 5 22 7 V17 Q22 19 20 19 H4 Q2 19 2 17 V7 Q2 5 4 5 Z M6 10 H18 M6 14 H14"
            }
            Direction(false) => "M3 12 H21 M14 5 L21 12 L14 19",
            Direction(true) => "M21 12 H3 M10 5 L3 12 L10 19",
            Prev => "M6 15 L12 9 L18 15",
            Next => "M6 9 L12 15 L18 9",
            Plus => "M5 12 H19 M12 5 V19",
            Minus => "M5 12 H19",
            TextMode => {
                "M6 5 H4 V19 H6 M18 5 H20 V19 H18 M9 3 Q12 3 12 6 Q12 3 15 3 M12 6 V18 M9 21 Q12 21 12 18 Q12 21 15 21"
            }
            Find => "M17.5 10.5 A7 7 0 1 1 3.5 10.5 A7 7 0 1 1 17.5 10.5 M15.8 15.8 L21 21",
            Rotate => "M20 4 V10 H14 M20 9 A8.5 8.5 0 1 0 20 15",
            FitWidth => "M3 5 V19 M21 5 V19 M6 12 H18 M9 9 L6 12 L9 15 M15 9 L18 12 L15 15",
            FitPage => "M5 3 H15 L19 7 V21 H5 Z M14 3 V8 H19 M9 12 H15 M9 16 H15",
            Full => "M4 9 V4 H9 M15 4 H20 V9 M20 15 V20 H15 M9 20 H4 V15",
            Settings => {
                "M10 2 H14 L14.7 4.5 L16.7 5.6 L19.2 5 L21.2 8.5 L19.4 10.3 V13.7 L21.2 15.5 L19.2 19 L16.7 18.4 L14.7 19.5 L14 22 H10 L9.3 19.5 L7.3 18.4 L4.8 19 L2.8 15.5 L4.6 13.7 V10.3 L2.8 8.5 L4.8 5 L7.3 5.6 L9.3 4.5 Z M15.6 12 A3.6 3.6 0 1 1 8.4 12 A3.6 3.6 0 1 1 15.6 12"
            }
            Theme if self.a.dark => {
                "M16.5 12 A4.5 4.5 0 1 1 7.5 12 A4.5 4.5 0 1 1 16.5 12 M12 2 V4 M12 20 V22 M2 12 H4 M20 12 H22 M5 5 L6.5 6.5 M17.5 17.5 L19 19 M5 19 L6.5 17.5 M17.5 6.5 L19 5"
            }
            Theme => "M21 13 A9 9 0 1 1 11 3 C8 10 14 16 21 13 Z",
            Help => {
                "M21 12 A9 9 0 1 1 3 12 A9 9 0 1 1 21 12 M9.5 9 C10 6 15 6 15 9 C15 11 12 11.5 12 13.5 M12 16.8 v0.1"
            }
            Submit => "M4 12 H20 M14 6 L20 12 L14 18",
            Backward => "M4 12 H20 M10 6 L4 12 L10 18",
            _ => "M6 6 L18 18 M6 18 L18 6",
        };
        if !(1..=48).contains(&s) {
            self.vector(path, r, 24., c, 1.85);
            return;
        }
        ICONS.with_borrow_mut(|cache| {
            let icon = match cache
                .iter()
                .position(|v| v.size == s && v.color == c && v.path == path)
            {
                Some(i) => &cache[i],
                Option::None => {
                    if cache.len() >= 40 {
                        cache.remove(0);
                    }
                    let side = (s + 2) as u32;
                    let mut image = tiny_skia::Pixmap::new(side, side).unwrap();
                    Self::paint_vector(&mut image.as_mut(), path, bx(1, 1, s, s), 24., c, 1.85);
                    cache.push(Icon {
                        path,
                        color: c,
                        size: s,
                        image,
                    });
                    cache.last().unwrap()
                }
            };
            self.pix.draw_pixmap(
                r.x - 1,
                r.y - 1,
                icon.image.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                Option::None,
            );
        });
    }
    pub fn button(&mut self, r: Box2, act: Action, on: bool) {
        let c = self.palette;
        let compact = r.h <= self.d(30);
        if on || self.a.hover == act {
            self.rounded(
                r.grow(-self.d(1)),
                if compact { 6 } else { 7 },
                if on { c.soft } else { c.hover },
            )
        }
        self.icon(
            r,
            act,
            if on { c.accent } else { c.fg },
            if compact { 16 } else { 20 },
        );
        self.zone(r, act)
    }
    pub fn solid(&mut self, r: Box2, act: Action, s: &str) {
        let hover = self.a.hover == act;
        let clear = matches!(act, Action::Confirm);
        let open = matches!(act, Action::Open);
        let col = match (clear, hover) {
            (true, true) => 0x9e3834,
            (true, false) => 0xba493e,
            (false, true) => 0x1b4d9c,
            _ => PRIMARY,
        };
        let compact = r.h <= self.d(30);
        self.rounded(r, if compact { 6 } else { 9 }, col);
        let mut t = r;
        if open {
            self.icon(
                bx(
                    r.x + self.d(if compact { 8 } else { 12 }),
                    r.y,
                    self.d(22),
                    r.h,
                ),
                act,
                0xffffff,
                if compact { 16 } else { 20 },
            );
            t.x += self.d(24);
            t.w -= self.d(22);
        }
        self.text(
            t,
            s,
            if compact { 13 } else { 14 },
            true,
            0xffffff,
            Align::Center,
        );
        self.zone(r, act)
    }
}

#[cfg(test)]
#[test]
fn icons_remain_sharp_across_theme_and_dpi_changes_with_bounded_storage() {
    let dir = crate::tests::Temp::new();
    let mut app = App::new(dir.0.join("history.json"), false);
    let mut paint = |scale, dark| {
        app.resize(128, 128, scale);
        app.dark = dark;
        let mut pixels = vec![0; 128 * 128 * 4];
        let mut p = PaintUi::new(&app, &mut pixels);
        p.icon(bx(0, 0, 128, 128), Action::Theme, p.palette.fg, 16);
        assert!(pixels.chunks_exact(4).any(|c| c[3] > 0 && c[3] < 255));
        pixels
    };
    let light = paint(1., false);
    assert_ne!(light, paint(1., true));
    assert_ne!(light, paint(2., false));
    for size in 10..=48 {
        paint(size as f64 / 16., false);
        paint(size as f64 / 16., true);
    }
    assert_eq!(light, paint(1., false));
    ICONS.with_borrow(|cache| assert!(cache.len() <= 40));
}
