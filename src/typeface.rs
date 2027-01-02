//! Metrics and drawing are obtained from the same font on the document thread.
use crate::epub::{Line, Orientation};
mod embedded;
use crate::view::Tile;
pub use embedded::Font;

#[derive(Clone, PartialEq, Eq)]
pub struct Face {
    pub family: String,
    pub embedded: Option<std::rc::Rc<str>>,
    pub size: i32,
    pub weight: i32,
    pub italic: bool,
    pub underline: bool,
}
fn upright(c: char) -> char {
    match c {
        '。' => '︒',
        '、' => '︑',
        '，' => '︐',
        '：' => '︓',
        '；' => '︔',
        '！' => '︕',
        '？' => '︖',
        '「' => '﹁',
        '」' => '﹂',
        '『' => '﹃',
        '』' => '﹄',
        '（' => '︵',
        '）' => '︶',
        '《' => '︽',
        '》' => '︾',
        '〈' => '︿',
        '〉' => '﹀',
        '【' => '︻',
        '】' => '︼',
        '…' => '︙',
        '〔' => '︹',
        '〕' => '︺',
        '［' => '﹇',
        '］' => '﹈',
        '｛' => '︷',
        '｝' => '︸',
        '(' => '︵',
        ')' => '︶',
        '!' => '︕',
        '?' => '︖',
        ',' => '︐',
        ':' => '︓',
        ';' => '︔',
        '–' => '︲',
        '＿' => '︳',
        '—' | 'ー' => '︱',
        _ => c,
    }
}
fn ink(line: &Line, dark: bool) -> u32 {
    let Some(c) = line.color else {
        return if dark { 0xe1dfdb } else { 0x2a3233 };
    };
    if !dark {
        return c;
    }
    let r = c >> 16;
    let g = (c >> 8) & 255;
    let b = c & 255;
    if 3 * r + 6 * g + b >= 1550 {
        return c;
    }
    // Keep accents legible on dark paper, even for black publisher text.
    let lift = |v: u32| (v * 2 + 255 * 3) / 5;
    if r.abs_diff(g) + g.abs_diff(b) < 24 {
        0xe1dfdb
    } else {
        (lift(r) << 16) | (lift(g) << 8) | lift(b)
    }
}

#[cfg(windows)]
use native::Font as System;
#[cfg(windows)]
mod native {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::{Foundation::SIZE, Graphics::Gdi::*};
    pub struct Font {
        dc: HDC,
        fonts: Vec<HFONT>,
        sizes: Vec<i32>,
        original: HGDIOBJ,
    }
    fn installed(dc: HDC, name: &str) -> bool {
        unsafe extern "system" fn found(
            _: *const LOGFONTW,
            _: *const TEXTMETRICW,
            _: u32,
            data: isize,
        ) -> i32 {
            // EnumFontFamiliesExW calls this synchronously with our local flag.
            unsafe {
                *(data as *mut bool) = true;
            }
            0
        }
        unsafe {
            let mut log: LOGFONTW = std::mem::zeroed();
            log.lfCharSet = DEFAULT_CHARSET;
            for (d, s) in log.lfFaceName.iter_mut().take(31).zip(name.encode_utf16()) {
                *d = s;
            }
            let mut yes = false;
            EnumFontFamiliesExW(dc, &log, Some(found), (&raw mut yes) as isize, 0);
            yes
        }
    }
    impl Font {
        pub fn new(faces: &[Face]) -> Self {
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                let base = &faces[0].family;
                let mut available = std::collections::HashMap::new();
                let fonts: Vec<_> = faces
                    .iter()
                    .map(|face| {
                        let family = face
                            .family
                            .split(',')
                            .find(|s| {
                                *s == base
                                    || *available.entry(*s).or_insert_with(|| installed(dc, s))
                            })
                            .unwrap_or(base);
                        let name: Vec<_> = family.encode_utf16().chain([0]).collect();
                        CreateFontW(
                            -face.size,
                            0,
                            0,
                            0,
                            face.weight,
                            u32::from(face.italic),
                            u32::from(face.underline),
                            0,
                            DEFAULT_CHARSET as u32,
                            0,
                            0,
                            CLEARTYPE_QUALITY as u32,
                            0,
                            name.as_ptr(),
                        )
                    })
                    .collect();
                let original = SelectObject(dc, fonts[0]);
                Self {
                    dc,
                    fonts,
                    sizes: faces.iter().map(|f| f.size).collect(),
                    original,
                }
            }
        }
        pub fn width(&self, c: char, face: u16) -> i32 {
            let mut buf = [0; 2];
            let s = c.encode_utf16(&mut buf);
            unsafe {
                SelectObject(self.dc, self.fonts[face as usize]);
                let mut size = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(self.dc, s.as_ptr(), s.len() as i32, &mut size);
                size.cx
            }
        }
        pub fn paint(&self, bytes: &mut [u8], t: Tile, lines: &[Line], dark: bool) -> Option<()> {
            unsafe {
                let frame = crate::win::Frame::new(null_mut(), t.w, t.h)?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), frame.ptr, bytes.len());
                let dc = frame.dc;
                let old = SelectObject(dc, self.fonts[0]);
                let mut wide = Vec::new();
                for line in lines {
                    let face = line.face as usize;
                    SelectObject(dc, self.fonts[face]);
                    SetTextColor(dc, ink(line, dark).swap_bytes() >> 8);
                    if line.orientation == Orientation::Column {
                        let mut y = line.y - t.y;
                        let mut small = [0; 2];
                        for c in line.text.chars() {
                            let units = upright(c).encode_utf16(&mut small);
                            TextOutW(dc, line.x - t.x, y, units.as_ptr(), units.len() as i32);
                            y += self.sizes[face];
                        }
                    } else {
                        wide.clear();
                        wide.extend(line.text.encode_utf16());
                        let (x, y) = (line.x - t.x, line.y - t.y);
                        if line.orientation == Orientation::Row {
                            TextOutW(dc, x, y, wide.as_ptr(), wide.len() as i32);
                        } else {
                            // A quarter turn for Latin runs, or two horizontal
                            // digits fitted to one vertical typographic square.
                            let em = self.sizes[face] as f32;
                            let transform = if line.orientation == Orientation::Sideways {
                                XFORM {
                                    eM11: 0.,
                                    eM12: 1.,
                                    eM21: -1.,
                                    eM22: 0.,
                                    eDx: x as f32 + em * 1.1,
                                    eDy: y as f32,
                                }
                            } else {
                                let mut extent = SIZE { cx: 0, cy: 0 };
                                GetTextExtentPoint32W(
                                    dc,
                                    wide.as_ptr(),
                                    wide.len() as i32,
                                    &mut extent,
                                );
                                let scale = (em / extent.cx.max(1) as f32).min(1.);
                                XFORM {
                                    eM11: scale,
                                    eM12: 0.,
                                    eM21: 0.,
                                    eM22: 1.,
                                    eDx: x as f32 + (em - extent.cx as f32 * scale) / 2.,
                                    eDy: y as f32 - em * 0.1,
                                }
                            };
                            let saved = SaveDC(dc);
                            if saved != 0 {
                                SetGraphicsMode(dc, GM_ADVANCED);
                                if SetWorldTransform(dc, &transform) != 0 {
                                    TextOutW(dc, 0, 0, wide.as_ptr(), wide.len() as i32);
                                } else {
                                    TextOutW(dc, x, y, wide.as_ptr(), wide.len() as i32);
                                }
                                RestoreDC(dc, saved);
                            }
                        }
                    }
                }
                SelectObject(dc, old);
                GdiFlush();
                std::ptr::copy_nonoverlapping(frame.ptr, bytes.as_mut_ptr(), bytes.len());
                for a in bytes[3..].iter_mut().step_by(4) {
                    *a = 255;
                }
            }
            Some(())
        }
    }
    impl Drop for Font {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.original);
                DeleteDC(self.dc);
                for &font in &self.fonts {
                    DeleteObject(font);
                }
            }
        }
    }
}
// Host-side regression tests use the system's Cairo backend. Never linked on Windows.
#[cfg(all(not(windows), test))]
use proof::Font as System;
#[cfg(all(not(windows), test))]
mod proof {
    use super::*;
    use std::ffi::{CString, c_void};
    type P = *mut c_void;
    #[link(name = "libcairo.so.2", kind = "dylib", modifiers = "+verbatim")]
    unsafe extern "C" {
        fn cairo_image_surface_create_for_data(
            data: *mut u8,
            fmt: i32,
            w: i32,
            h: i32,
            stride: i32,
        ) -> P;
        fn cairo_image_surface_create(fmt: i32, w: i32, h: i32) -> P;
        fn cairo_surface_destroy(s: P);
        fn cairo_create(s: P) -> P;
        fn cairo_destroy(s: P);
        fn cairo_set_font_size(ctx: P, n: f64);
        fn cairo_select_font_face(ctx: P, name: *const i8, slant: i32, weight: i32);
        fn cairo_move_to(ctx: P, x: f64, y: f64);
        fn cairo_set_source_rgb(ctx: P, r: f64, g: f64, b: f64);
        fn cairo_text_extents(ctx: P, str: *const i8, ext: *mut f64);
        fn cairo_show_text(ctx: P, str: *const i8);
        fn cairo_save(ctx: P);
        fn cairo_restore(ctx: P);
        fn cairo_translate(ctx: P, x: f64, y: f64);
        fn cairo_rotate(ctx: P, angle: f64);
        fn cairo_scale(ctx: P, x: f64, y: f64);
    }
    pub struct Font {
        dc: P,
        faces: Vec<(CString, Face)>,
    }
    impl Font {
        pub fn new(faces: &[Face]) -> Self {
            unsafe {
                let sf = cairo_image_surface_create(1, 1, 1);
                let dc = cairo_create(sf);
                cairo_surface_destroy(sf);
                let faces = faces
                    .iter()
                    .map(|face| {
                        let fallback = if face.embedded.is_some() {
                            face.family.split(',').nth(1).unwrap_or(&faces[0].family)
                        } else {
                            face.family.split(',').next().unwrap_or_default()
                        };
                        let family = match fallback {
                            "Microsoft YaHei" | "微软雅黑" | "SimHei" | "黑体" => {
                                "Noto Sans CJK SC"
                            }
                            "SimSun" | "宋体" | "KaiTi" | "楷体" => "Noto Serif CJK SC",
                            "MS Mincho" | "Yu Mincho" => "Noto Serif CJK JP",
                            name => name,
                        };
                        (CString::new(family).unwrap(), face.clone())
                    })
                    .collect();
                Self { dc, faces }
            }
        }
        fn select(&self, dc: P, index: u16) {
            let (family, face) = &self.faces[index as usize];
            unsafe {
                cairo_select_font_face(
                    dc,
                    family.as_ptr(),
                    face.italic as i32,
                    (face.weight >= 600) as i32,
                );
                cairo_set_font_size(dc, face.size as f64);
            }
        }
        pub fn width(&self, c: char, face: u16) -> i32 {
            self.select(self.dc, face);
            let mut buf = [0u8; 5];
            c.encode_utf8(&mut buf);
            let mut ex = [0.; 6];
            unsafe {
                cairo_text_extents(self.dc, buf.as_ptr().cast(), ex.as_mut_ptr());
            }
            ex[4].round() as i32
        }
        pub fn paint(&self, bytes: &mut [u8], t: Tile, lines: &[Line], dark: bool) -> Option<()> {
            unsafe {
                let sf =
                    cairo_image_surface_create_for_data(bytes.as_mut_ptr(), 1, t.w, t.h, t.w * 4);
                let dc = cairo_create(sf);
                for line in lines {
                    let color = ink(line, dark);
                    let channel = |shift: u32| ((color >> shift) & 255) as f64 / 255.;
                    cairo_set_source_rgb(dc, channel(16), channel(8), channel(0));
                    self.select(dc, line.face);
                    let face = &self.faces[line.face as usize].1;
                    let px = face.size;
                    if line.orientation == Orientation::Column {
                        let mut y = line.y - t.y;
                        for c in line.text.chars() {
                            let mut bytes = [0u8; 5];
                            upright(c).encode_utf8(&mut bytes);
                            cairo_move_to(dc, (line.x - t.x) as f64, (y + px * 9 / 10) as f64);
                            cairo_show_text(dc, bytes.as_ptr().cast());
                            y += px;
                        }
                    } else {
                        let text = CString::new(line.text).unwrap();
                        cairo_save(dc);
                        cairo_translate(dc, (line.x - t.x) as f64, (line.y - t.y) as f64);
                        let em = px as f64;
                        match line.orientation {
                            Orientation::Sideways => {
                                cairo_translate(dc, em * 1.1, 0.);
                                cairo_rotate(dc, std::f64::consts::FRAC_PI_2);
                            }
                            Orientation::Pair => {
                                let mut ex = [0.; 6];
                                cairo_text_extents(dc, text.as_ptr(), ex.as_mut_ptr());
                                let scale = (em / ex[4].max(1.)).min(1.);
                                cairo_translate(dc, (em - scale * ex[4]) / 2., -em * 0.1);
                                cairo_scale(dc, scale, 1.);
                            }
                            _ => (),
                        }
                        cairo_move_to(dc, 0., em);
                        cairo_show_text(dc, text.as_ptr());
                        cairo_restore(dc);
                    }
                }
                cairo_destroy(dc);
                cairo_surface_destroy(sf);
            }
            Some(())
        }
    }
    impl Drop for Font {
        fn drop(&mut self) {
            unsafe { cairo_destroy(self.dc) }
        }
    }
}
#[cfg(all(not(windows), not(test)))]
struct System;
#[cfg(all(not(windows), not(test)))]
impl System {
    pub fn new(_: &[Face]) -> Self {
        Self
    }
    pub fn width(&self, _: char, _: u16) -> i32 {
        unreachable!()
    }
    pub fn paint(&self, _: &mut [u8], _: Tile, _: &[Line], _: bool) -> Option<()> {
        unreachable!()
    }
}
