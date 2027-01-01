//! Keep the LOGFONT used by the native picker consistent with EPUB text.
use crate::epub::ReaderFont;
use windows_sys::Win32::{
    Graphics::Gdi::{DEFAULT_CHARSET, LOGFONTW},
    UI::Controls::Dialogs::*,
};

// Let Windows match the stored weight and italic flag to localized style names.
const FLAGS: CHOOSEFONT_FLAGS = CF_SCREENFONTS
    | CF_INITTOLOGFONTSTRUCT
    | CF_NOVERTFONTS
    | CF_LIMITSIZE
    | CF_NOSCRIPTSEL
    | CF_FORCEFONTEXIST;

fn initial(font: &ReaderFont, dpi: u32) -> LOGFONTW {
    let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
    lf.lfHeight = -(font.points as i32 * dpi.max(96) as i32 + 36) / 72;
    lf.lfCharSet = DEFAULT_CHARSET;
    lf.lfWeight = font.weight;
    lf.lfItalic = u8::from(font.italic);
    for (out, ch) in lf
        .lfFaceName
        .iter_mut()
        .take(31)
        .zip(font.family.encode_utf16())
    {
        *out = ch;
    }
    lf
}

fn selected(lf: &LOGFONTW, point_tenths: i32) -> Option<ReaderFont> {
    let len = lf.lfFaceName.iter().position(|ch| *ch == 0)?;
    if len == 0 {
        return None;
    }
    Some(
        ReaderFont {
            family: String::from_utf16_lossy(&lf.lfFaceName[..len]),
            points: ((point_tenths + 5) / 10) as u16,
            weight: lf.lfWeight,
            italic: lf.lfItalic != 0,
        }
        .checked(),
    )
}

#[cfg(windows)]
pub fn choose(hwnd: windows_sys::Win32::Foundation::HWND, font: ReaderFont) -> Option<ReaderFont> {
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    let mut lf = initial(&font, unsafe { GetDpiForWindow(hwnd) });
    let mut dialog: CHOOSEFONTW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = size_of::<CHOOSEFONTW>() as u32;
    dialog.hwndOwner = hwnd;
    dialog.lpLogFont = &mut lf;
    dialog.iPointSize = font.points as i32 * 10;
    dialog.nSizeMin = 9;
    dialog.nSizeMax = 36;
    dialog.Flags = FLAGS;
    if unsafe { ChooseFontW(&mut dialog) } == 0 {
        return None;
    }
    selected(&lf, dialog.iPointSize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Config;

    #[test]
    fn default_and_v020_settings_initialize_regular_style() {
        assert_ne!(FLAGS & CF_INITTOLOGFONTSTRUCT, 0);
        assert_eq!(FLAGS & CF_NOSTYLESEL, 0);
        assert_eq!(FLAGS & CF_USESTYLE, 0);
        let old: Config =
            serde_json::from_str(r#"{"epub_font":{"family":"霞鹜文楷 屏幕阅读版","points":15}}"#)
                .unwrap();
        assert_eq!(old.epub_font.family, "霞鹜文楷 屏幕阅读版");
        for font in [ReaderFont::default(), old.epub_font] {
            for dpi in [96, 120, 144, 192] {
                let lf = initial(&font, dpi);
                assert_eq!((lf.lfWeight, lf.lfItalic), (400, 0));
                assert_eq!(lf.lfHeight, -(20 * dpi as i32 / 96));
                assert_eq!(selected(&lf, 150).unwrap(), font);
            }
        }
    }

    #[test]
    fn selected_style_survives_config_and_picker_roundtrip() {
        let mut conf = Config::default();
        for (weight, italic) in [(700, 0), (700, 1), (400, 1), (500, 0), (400, 0)] {
            let mut lf = initial(&conf.epub_font, 96);
            lf.lfWeight = weight;
            lf.lfItalic = italic;
            conf.epub_font = selected(&lf, 180).unwrap();
            let restored: Config =
                serde_json::from_slice(&serde_json::to_vec(&conf).unwrap()).unwrap();
            assert_eq!(restored.epub_font.points, 18);
            assert_eq!(restored.epub_font.weight_for(false), weight);
            assert_eq!(restored.epub_font.italic, italic != 0);
            let next = initial(&restored.epub_font, 144);
            assert_eq!((next.lfWeight, next.lfItalic), (weight, italic));
        }
    }
}
