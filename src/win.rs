//! The OS owns the frame, file picker, IME, text rendering and event loop.
//! When idle, both the UI and PDF worker block on messages.
#![allow(unsafe_op_in_unsafe_fn)]
use crate::{
    app::{Action, App, COPIED, Panel, TITLE},
    draw::{Align, Layout, colors},
    history::{self, Config},
    motion::Motion,
    settings::Control,
    shortcuts, tooltip, ui,
    view::{Box2, bx},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::OsString,
    mem::{size_of, zeroed},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
    slice,
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
                SetClipboardData,
            },
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
        UI::{
            Controls::{Dialogs::*, EM_SETLIMITTEXT, EM_SETSEL, WM_MOUSEHOVER, WM_MOUSELEAVE},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const READY: u32 = WM_APP + 11;
const PICK: u32 = WM_APP + 12;
const FONTPICK: u32 = WM_APP + 13;
const COLORPICK: u32 = WM_APP + 14;
const DRAWER: usize = 6;
const CHECKPOINT: usize = 1;
const FLASH: usize = 2;
const SELECT_SCROLL: usize = 3;
const STARTUP: usize = 4;
const MOTION: usize = 5;
unsafe fn windows_dark() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let mut light = 1u32;
    let mut len = size_of::<u32>() as u32;
    RegGetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("AppsUseLightTheme"),
        RRF_RT_REG_DWORD,
        null_mut(),
        (&raw mut light).cast(),
        &mut len,
    ) == ERROR_SUCCESS
        && light == 0
}

unsafe fn choose_color(hwnd: HWND, initial: u32) -> Option<u32> {
    let mut colors = [0xffffff; 16];
    let mut picker = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: rgb(initial),
        lpCustColors: colors.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..zeroed()
    };
    (ChooseColorW(&mut picker) != 0).then(|| rgb(picker.rgbResult))
}
unsafe fn animations_enabled() -> bool {
    let mut enabled: BOOL = 1;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0);
    enabled != 0
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
unsafe fn put_text(hwnd: HWND, text: &str) -> bool {
    let units = wide(text);
    let block = GlobalAlloc(GMEM_MOVEABLE, size_of_val(units.as_slice()));
    if block.is_null() {
        return false;
    }
    let data = GlobalLock(block).cast::<u16>();
    if data.is_null() {
        GlobalFree(block);
        return false;
    }
    std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
    GlobalUnlock(block);
    let ok = if OpenClipboard(hwnd) != 0 {
        let sent =
            EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT as u32, block).is_null();
        CloseClipboard();
        sent
    } else {
        false
    };
    // Windows takes ownership only after SetClipboardData succeeds.
    if !ok {
        GlobalFree(block);
    }
    ok
}
fn rect(r: Box2) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}
fn bounds(r: RECT) -> Box2 {
    bx(r.left, r.top, r.right - r.left, r.bottom - r.top)
}
fn rgb(c: u32) -> u32 {
    (c & 0xff00) | ((c >> 16) & 255) | ((c & 255) << 16)
}
fn mouse(l: LPARAM) -> (i32, i32) {
    (l as i16 as i32, (l >> 16) as i16 as i32)
}
fn down(key: u16) -> bool {
    unsafe { GetKeyState(key as i32) < 0 }
}
fn font(size: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            if bold { 600 } else { 400 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Microsoft YaHei UI"),
        )
    }
}
unsafe fn choose(hwnd: HWND) -> Option<PathBuf> {
    let mut file = vec![0u16; 32768];
    let filter = wide(
        "电子书 (*.pdf, *.epub)\0*.pdf;*.epub\0PDF 文档 (*.pdf)\0*.pdf\0EPUB 电子书 (*.epub)\0*.epub\0\0",
    );
    let mut f: OPENFILENAMEW = zeroed();
    f.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    f.hwndOwner = hwnd;
    f.lpstrTitle = w!("打开 PDF 或 EPUB");
    f.lpstrFile = file.as_mut_ptr();
    f.nMaxFile = file.len() as u32;
    f.lpstrFilter = filter.as_ptr();
    f.nFilterIndex = 1;
    f.Flags = OFN_FILEMUSTEXIST
        | OFN_EXPLORER
        | OFN_PATHMUSTEXIST
        | OFN_NOCHANGEDIR
        | OFN_HIDEREADONLY
        | OFN_DONTADDTORECENT;
    if GetOpenFileNameW(&mut f) == 0 {
        return None;
    }
    let n = file.iter().position(|c| *c == 0)?;
    Some(OsString::from_wide(&file[..n]).into())
}
unsafe fn monitor(mon: HMONITOR) -> MONITORINFO {
    let mut info: MONITORINFO = zeroed();
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut info) == 0 {
        info.rcWork = rect(bx(
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN).max(640),
            GetSystemMetrics(SM_CYSCREEN).max(480),
        ));
        info.rcMonitor = info.rcWork;
    }
    info
}
pub(crate) struct Frame {
    pub(crate) dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub(crate) ptr: *mut u8,
    w: i32,
    h: i32,
}
impl Frame {
    pub(crate) unsafe fn new(hdc: HDC, w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 || w as i64 * h as i64 > 96_000_000 {
            return None;
        }
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let dc = CreateCompatibleDC(hdc);
        if dc.is_null() {
            return None;
        }
        let mut addr = null_mut();
        let bmp = CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut addr, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        SetBkMode(dc, TRANSPARENT as i32);
        Some(Self {
            dc,
            bmp,
            old,
            ptr: addr.cast(),
            w,
            h,
        })
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

unsafe fn draw_labels(dc: HDC, fonts: &mut HashMap<(i32, bool), HFONT>, layout: &Layout) {
    for l in &layout.labels {
        let ft = *fonts
            .entry((l.size, l.bold))
            .or_insert_with(|| font(l.size, l.bold));
        let old = SelectObject(dc, ft);
        SetTextColor(dc, rgb(l.color));
        let align = match l.align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        let t = wide(&l.text);
        DrawTextW(
            dc,
            t.as_ptr(),
            (t.len() - 1) as i32,
            &mut rect(l.rect),
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align,
        );
        SelectObject(dc, old);
    }
}

#[derive(Clone, Copy)]
enum Drag {
    Picture(i32, i32),
    Pan(i32, i32, i32, i64),
    Text,
    Thumb(i32),
    Progress,
    Home,
    Toc,
}
struct Host {
    hwnd: HWND,
    icons: [HICON; 2],
    icon_dpi: u32,
    a: App,
    frame: Option<Frame>,
    layout: Layout,
    fonts: HashMap<(i32, bool), HFONT>,
    cfg_path: PathBuf,
    cfg: Config,
    saved: Config,
    placement: WINDOWPLACEMENT,
    edit: HWND,
    edit_mode: Panel,
    drag: Option<Drag>,
    transition: Option<Motion>,
    animate: bool,
    slide_start: Option<Instant>,
    checkpoint_ms: u32,
    copy_sequence: u32,
    pressed: Action,
    tracking: bool,
    pending_tip: Option<tooltip::Target>,
    tip: Option<tooltip::Target>,
    caption: String,
    need_redraw: bool,
}
impl Drop for Host {
    fn drop(&mut self) {
        self.frame = None;
        for &icon in &self.icons {
            if !icon.is_null() {
                unsafe {
                    DestroyIcon(icon);
                }
            }
        }
        for f in self.fonts.values() {
            unsafe {
                DeleteObject(*f);
            }
        }
    }
}
impl Host {
    // Load the right resource for each monitor instead of stretching a shared handle.
    unsafe fn update_icons(&mut self, dpi: u32) {
        if self.icon_dpi == dpi {
            return;
        }
        self.icon_dpi = dpi;
        let inst = GetModuleHandleW(null());
        for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let px = GetSystemMetricsForDpi(metric, dpi);
            let icon = LoadImageW(inst, 1usize as _, IMAGE_ICON, px, px, 0);
            if !icon.is_null() {
                SendMessageW(self.hwnd, WM_SETICON, kind as usize, icon as isize);
                let old = std::mem::replace(&mut self.icons[kind as usize], icon);
                if !old.is_null() {
                    DestroyIcon(old);
                }
            }
        }
    }
    unsafe fn resize(&mut self) {
        self.stop_motion();
        self.dismiss_tip();
        let mut r = zeroed();
        GetClientRect(self.hwnd, &mut r);
        let (w, h) = (r.right, r.bottom);
        if w <= 0 || h <= 0 || IsIconic(self.hwnd) != 0 {
            self.frame = None;
            return;
        }
        let dpi = GetDpiForWindow(self.hwnd).max(96);
        self.update_icons(dpi);
        self.a.resize(w, h, dpi as f64 / 96.);
        if !self.edit.is_null() {
            self.place_edit()
        }
        self.redraw()
    }
    unsafe fn remember(&mut self) {
        if self.a.full || IsIconic(self.hwnd) != 0 {
            return;
        }
        self.cfg.maximized = IsZoomed(self.hwnd) != 0;
        if !self.cfg.maximized {
            let mut r = zeroed();
            if GetWindowRect(self.hwnd, &mut r) != 0
                && r.right - r.left > 100
                && r.bottom - r.top > 100
            {
                self.cfg.x = r.left;
                self.cfg.y = r.top;
                self.cfg.width = r.right - r.left;
                self.cfg.height = r.bottom - r.top;
                self.cfg.dpi = GetDpiForWindow(self.hwnd).max(96)
            }
        }
    }
    unsafe fn save_on_exit(&mut self) -> Option<&'static str> {
        self.dismiss_tip();
        self.stop_motion();
        self.remember();
        if self.a.settings.is_some() {
            self.a.finish_settings(false);
            self.theme();
            self.end_slide();
        }
        self.a
            .save_on_exit(&mut self.cfg, &mut self.saved, &self.cfg_path)
    }
    unsafe fn theme(&mut self) {
        let v = self.a.dark as u32;
        DwmSetWindowAttribute(
            self.hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&v as *const u32).cast(),
            4,
        );
        let bg = rgb(colors(self.a.dark).surface);
        DwmSetWindowAttribute(
            self.hwnd,
            DWMWA_CAPTION_COLOR as u32,
            (&bg as *const u32).cast(),
            4,
        );
    }
    unsafe fn update_checkpoint(&mut self) {
        let interval = self.a.prefs.checkpoint_ms();
        if self.checkpoint_ms == interval {
            return;
        }
        if interval == 0 {
            KillTimer(self.hwnd, CHECKPOINT);
        } else if SetTimer(self.hwnd, CHECKPOINT, interval, None) == 0 {
            return;
        }
        self.checkpoint_ms = interval;
    }
    unsafe fn end_slide(&mut self) {
        if self.slide_start.take().is_some() {
            KillTimer(self.hwnd, DRAWER);
        }
        if let Some(s) = self.a.settings.as_mut() {
            s.slide = 1.;
        }
    }
    unsafe fn stop_motion(&mut self) {
        if self.transition.take().is_some() {
            KillTimer(self.hwnd, MOTION);
        }
    }
    unsafe fn transition_to(&mut self, next: Option<Motion>, now: Instant) {
        let Some(motion) = next else {
            self.stop_motion();
            return;
        };
        // Do not restart an active timer on every notch. Otherwise a long
        // stream of input can postpone all intermediate frames.
        if self.transition.is_none() && SetTimer(self.hwnd, MOTION, 10, None) == 0 {
            motion.finish(&mut self.a);
            return;
        }
        self.transition = Some(motion);
        motion.step(&mut self.a, now);
    }
    unsafe fn wheel(&mut self, x: i32, y: i32, lines: f64, horizontal: bool, zoom: bool) {
        // High-resolution deltas already describe continuous movement.
        // Text selection and the EPUB page/size controls require direct input.
        if self.animate
            && if zoom {
                self.a.prefs.smooth_zoom
            } else {
                self.a.prefs.smooth_scroll
            }
            && self.drag.is_none()
            && self.a.opening.is_none()
            && lines.abs() >= 3.
            && (x < 0 || x >= self.a.side())
            && let Some(b) = &self.a.book
            && b.epub.is_none()
        {
            let now = Instant::now();
            let next = if zoom {
                Motion::zoom(
                    &b.view,
                    self.transition,
                    1.12f64.powf(-lines / 3.),
                    b.view.area.contains(x, y).then_some((x, y)),
                    now,
                )
            } else {
                Motion::scroll(
                    &b.view,
                    self.transition,
                    self.a.wheel_pixels(lines),
                    horizontal,
                    now,
                )
            };
            self.transition_to(next, now);
        } else {
            self.stop_motion();
            self.a.wheel(x, y, lines, horizontal, zoom);
        }
    }
    unsafe fn redraw(&mut self) {
        self.need_redraw = true;
        InvalidateRect(self.hwnd, null(), 0);
    }
    unsafe fn refresh(&mut self) {
        if let Some(result) = self
            .a
            .book
            .as_mut()
            .and_then(|b| b.selection.as_mut())
            .and_then(|s| s.take_copy())
        {
            // A cross-page copy can finish later. Preserve clipboard changes
            // made elsewhere in the meantime.
            self.a.notice = match result {
                Err(msg) => msg,
                Ok(_)
                    if GetForegroundWindow() != self.hwnd
                        || self.copy_sequence != GetClipboardSequenceNumber() =>
                {
                    "窗口或剪贴板已切换，请重新复制。"
                }
                Ok(text) if put_text(self.hwnd, &text) => COPIED,
                Ok(_) => "无法写入剪贴板，请重试。",
            }
            .to_owned();
        }
        let caption = self
            .a
            .book
            .as_ref()
            .map(|b| &b.path)
            .or_else(|| self.a.opening.as_ref().map(|p| &p.path))
            .or(self.a.locked.as_ref())
            .map_or_else(
                || TITLE.into(),
                |path| format!("{}  —  {TITLE}", history::name(path)),
            );
        if self.caption != caption {
            SetWindowTextW(self.hwnd, wide(&caption).as_ptr());
            self.caption = caption
        }
        if self.edit_mode != self.a.panel {
            self.sync_edit()
        }
        if !self.a.notice.is_empty() {
            SetTimer(
                self.hwnd,
                FLASH,
                if matches!(
                    self.a.notice.as_str(),
                    COPIED
                        | crate::bookmarks::ADDED
                        | crate::bookmarks::REMOVED
                        | crate::bookmarks::RENAMED
                ) {
                    1400
                } else {
                    5200
                },
                None,
            );
        }
        self.redraw();
    }
    unsafe fn paint(&mut self) {
        let mut ps = zeroed();
        let hd = BeginPaint(self.hwnd, &mut ps);
        let (w, h) = (self.a.w, self.a.h);
        if self.frame.as_ref().is_none_or(|f| f.w != w || f.h != h) {
            self.frame = None;
            self.frame = Frame::new(hd, w, h);
            self.need_redraw = true;
        }
        if let Some(f) = self.frame.as_mut() {
            if self.need_redraw {
                GdiFlush();
                // The previous GDI commands have completed; this buffer is
                // exclusively borrowed until the scene has finished painting.
                let pixels = slice::from_raw_parts_mut(f.ptr, w as usize * h as usize * 4);
                self.layout = ui::render(&self.a, pixels);
                draw_labels(f.dc, &mut self.fonts, &self.layout);
                if self.a.panel == Panel::Layout {
                    GdiFlush();
                    let pixels = slice::from_raw_parts_mut(f.ptr, w as usize * h as usize * 4);
                    let menu = crate::layout_menu::render(
                        &self.a,
                        pixels,
                        self.layout.rect(Action::PageLayout),
                    );
                    draw_labels(f.dc, &mut self.fonts, &menu);
                    self.layout.zones = menu.zones;
                }
                if let Some(t) = self.tip
                    && let Some(hint) = t.current(&self.a, &self.layout)
                {
                    let size = self.a.d(tooltip::FONT_SIZE);
                    let ft = *self
                        .fonts
                        .entry((size, false))
                        .or_insert_with(|| font(size, false));
                    let old = SelectObject(f.dc, ft);
                    GdiFlush();
                    let pixels = slice::from_raw_parts_mut(f.ptr, w as usize * h as usize * 4);
                    let overlay = tooltip::overlay(&self.a, pixels, t.rect, hint, |text| {
                        let utf16 = wide(text);
                        let mut measured: SIZE = zeroed();
                        if GetTextExtentPoint32W(
                            f.dc,
                            utf16.as_ptr(),
                            (utf16.len() - 1) as i32,
                            &mut measured,
                        ) != 0
                        {
                            measured.cx
                        } else {
                            size * text.chars().count() as i32
                        }
                    });
                    SelectObject(f.dc, old);
                    draw_labels(f.dc, &mut self.fonts, &overlay);
                }
                self.need_redraw = false;
            }
            let rr = bounds(ps.rcPaint);
            BitBlt(hd, rr.x, rr.y, rr.w, rr.h, f.dc, rr.x, rr.y, SRCCOPY);
        }
        EndPaint(self.hwnd, &ps);
    }
    unsafe fn start(&mut self, path: PathBuf, pass: String) {
        self.stop_motion();
        let handle = self.hwnd as usize;
        self.a.open(path, pass, move || {
            PostMessageW(handle as HWND, READY, 0, 0);
        });
        self.refresh()
    }
    unsafe fn place_edit(&mut self) {
        if self.edit.is_null() {
            return;
        }
        let r = ui::edit_box(&self.a);
        let height = self.a.d(14);
        let ft = *self
            .fonts
            .entry((height, false))
            .or_insert_with(|| font(height, false));
        SendMessageW(self.edit, WM_SETFONT, ft as usize, 0);
        SetWindowPos(
            self.edit,
            null_mut(),
            r.x,
            r.y,
            r.w,
            r.h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    unsafe fn sync_edit(&mut self) {
        if !self.edit.is_null() {
            let edit = std::mem::replace(&mut self.edit, null_mut());
            SetFocus(self.hwnd);
            DestroyWindow(edit);
        }
        self.edit_mode = self.a.panel;
        if !self.edit_mode.edit() {
            return;
        }
        let mut flags = WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32;
        if self.edit_mode == Panel::Password {
            flags |= ES_PASSWORD as u32
        }
        if self.edit_mode == Panel::Page {
            flags |= ES_NUMBER as u32
        }
        let value = match self.edit_mode {
            Panel::Rename(id) => self
                .a
                .book
                .as_ref()
                .and_then(|b| b.marks.get(id))
                .map(|m| m.title.clone())
                .unwrap_or_default(),
            Panel::Filter => self.a.query.clone(),
            Panel::Search => self
                .a
                .book
                .as_ref()
                .map(|b| b.needle.clone())
                .unwrap_or_default(),
            Panel::Page => self
                .a
                .book
                .as_ref()
                .map(|b| (b.view.current() + 1).to_string())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.edit = CreateWindowExW(
            0,
            w!("EDIT"),
            wide(&value).as_ptr(),
            flags,
            0,
            0,
            1,
            1,
            self.hwnd,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if self.edit.is_null() {
            return;
        }
        SendMessageW(
            self.edit,
            EM_SETLIMITTEXT,
            if matches!(self.edit_mode, Panel::Rename(_)) {
                80
            } else if self.edit_mode == Panel::Page {
                8
            } else {
                256
            },
            0,
        );
        self.place_edit();
        SetFocus(self.edit);
        SendMessageW(self.edit, EM_SETSEL, 0, -1);
    }
    unsafe fn submit(&mut self, back: bool) {
        if self.edit.is_null() {
            return;
        }
        let mut s = [0u16; 258];
        let n = GetWindowTextW(self.edit, s.as_mut_ptr(), s.len() as i32);
        let text = String::from_utf16_lossy(&s[..n as usize]);
        match self.a.panel {
            Panel::Filter => {
                self.a.set_query(text);
                self.a.panel(Panel::None);
            }
            Panel::Search => self.a.search(text, back),
            Panel::Rename(_) => self.a.rename_bookmark(&text),
            Panel::Page => {
                let count = self.a.book.as_ref().map_or(0, |b| b.view.pages.len());
                if let Ok(i) = text.trim().parse::<usize>()
                    && (1..=count).contains(&i)
                {
                    self.a.panel(Panel::None);
                    self.a.act(Action::Jump(i - 1));
                } else {
                    self.a.notice = format!("请输入 1 到 {count} 之间的页码。");
                    SendMessageW(self.edit, EM_SETSEL, 0, -1);
                }
            }
            Panel::Password => {
                if let Some(path) = self.a.locked.clone() {
                    self.start(path, text);
                }
            }
            _ => (),
        }
    }
    unsafe fn fullscreen(&mut self) {
        let h = self.hwnd;
        if !self.a.full {
            self.remember();
            self.placement.length = size_of::<WINDOWPLACEMENT>() as u32;
            GetWindowPlacement(h, &mut self.placement);
            self.a.set_fullscreen(true);
            let r = bounds(monitor(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)).rcMonitor);
            let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
            SetWindowLongPtrW(
                h,
                GWL_STYLE,
                ((style & !(WS_OVERLAPPEDWINDOW | WS_MAXIMIZE)) | WS_POPUP) as isize,
            );
            SetWindowPos(
                h,
                HWND_TOP,
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
        } else {
            let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
            SetWindowLongPtrW(
                h,
                GWL_STYLE,
                ((style & !WS_POPUP) | WS_OVERLAPPEDWINDOW) as isize,
            );
            SetWindowPlacement(h, &self.placement);
            SetWindowPos(
                h,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE,
            );
            self.a.set_fullscreen(false);
        }
        self.resize()
    }
    unsafe fn execute(&mut self, act: Action) {
        use Action::*;
        if self.a.settings.is_some() || act == Settings {
            if self.drag.is_some() {
                return;
            }
            self.dismiss_tip();
            self.stop_motion();
            let was_open = self.a.settings.is_some();
            let dark = self.a.dark;
            match act {
                Setting(Control::Pick | Control::Font) if was_open => {
                    PostMessageW(
                        self.hwnd,
                        if act == Setting(Control::Pick) {
                            COLORPICK
                        } else {
                            FONTPICK
                        },
                        0,
                        0,
                    );
                    return;
                }
                _ => self.a.act(act),
            }
            if self.a.dark != dark {
                self.theme();
            }
            if let Some(s) = self.a.settings.as_mut() {
                if !was_open && self.animate && SetTimer(self.hwnd, DRAWER, 12, Option::None) != 0 {
                    self.slide_start = Some(Instant::now());
                    s.slide = 0.;
                }
            } else if was_open {
                self.end_slide();
                self.update_checkpoint();
            }
            self.refresh();
            return;
        }
        if matches!(act, Plus | Minus)
            && self.animate
            && self.a.prefs.smooth_zoom
            && self.drag.is_none()
            && self.a.opening.is_none()
            && let Some(b) = &self.a.book
            && b.epub.is_none()
        {
            self.a.notice.clear();
            let now = Instant::now();
            let factor = if act == Plus { 1.15 } else { 1. / 1.15 };
            let next = Motion::zoom(&b.view, self.transition, factor, Option::None, now);
            self.transition_to(next, now);
            self.refresh();
            return;
        }
        self.stop_motion();
        if act == Full && self.a.panel == Panel::Layout {
            self.a.panel(Panel::None);
        }
        if matches!(act, History) && self.a.full {
            self.fullscreen()
        }
        match act {
            TextMode => {
                if self.drag.is_some() || self.a.panel == Panel::Password {
                    return;
                }
                SetFocus(self.hwnd);
                self.a.act(act);
                self.update_cursor();
            }
            Font if self.a.is_epub() => {
                PostMessageW(self.hwnd, FONTPICK, 0, 0);
                return;
            }
            Open => {
                PostMessageW(self.hwnd, PICK, 0, 0);
                return;
            }
            Book(i) => {
                if let Some(e) = self.a.lib.data.recent.get(i) {
                    self.start(e.path.clone(), String::new())
                }
            }
            Full => {
                if self.a.book.is_some() {
                    self.fullscreen()
                }
            }
            Submit | Backward => self.submit(act == Backward),
            Theme => {
                self.a.act(act);
                self.theme()
            }
            Sidebar => {
                self.a.act(act);
                // Ctrl+B can reveal the toolbar while the find box is open.
                self.place_edit()
            }
            Go | Find => {
                self.a.act(act);
                if self.a.panel == self.edit_mode && !self.edit.is_null() {
                    SetFocus(self.edit);
                    SendMessageW(self.edit, EM_SETSEL, 0, -1);
                }
            }
            _ => self.a.act(act),
        }
        self.refresh();
    }
    unsafe fn key(&mut self, msg: &MSG, editing: bool) -> bool {
        self.dismiss_tip();
        use Action::*;
        let key = msg.wParam as u16;
        if !matches!(
            key,
            VK_CONTROL | VK_SHIFT | VK_OEM_PLUS | VK_ADD | VK_OEM_MINUS | VK_SUBTRACT
        ) {
            self.stop_motion();
        }
        let ctrl = down(VK_CONTROL);
        let shift = down(VK_SHIFT);
        if let Some(s) = self.a.settings.as_mut() {
            if msg.message == WM_SYSKEYDOWN {
                return key == VK_RETURN;
            }
            if msg.lParam & shortcuts::WAS_DOWN != 0
                && matches!(key, VK_RETURN | VK_SPACE | VK_OEM_COMMA | VK_ESCAPE)
            {
                return true;
            }
            match key {
                VK_ESCAPE => self.execute(Cancel),
                VK_OEM_COMMA if ctrl => self.execute(Cancel),
                VK_RETURN | VK_SPACE => {
                    let control = s.focus.unwrap_or(Control::Apply);
                    self.execute(Setting(control));
                }
                VK_TAB if ctrl => {
                    s.switch_tab(shift);
                    self.redraw();
                }
                VK_LEFT | VK_RIGHT => {
                    s.switch_tab(key == VK_LEFT);
                    self.redraw();
                }
                VK_TAB | VK_UP | VK_DOWN => {
                    s.move_focus(&self.layout, key == VK_UP || (key == VK_TAB && shift));
                    self.redraw();
                }
                _ => (),
            }
            return true;
        }
        if self.a.picture().is_some() && msg.message == WM_KEYDOWN {
            match key {
                VK_ESCAPE | VK_RETURN => self.execute(Cancel),
                VK_OEM_PLUS | VK_ADD => self.execute(Plus),
                VK_OEM_MINUS | VK_SUBTRACT => self.execute(Minus),
                VK_0 | VK_NUMPAD0 => self.execute(FitPage),
                VK_1 | VK_NUMPAD1 => self.execute(Actual),
                VK_F11 if msg.lParam & shortcuts::WAS_DOWN == 0 => self.execute(Full),
                VK_O if ctrl => self.execute(Open),
                _ => (),
            }
            return true;
        }
        if self.a.panel == Panel::Layout && msg.message == WM_KEYDOWN {
            let options = crate::layout_menu::options(self.a.book.as_ref().unwrap());
            match key {
                VK_CONTROL | VK_SHIFT => return true,
                VK_L if msg.lParam & shortcuts::WAS_DOWN != 0 => return true,
                VK_UP | VK_DOWN => {
                    let delta = if key == VK_UP { options.len() - 1 } else { 1 };
                    self.a.layout_cursor = (self.a.layout_cursor + delta) % options.len();
                    self.a.hover = None;
                    self.redraw();
                    return true;
                }
                VK_RETURN | VK_SPACE => {
                    self.execute(options[self.a.layout_cursor.min(options.len() - 1)]);
                    return true;
                }
                VK_ESCAPE => {
                    self.execute(Cancel);
                    return true;
                }
                VK_L if ctrl => {
                    self.execute(Cancel);
                    return true;
                }
                _ => self.execute(Cancel),
            }
        }
        if let Some(action) =
            shortcuts::toggle(msg.message, key, msg.lParam, ctrl, shift, self.a.panel)
        {
            if matches!(action, ToggleBookmark | Back | Forward)
                && (self.a.book.is_none()
                    || self.a.opening.is_some()
                    || self.drag.is_some()
                    || self.a.picture().is_some())
            {
                return false;
            }
            if action != None {
                self.execute(action);
            }
            return true;
        }
        // Leave unrelated system keys (including Alt+F4) to Windows.
        if msg.message == WM_SYSKEYDOWN {
            return false;
        }
        if matches!(self.a.panel, Panel::Help | Panel::Clear) {
            if key == VK_ESCAPE {
                self.execute(Cancel)
            }
            return true;
        }
        if key == VK_ESCAPE {
            if self.a.panel != Panel::None || self.a.opening.is_some() {
                self.execute(Cancel)
            } else if self.a.book.is_none() && self.a.filtering() {
                self.execute(ResetFilter)
            } else if let Some(s) = self.a.book.as_mut().and_then(|b| b.selection.as_mut()) {
                if s.has_range() {
                    s.clear();
                    self.a.notice.clear();
                    self.redraw();
                } else {
                    self.execute(TextMode)
                }
            } else if self.a.full {
                self.execute(Full)
            } else if self.a.controls_hidden {
                self.execute(ToggleControls)
            } else if self.a.sidebar {
                self.execute(Sidebar)
            } else {
                self.a.notice.clear();
                self.redraw()
            }
            return true;
        }
        if key == VK_RETURN && self.a.panel.edit() {
            self.execute(if shift { Backward } else { Submit });
            return true;
        }
        if editing && ctrl && key == VK_A {
            SendMessageW(self.edit, EM_SETSEL, 0, -1);
            return true;
        }
        let global = match (ctrl, key) {
            (true, VK_O) => Open,
            (true, VK_H | VK_W) => History,
            (true, VK_D) => Theme,
            (true, VK_F) => Find,
            (true, VK_G) => Go,
            (true, VK_B) => Sidebar,
            (false, VK_F3) => {
                if self.a.panel == Panel::Search {
                    if shift { Backward } else { Submit }
                } else {
                    Find
                }
            }
            _ => None,
        };
        if global != None {
            self.execute(global);
            return true;
        }
        if editing {
            return false;
        }
        if self.a.book.is_none() && self.a.opening.is_some() {
            // Enter must not open the invisible first history item.
            return true;
        }
        if self.a.book.is_none() {
            match key {
                VK_RETURN => {
                    if let Some(&i) = self.a.recent_indices().first() {
                        self.execute(Book(i))
                    } else if !self.a.filtering() {
                        self.execute(Open)
                    }
                }
                VK_HOME => {
                    self.a.home_y = 0;
                    self.redraw()
                }
                VK_END => {
                    self.a.home_y = self.a.scroll_max();
                    self.redraw()
                }
                VK_DOWN | VK_UP | VK_NEXT | VK_PRIOR => {
                    let p = if matches!(key, VK_UP | VK_PRIOR) {
                        -1
                    } else {
                        1
                    };
                    let amt = if matches!(key, VK_UP | VK_DOWN) {
                        self.a.history_metrics().stride
                    } else {
                        (self.a.area().h - self.a.d(12)).max(self.a.history_metrics().stride)
                    };
                    self.a.home_y = (self.a.home_y + p * amt).clamp(0, self.a.scroll_max());
                    self.redraw();
                }
                _ => return false,
            }
            return true;
        }
        let act = match key {
            VK_L if !shift && self.a.panel != Panel::Password => {
                if msg.lParam & shortcuts::WAS_DOWN != 0 || self.drag.is_some() {
                    return true;
                }
                if ctrl {
                    if self.a.controls_hidden {
                        self.execute(ToggleControls);
                    }
                    PageLayout
                } else {
                    TogglePair
                }
            }
            VK_F if !ctrl && !shift && self.a.is_epub() && self.a.panel != Panel::Password => {
                if msg.lParam & shortcuts::WAS_DOWN != 0 {
                    return true;
                }
                Font
            }
            VK_V if !ctrl && !shift && self.a.panel != Panel::Password => {
                if msg.lParam & shortcuts::WAS_DOWN != 0 {
                    return true;
                }
                TextMode
            }
            VK_C if ctrl && !shift && self.a.panel != Panel::Password => {
                if let Some(b) = &mut self.a.book
                    && b.selection.is_some()
                {
                    if msg.lParam & shortcuts::WAS_DOWN == 0 {
                        self.copy_sequence = GetClipboardSequenceNumber();
                        b.copy_selection();
                        self.refresh();
                    }
                    return true;
                }
                return false;
            }
            VK_TAB if !ctrl && !shift && self.a.panel != Panel::Password => {
                if msg.lParam & shortcuts::WAS_DOWN != 0 || self.drag.is_some() {
                    return true;
                }
                ToggleControls
            }
            VK_OEM_PLUS | VK_ADD => Plus,
            VK_OEM_MINUS | VK_SUBTRACT => Minus,
            VK_0 | VK_NUMPAD0 if ctrl => FitPage,
            VK_1 | VK_NUMPAD1 if ctrl => Actual,
            VK_2 | VK_NUMPAD2 if ctrl => FitWidth,
            VK_R if !ctrl => Rotate,
            VK_LEFT | VK_RIGHT => self.a.arrow(key == VK_RIGHT),
            VK_HOME => Jump(0),
            VK_END => End,
            VK_PRIOR | VK_NEXT | VK_SPACE | VK_UP | VK_DOWN => {
                let dir = if matches!(key, VK_PRIOR | VK_UP) || key == VK_SPACE && shift {
                    -1
                } else {
                    1
                };
                let short = !self.a.is_epub() && matches!(key, VK_UP | VK_DOWN);
                self.a.change(|v| {
                    if v.zoom == history::Zoom::Page && !short {
                        v.turn(dir as i32)
                    } else {
                        let step = if short {
                            (48. * v.dpi) as i64
                        } else {
                            (v.area.h as f64 * 0.92) as i64
                        };
                        v.scroll(v.y + dir * step, v.pan)
                    }
                });
                self.refresh();
                return true;
            }
            _ => return false,
        };
        self.execute(act);
        true
    }
    unsafe fn drag(&mut self, x: i32, y: i32) {
        let Some(drag) = self.drag else { return };
        match drag {
            Drag::Picture(sx, sy) => {
                let area = crate::picture::area(&self.a);
                if let Some(pic) = self.a.picture_mut() {
                    let delta = (x - sx, y - sy);
                    self.drag = Some(Drag::Picture(x, y));
                    if delta != (0, 0) {
                        pic.pan(area, delta.0, delta.1);
                        self.redraw();
                    }
                }
                return;
            }
            Drag::Text => {
                if let Some(b) = self.a.book.as_mut()
                    && b.selection.is_some()
                {
                    b.select_at(x, y, false);
                    let area = b.view.area;
                    if y < area.y || y >= area.bottom() {
                        SetTimer(self.hwnd, SELECT_SCROLL, 32, None);
                    } else {
                        KillTimer(self.hwnd, SELECT_SCROLL);
                    }
                    self.redraw();
                }
                return;
            }
            Drag::Pan(sx, sy, px, py) => {
                if self.a.pan_to(py + i64::from(sy - y), px + sx - x) {
                    self.redraw();
                }
                return;
            }
            Drag::Thumb(offset) => {
                let rail = self.layout.rect(Action::Track);
                let thumb = self.layout.rect(Action::Thumb);
                let f =
                    ((y - rail.y - offset) as f64 / (rail.h - thumb.h).max(1) as f64).clamp(0., 1.);
                let epub = self.a.is_epub();
                self.a.change(|v| {
                    if epub {
                        v.go((f * (v.pages.len() - 1) as f64).round() as usize)
                    } else {
                        v.scroll((v.max_y as f64 * f).round() as i64, v.pan)
                    }
                });
            }
            Drag::Progress => {
                let r = self.layout.rect(Action::Progress);
                let f = ((x - r.x) as f64 / r.w.max(1) as f64).clamp(0., 1.);
                self.a.change(|v| v.seek(f));
            }
            Drag::Home | Drag::Toc => {
                let toc = matches!(drag, Drag::Toc);
                let rail = self.layout.rect(if toc {
                    Action::TocTrack
                } else {
                    Action::HomeTrack
                });
                let f = ((y - rail.y) as f64 / rail.h.max(1) as f64).clamp(0., 1.);
                if toc {
                    self.a.toc_y = (self.a.toc_max() as f64 * f) as i32
                } else {
                    self.a.home_y = (self.a.scroll_max() as f64 * f) as i32
                }
            }
        }
        self.refresh()
    }
    unsafe fn press(&mut self, x: i32, y: i32) {
        let action = self.layout.at(x, y);
        if let Some(s) = self.a.settings.as_mut() {
            s.focus = None;
            if !matches!(action, Action::Setting(_) | Action::Cancel) {
                return;
            }
        }
        if !matches!(action, Action::Plus | Action::Minus) {
            self.stop_motion();
        }
        self.pressed = action;
        if action == Action::Canvas
            && let Some(b) = &self.a.book
            && b.view.layout.paired
        {
            let previous = b.view.current();
            self.a.change(|v| v.focus_at(x, y));
            if self
                .a
                .book
                .as_ref()
                .is_some_and(|b| b.view.current() != previous)
            {
                self.refresh();
            }
        }
        if self.a.panel == Panel::Search && matches!(action, Action::Canvas | Action::Select(_)) {
            SetFocus(self.hwnd);
        }
        if matches!(action, Action::Progress | Action::Track | Action::Thumb)
            && let Some(b) = &mut self.a.book
        {
            b.begin_seek();
        }
        self.drag = match action {
            Action::PictureArea => Some(Drag::Picture(x, y)),
            Action::Canvas
                if self.a.book.as_ref().is_some_and(|b| b.selection.is_some())
                    && self.a.panel != Panel::Password =>
            {
                SetFocus(self.hwnd);
                self.a.notice.clear();
                self.a.book.as_mut().unwrap().select_at(x, y, true);
                Some(Drag::Text)
            }
            Action::Canvas => self
                .a
                .book
                .as_ref()
                .map(|b| Drag::Pan(x, y, b.view.pan, b.view.y)),
            Action::Thumb => Some(Drag::Thumb(y - self.layout.rect(Action::Thumb).y)),
            Action::Track => Some(Drag::Thumb(self.layout.rect(Action::Thumb).h / 2)),
            Action::Progress => Some(Drag::Progress),
            Action::HomeTrack => Some(Drag::Home),
            Action::TocTrack => Some(Drag::Toc),
            _ => None,
        };
        SetCapture(self.hwnd);
        if self.drag.is_some() {
            self.drag(x, y)
        }
    }
    // Use Windows' one-shot hover notification only on controls that have a hint.
    // The document area and a stationary pointer never start a refresh loop.
    unsafe fn track(&self, flags: TRACKMOUSEEVENT_FLAGS) -> bool {
        let mut event = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: flags,
            hwndTrack: self.hwnd,
            dwHoverTime: 450,
        };
        TrackMouseEvent(&mut event) != 0
    }
    unsafe fn dismiss_tip(&mut self) {
        if self.pending_tip.take().is_some() {
            self.track(TME_CANCEL | TME_HOVER);
        }
        if self.tip.take().is_some() {
            self.redraw();
        }
    }
    unsafe fn motion(&mut self, x: i32, y: i32) {
        if self.drag.is_some() {
            self.drag(x, y);
            return;
        }
        let a = self.layout.at(x, y);
        if self.a.hover != a {
            self.a.hover = a;
            self.redraw()
        }
        if !self.tracking {
            self.tracking = self.track(TME_LEAVE);
        }
        let target = tooltip::Target::at(&self.a, &self.layout, x, y);
        if target != self.tip.or(self.pending_tip) {
            self.dismiss_tip();
            if target.is_some()
                && self.tracking
                && self.pressed == Action::None
                && GetCapture() != self.hwnd
                && GetForegroundWindow() == self.hwnd
                && self.track(TME_HOVER)
            {
                self.pending_tip = target;
            }
        }
    }
    unsafe fn update_cursor(&self) {
        let mut pt: POINT = zeroed();
        if GetCursorPos(&mut pt) == 0 || WindowFromPoint(pt) != self.hwnd {
            return;
        }
        ScreenToClient(self.hwnd, &mut pt);
        let id = match self.layout.at(pt.x, pt.y) {
            Action::Canvas
                if self.a.book.as_ref().is_some_and(|b| b.selection.is_some())
                    && self.a.panel != Panel::Password =>
            {
                IDC_IBEAM
            }
            Action::PictureArea => IDC_HAND,
            Action::None | Action::Canvas | Action::Thumb | Action::Track => IDC_ARROW,
            _ => IDC_HAND,
        };
        SetCursor(LoadCursorW(null_mut(), id));
    }
    unsafe fn message(&mut self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let hwnd = self.hwnd;
        if matches!(
            msg,
            WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_XBUTTONDOWN
                | WM_NCLBUTTONDOWN
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
                | WM_MOUSELEAVE
                | WM_CAPTURECHANGED
                | WM_CANCELMODE
                | WM_DROPFILES
                | WM_KILLFOCUS
                | WM_ACTIVATE
                | WM_ENTERSIZEMOVE
        ) {
            self.dismiss_tip();
        }
        if matches!(
            msg,
            WM_KILLFOCUS | WM_ENTERSIZEMOVE | WM_CANCELMODE | WM_QUERYENDSESSION
        ) {
            self.stop_motion();
        }
        match msg {
            WM_SETTINGCHANGE => {
                self.animate = animations_enabled();
                let old = self.a.dark;
                self.a.system_theme(windows_dark());
                if old != self.a.dark {
                    self.theme();
                    self.refresh();
                }
                if !self.animate {
                    self.end_slide();
                    self.redraw();
                    self.stop_motion();
                }
                return None;
            }
            WM_ACTIVATE
                if (w & 0xffff) != 0
                    && self.a.book.is_some()
                    && self.a.panel == Panel::None
                    && self.a.picture().is_none() =>
            {
                self.a.refresh_bookmarks();
                self.refresh();
                return None;
            }
            WM_ACTIVATE if (w & 0xffff) == 0 && self.a.panel == Panel::Layout => {
                self.execute(Action::Cancel);
                return None;
            }
            WM_COMMAND
                if (w >> 16) as u32 == EN_CHANGE
                    && l as HWND == self.edit
                    && self.edit_mode == Panel::Filter =>
            {
                let mut buf = [0; 258];
                let n = GetWindowTextW(self.edit, buf.as_mut_ptr(), buf.len() as i32);
                self.a
                    .set_query(String::from_utf16_lossy(&buf[..n as usize]));
                self.redraw()
            }
            WM_PAINT => self.paint(),
            WM_ERASEBKGND => return Some(1),
            WM_SIZE => {
                self.resize();
                self.remember()
            }
            WM_EXITSIZEMOVE => {
                self.remember();
                self.redraw()
            }
            WM_QUERYENDSESSION => return Some(1),
            WM_ENDSESSION if w != 0 => {
                // Never hold up Windows shutdown with a dialog.
                let _ = self.save_on_exit();
                return Some(0);
            }
            WM_DROPFILES => {
                let h = w as HDROP;
                let n = DragQueryFileW(h, 0, null_mut(), 0);
                let mut buf = vec![0u16; (n + 1) as usize];
                let len = DragQueryFileW(h, 0, buf.as_mut_ptr(), n + 1);
                DragFinish(h);
                if len != 0 && self.a.settings.is_none() {
                    self.start(
                        OsString::from_wide(&buf[..len as usize]).into(),
                        String::new(),
                    )
                }
            }
            READY => {
                let was_opening = self.a.opening.is_some();
                let was_finding = self.a.book.as_ref().is_some_and(|b| b.finding);
                if self.a.poll() {
                    if was_opening
                        || (was_finding && !self.a.book.as_ref().is_some_and(|b| b.finding))
                    {
                        self.stop_motion();
                    }
                    self.refresh()
                }
            }
            WM_TIMER if w == MOTION => {
                if let Some(motion) = self.transition {
                    if !motion.step(&mut self.a, Instant::now()) {
                        self.stop_motion();
                    }
                    self.redraw();
                }
            }
            WM_TIMER if w == DRAWER => {
                if let (Some(start), Some(s)) = (self.slide_start, self.a.settings.as_mut()) {
                    let t = (start.elapsed().as_secs_f64() / 0.16).min(1.);
                    s.slide = 1. - (1. - t).powi(3);
                    if t >= 1. {
                        self.end_slide();
                    }
                    self.redraw();
                } else {
                    self.end_slide();
                }
            }
            WM_TIMER if w == CHECKPOINT && self.checkpoint_ms != 0 => {
                let previous_error = self.a.write_error;
                self.a.save();
                if previous_error != self.a.write_error {
                    self.redraw();
                }
            }
            WM_TIMER if w == FLASH => {
                KillTimer(hwnd, FLASH);
                self.a.notice.clear();
                self.redraw()
            }
            WM_TIMER if w == SELECT_SCROLL => {
                let mut pt = zeroed();
                GetCursorPos(&mut pt);
                ScreenToClient(hwnd, &mut pt);
                let area = self.a.area();
                let extra = pt.y - pt.y.clamp(area.y, area.bottom() - 1);
                if extra == 0
                    || !matches!(self.drag, Some(Drag::Text))
                    || self.a.book.as_ref().is_none_or(|b| {
                        b.selection.is_none()
                            || (extra < 0 && b.view.y == 0)
                            || (extra > 0 && b.view.y == b.view.max_y)
                    })
                {
                    KillTimer(hwnd, SELECT_SCROLL);
                } else {
                    let dy = extra.signum() * (self.a.d(6) + extra.abs().min(self.a.d(54)));
                    self.a.change(|v| v.scroll(v.y + i64::from(dy), v.pan));
                    if let Some(b) = &mut self.a.book {
                        b.select_at(pt.x, pt.y, false);
                    }
                    self.refresh();
                }
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse(l);
                self.press(x, y)
            }
            WM_LBUTTONUP => {
                let (x, y) = mouse(l);
                if matches!(self.drag, Some(Drag::Pan(..) | Drag::Picture(..))) {
                    self.drag(x, y);
                }
                if matches!(self.drag, Some(Drag::Text)) {
                    KillTimer(hwnd, SELECT_SCROLL);
                    if let Some(b) = &mut self.a.book {
                        b.select_at(x, y, false);
                    }
                    self.redraw();
                }
                if let Some(b) = &mut self.a.book {
                    b.finish_seek();
                }
                let act = self.pressed;
                let click =
                    self.drag.is_none() && act != Action::None && act == self.layout.at(x, y);
                self.drag = None;
                self.pressed = Action::None;
                ReleaseCapture();
                if click {
                    self.execute(act)
                }
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                if let Some(b) = &mut self.a.book {
                    b.finish_seek();
                }
                KillTimer(hwnd, SELECT_SCROLL);
                self.drag = None;
                self.pressed = Action::None
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse(l);
                self.motion(x, y)
            }
            WM_MOUSEHOVER => {
                let (x, y) = mouse(l);
                if let Some(t) = self.pending_tip.take()
                    && self.drag.is_none()
                    && self.pressed == Action::None
                    && GetForegroundWindow() == hwnd
                    && Some(t) == tooltip::Target::at(&self.a, &self.layout, x, y)
                    && self.a.hover == t.action
                {
                    self.tip = Some(t);
                    self.redraw();
                }
            }
            WM_MOUSELEAVE => {
                self.a.hover = Action::None;
                self.tracking = false;
                self.redraw()
            }
            WM_SETCURSOR if (l & 0xffff) == HTCLIENT as isize => {
                self.update_cursor();
                return Some(1);
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                if !matches!(
                    self.a.panel,
                    Panel::Help | Panel::Clear | Panel::Password | Panel::Layout | Panel::Settings
                ) {
                    let (x, y) = mouse(l);
                    let mut pt = POINT { x, y };
                    ScreenToClient(hwnd, &mut pt);
                    let tilt = msg == WM_MOUSEHWHEEL;
                    let notches = ((w >> 16) as i16 as f64) / 120.;
                    self.wheel(
                        pt.x,
                        pt.y,
                        notches * if tilt { 3. } else { -3. },
                        tilt || w & 4 != 0,
                        w & 8 != 0,
                    );
                    if let Some(b) = &mut self.a.book {
                        match self.drag {
                            Some(Drag::Text) => b.select_at(pt.x, pt.y, false),
                            Some(Drag::Pan(..)) => {
                                self.drag = Some(Drag::Pan(pt.x, pt.y, b.view.pan, b.view.y));
                            }
                            _ => (),
                        }
                    }
                    if self.a.hover != Action::Canvas {
                        self.a.hover = Action::None;
                    }
                    self.refresh();
                }
            }
            _ => return None,
        }
        Some(0)
    }
}
thread_local! {static HOST:RefCell<Option<Host>>=const{RefCell::new(None)};}
fn with_host<T>(f: impl FnOnce(&mut Host) -> T) -> Option<T> {
    HOST.with(|h| h.try_borrow_mut().ok()?.as_mut().map(f))
}
unsafe fn close_warning(hwnd: HWND, reason: &str) -> i32 {
    use windows_sys::Win32::UI::Controls::*;
    let title = wide(TITLE);
    let message = wide(reason);
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: IDRETRY,
            pszButtonText: w!("重试保存并关闭"),
        },
        TASKDIALOG_BUTTON {
            nButtonID: IDCANCEL,
            pszButtonText: w!("返回阅读器"),
        },
        TASKDIALOG_BUTTON {
            nButtonID: IDIGNORE,
            pszButtonText: w!("放弃未保存的更改并关闭"),
        },
    ];
    let dialog = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: hwnd,
        pszWindowTitle: title.as_ptr(),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: message.as_ptr(),
        pszContent: w!("请检查程序目录的写入权限、磁盘空间和文件内容。已有文件已保留。"),
        dwFlags: TDF_USE_COMMAND_LINKS
            | TDF_ALLOW_DIALOG_CANCELLATION
            | TDF_POSITION_RELATIVE_TO_WINDOW,
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDRETRY,
        ..zeroed()
    };
    let mut choice = IDCANCEL;
    if TaskDialogIndirect(&dialog, &mut choice, null_mut(), null_mut()) < 0 {
        let detail = wide(&format!(
            "{reason}。\n是否重试保存？选择“否”将放弃未保存的更改并关闭，选择“取消”返回阅读器。"
        ));
        return match MessageBoxW(
            hwnd,
            detail.as_ptr(),
            title.as_ptr(),
            MB_YESNOCANCEL | MB_ICONWARNING,
        ) {
            IDYES => IDRETRY,
            IDNO => IDIGNORE,
            _ => IDCANCEL,
        };
    }
    choice
}
unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            // Release the mutable Host borrow before the dialog pumps messages.
            loop {
                let Some(error) = with_host(|h| h.save_on_exit()) else {
                    return 0;
                };
                let Some(reason) = error else { break };
                match close_warning(hwnd, reason) {
                    IDRETRY => continue,
                    IDIGNORE => break,
                    _ => {
                        with_host(|h| h.redraw());
                        return 0;
                    }
                }
            }
            return DefWindowProcW(hwnd, msg, w, l);
        }
        WM_DESTROY => {
            KillTimer(hwnd, CHECKPOINT);
            PostQuitMessage(0);
            return 0;
        }
        WM_GETMINMAXINFO => {
            let size = GetDpiForWindow(hwnd).max(96) as i32;
            let info = &mut *(l as *mut MINMAXINFO);
            info.ptMinTrackSize.x = 540 * size / 96;
            info.ptMinTrackSize.y = 390 * size / 96;
            return 0;
        }
        WM_DPICHANGED => {
            let r = bounds(*(l as *const RECT));
            SetWindowPos(
                hwnd,
                null_mut(),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            with_host(|h| h.resize());
            return 0;
        }
        // File dialogs pump a nested message loop. Enter it without a mutable
        // host borrow so painting, timers and PDF callbacks remain available.
        COLORPICK => {
            if let Some(Some(current)) = with_host(|h| {
                h.a.settings
                    .as_ref()
                    .map(|_| h.a.prefs.paper.unwrap_or(0xfff9ed))
            }) && let Some(chosen) = choose_color(hwnd, current)
            {
                with_host(|h| {
                    h.a.setting(Control::Paper(Some(chosen)));
                    h.refresh();
                });
            }
            return 0;
        }
        FONTPICK => {
            if let Some(font) = with_host(|h| h.a.epub_font.clone())
                && let Some(font) = crate::font_dialog::choose(hwnd, font)
            {
                with_host(|h| {
                    h.a.set_font(font);
                    h.refresh();
                });
            }
            return 0;
        }
        PICK => {
            if let Some(path) = choose(hwnd) {
                with_host(|h| h.start(path, String::new()));
            }
            return 0;
        }
        _ => (),
    }
    if let Some(Some(r)) = with_host(|h| h.message(msg, w, l)) {
        return r;
    }
    DefWindowProcW(hwnd, msg, w, l)
}
pub fn run() {
    unsafe {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(_) => return,
        };
        let dir = exe.parent().unwrap();
        let cfg_path = dir.join("config.json");
        let mut cfg = Config::read(&cfg_path);
        let saved = cfg.clone();
        let rc = if cfg.width > 0 {
            rect(bx(
                cfg.x.clamp(-200000, 200000),
                cfg.y.clamp(-200000, 200000),
                cfg.width.clamp(200, 32000),
                cfg.height.clamp(200, 32000),
            ))
        } else {
            rect(bx(0, 0, 1, 1))
        };
        let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let work = bounds(monitor(mon).rcWork);
        let mut dpi = 96;
        let mut yd = 96;
        GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut yd);
        let start = cfg.place(work, dpi.max(96));
        cfg.x = start.x;
        cfg.y = start.y;
        cfg.width = start.w;
        cfg.height = start.h;
        cfg.dpi = dpi.max(96);
        let inst = GetModuleHandleW(null());
        let class = w!("LitoReader.Window.1");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: inst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(inst, 1usize as _),
            lpszClassName: class,
            ..zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            return;
        }
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class,
            wide(TITLE).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | if cfg.maximized { WS_MAXIMIZE } else { 0 },
            start.x,
            start.y,
            start.w,
            start.h,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut app = App::new(dir.join("history.json"), cfg.dark);
        app.load_settings(&cfg, windows_dark());
        let mut state = Host {
            hwnd,
            icons: [null_mut(); 2],
            icon_dpi: 0,
            a: app,
            frame: None,
            layout: Layout::default(),
            fonts: HashMap::new(),
            cfg_path,
            cfg: cfg.clone(),
            saved,
            placement: zeroed(),
            edit: null_mut(),
            edit_mode: Panel::None,
            drag: None,
            transition: None,
            animate: animations_enabled(),
            slide_start: None,
            checkpoint_ms: 0,
            copy_sequence: 0,
            pressed: Action::None,
            tracking: false,
            pending_tip: None,
            tip: None,
            caption: TITLE.into(),
            need_redraw: true,
        };
        state.update_icons(GetDpiForWindow(hwnd).max(96));
        HOST.with(|h| *h.borrow_mut() = Some(state));
        // A fixed interval also protects long, uninterrupted scroll sessions.
        // Neither the renderer nor input handlers reset the clock.
        with_host(|h| h.update_checkpoint());
        DragAcceptFiles(hwnd, 1);
        // Opening from Explorer starts in the hidden window at its final size.
        // Continue processing READY messages normally instead of blocking on I/O.
        with_host(|h| {
            h.theme();
            h.resize();
            if let Some(path) = std::env::args_os().nth(1) {
                h.start(path.into(), String::new());
            }
        });
        let reveal = || {
            ShowWindow(
                hwnd,
                if cfg.maximized {
                    SW_SHOWMAXIMIZED
                } else {
                    SW_SHOWNORMAL
                },
            );
            with_host(|h| {
                if !h.edit.is_null() {
                    SetFocus(h.edit);
                }
            });
            UpdateWindow(hwnd);
        };
        let mut waiting = with_host(|h| h.a.opening.is_some()).unwrap_or(false)
            && SetTimer(hwnd, STARTUP, 120, None) != 0;
        if !waiting {
            reveal();
        }
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN)
                && with_host(|h| {
                    let edit = msg.hwnd == h.edit && !h.edit.is_null();
                    (edit || msg.hwnd == h.hwnd) && h.key(&msg, edit)
                })
                .unwrap_or(false)
            {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if waiting
                && msg.hwnd == hwnd
                && ((msg.message == WM_TIMER && msg.wParam == STARTUP)
                    || (msg.message == READY
                        && with_host(|h| h.a.first_frame_ready()).unwrap_or(true)))
            {
                waiting = false;
                KillTimer(hwnd, STARTUP);
                reveal();
            }
        }
        HOST.with(|h| {
            h.borrow_mut().take();
        });
    }
}
