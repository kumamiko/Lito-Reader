//! Metrics and drawing are obtained from the same font on the document thread.
use crate::epub::{Line, Spec};
use crate::view::Tile;

#[cfg(windows)]
pub use native::Font;
#[cfg(windows)]
mod native {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::{Foundation::SIZE, Graphics::Gdi::*};
    pub struct Font {
        dc: HDC,
        fonts: [HFONT; 2],
        original: HGDIOBJ,
    }
    impl Font {
        pub fn new(spec: &Spec) -> Self {
            let name: Vec<_> = spec.font.family.encode_utf16().chain([0]).collect();
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                let fonts = [false, true].map(|title| {
                    CreateFontW(
                        -spec.size(title),
                        0,
                        0,
                        0,
                        spec.font.weight_for(title),
                        u32::from(spec.font.italic),
                        0,
                        0,
                        DEFAULT_CHARSET as u32,
                        0,
                        0,
                        CLEARTYPE_QUALITY as u32,
                        0,
                        name.as_ptr(),
                    )
                });
                let original = SelectObject(dc, fonts[0]);
                Self {
                    dc,
                    fonts,
                    original,
                }
            }
        }
        pub fn width(&self, c: char, title: bool) -> i32 {
            let mut buf = [0; 2];
            let s = c.encode_utf16(&mut buf);
            unsafe {
                SelectObject(self.dc, self.fonts[title as usize]);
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
                SetTextColor(dc, if dark { 0xdbdfe1 } else { 0x33322a });
                let mut wide = Vec::new();
                for line in lines {
                    wide.clear();
                    wide.extend(line.text.encode_utf16());
                    SelectObject(dc, self.fonts[line.heading as usize]);
                    TextOutW(
                        dc,
                        line.x - t.x,
                        line.y - t.y,
                        wide.as_ptr(),
                        wide.len() as i32,
                    );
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
                for font in self.fonts {
                    DeleteObject(font);
                }
            }
        }
    }
}
// Host-side regression tests use the system's Cairo backend. Never linked on Windows.
#[cfg(all(not(windows), test))]
pub use proof::Font;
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
    }
    pub struct Font {
        dc: P,
        face: CString,
        sizes: [i32; 2],
        italic: bool,
        bold: [bool; 2],
    }
    impl Font {
        pub fn new(spec: &Spec) -> Self {
            unsafe {
                let sf = cairo_image_surface_create(1, 1, 1);
                let dc = cairo_create(sf);
                cairo_surface_destroy(sf);
                Self {
                    dc,
                    face: CString::new(if spec.font.family == "Microsoft YaHei" {
                        "Noto Sans CJK SC"
                    } else {
                        &spec.font.family
                    })
                    .unwrap(),
                    sizes: [spec.size(false), spec.size(true)],
                    italic: spec.font.italic,
                    bold: [false, true].map(|title| spec.font.weight_for(title) >= 600),
                }
            }
        }
        fn select(&self, dc: P, title: bool) {
            unsafe {
                cairo_select_font_face(
                    dc,
                    self.face.as_ptr(),
                    self.italic as i32,
                    self.bold[title as usize] as i32,
                );
                cairo_set_font_size(dc, self.sizes[title as usize] as f64);
            }
        }
        pub fn width(&self, c: char, title: bool) -> i32 {
            self.select(self.dc, title);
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
                if dark {
                    cairo_set_source_rgb(dc, 0.89, 0.88, 0.86)
                } else {
                    cairo_set_source_rgb(dc, 0.16, 0.2, 0.22)
                }
                for line in lines {
                    self.select(dc, line.heading);
                    cairo_move_to(
                        dc,
                        (line.x - t.x) as f64,
                        (line.y - t.y + self.sizes[line.heading as usize]) as f64,
                    );
                    cairo_show_text(dc, CString::new(line.text).unwrap().as_ptr());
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
pub struct Font;
#[cfg(all(not(windows), not(test)))]
impl Font {
    pub fn new(_: &Spec) -> Self {
        Self
    }
    pub fn width(&self, _: char, _: bool) -> i32 {
        unreachable!()
    }
    pub fn paint(&self, _: &mut [u8], _: Tile, _: &[Line], _: bool) -> Option<()> {
        unreachable!()
    }
}
