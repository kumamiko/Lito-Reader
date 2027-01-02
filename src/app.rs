use crate::raster::Raster;
use crate::{
    epub::{self, ReaderFont, Spec},
    find::{Hit, Lookup},
    history::*,
    pdf::{self, Chapter, Event, Task, Worker},
    selection::Selection,
    view::*,
};
use std::{collections::VecDeque, path::PathBuf};
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Pdf,
    Epub,
}
pub const TITLE: &str = "Lito Reader";
pub const COPIED: &str = "已复制所选文字";
pub const CACHE: usize = 20 * 1024 * 1024;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Action {
    #[default]
    None,
    Open,
    History,
    Format(Filter),
    ResetFilter,
    ClearQuery,
    Font,
    Theme,
    Settings,
    Setting(crate::settings::Control),
    Help,
    Full,
    ToggleControls,
    PageLayout,
    TogglePair,
    Pair(bool),
    Cover,
    WideAlone,
    Original(bool),
    Direction(bool),
    TextMode,
    Sidebar,
    SidebarTab(bool),
    ToggleBookmark,
    OpenBookmark(u64),
    RenameBookmark(u64),
    DeleteBookmark(u64),
    Back,
    Forward,
    End,
    Find,
    Go,
    Prev,
    Next,
    Minus,
    Plus,
    Actual,
    FitWidth,
    FitPage,
    Rotate,
    Book(usize),
    Remove(usize),
    Clear,
    Confirm,
    Cancel,
    Jump(usize),
    Select(usize),
    Submit,
    Backward,
    Canvas,
    Illustration(usize),
    PictureArea,
    PictureBackdrop,
    Thumb,
    Track,
    Progress,
    HomeTrack,
    TocTrack,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    None,
    Search,
    Filter,
    Page,
    Password,
    Rename(u64),
    Help,
    Clear,
    Settings,
    Layout,
}
impl Panel {
    pub fn edit(self) -> bool {
        matches!(
            self,
            Self::Filter | Self::Search | Self::Page | Self::Password | Self::Rename(_)
        )
    }
}
pub struct Book {
    pub marks: crate::bookmarks::Bookmarks,
    pub navigation: crate::bookmarks::Navigation,
    pub layout: ReadingLayout,
    progress_us: u64,
    // Last snapshot handed to the history queue for this open document.
    // Failed writes stay queued there until a later checkpoint succeeds.
    last_record: Option<Entry>,
    pub epub: Option<epub::Map>,
    pub picture: Option<crate::picture::Picture>,
    picture_id: u64,
    pub requested: Option<Spec>,
    pub(crate) paper: Option<u32>,
    // On cancel, repagination of the previous font may still be in flight.
    pub(crate) restoring: Option<Box<Entry>>,
    pub worker: Worker,
    pub path: PathBuf,
    pub view: View,
    pub toc: Vec<Chapter>,
    pub(crate) selected_chapter: Option<usize>,
    pub tiles: Vec<Tile>,
    ahead: Vec<Tile>,
    pub cache: VecDeque<(Tile, Option<Raster>)>,
    pub used: usize,
    pub hit: Option<Hit>,
    pub needle: String,
    pub serial: u64,
    pub finding: bool,
    pub selection: Option<Selection>,
}
impl Book {
    pub fn sync_text(&mut self) {
        if self.requested.is_some() {
            return;
        }
        if let Some(s) = &mut self.selection
            && let Some(wanted) = s.requests(&self.view)
        {
            let _ = self.worker.tx.send(Task::Text(wanted));
        }
    }
    pub fn copy_selection(&mut self) {
        if let Some(s) = &mut self.selection {
            s.request_copy();
            self.sync_text();
        }
    }
    pub fn select_at(&mut self, x: i32, y: i32, start: bool) {
        if let Some(s) = &mut self.selection {
            if start {
                s.begin(&self.view, x, y)
            } else {
                s.extend(&self.view, x, y)
            }
        }
    }
    // Prefer discarding off-screen tiles and areas that have already sharpened.
    fn preview_pixels(&self, old: Tile) -> i64 {
        if old.rot != self.view.rot || !self.view.visible().contains(&old.page) {
            return 0;
        }
        let r = self.view.rect(old.page);
        let clip = old.projected(r).intersect(self.view.area);
        let mut needed = 0;
        for &tile in &self.tiles {
            if tile.page == old.page && !self.cache.iter().any(|(key, _)| *key == tile) {
                let part = clip.intersect(tile.projected(r));
                needed += i64::from(part.w) * i64::from(part.h);
            }
        }
        needed
    }
    fn trim(&mut self) {
        // Large windows can already require more than CACHE just for the
        // current viewport. Reuse that budget as the old tiles are replaced.
        let limit = CACHE.max(self.tiles.iter().map(|t| t.bytes()).sum());
        while self.used > limit {
            let mut victim = None;
            let mut fewest = i64::MAX;
            for (i, (key, _)) in self.cache.iter().enumerate().rev() {
                if self.tiles.contains(key) {
                    continue;
                }
                let needed = self.preview_pixels(*key);
                if needed < fewest {
                    fewest = needed;
                    victim = Some(i);
                    if needed == 0 {
                        break;
                    }
                }
            }
            let Some(i) = victim else {
                break;
            };
            let (key, bmp) = self.cache.remove(i).unwrap();
            if bmp.is_some() {
                self.used -= key.bytes();
            }
        }
        while self.cache.len() > 256 && self.cache.back().is_some_and(|x| x.1.is_none()) {
            self.cache.pop_back();
        }
    }
    pub fn refresh(&mut self) {
        self.refresh_for(false, None);
    }
    fn refresh_for(&mut self, defer: bool, movement: Option<(i32, i64)>) {
        if let Some(index) = self.selected_chapter
            && self
                .toc
                .get(index)
                .is_none_or(|c| c.page != self.view.current())
        {
            self.selected_chapter = None;
        }
        if let Some(map) = &mut self.epub {
            map.moved(self.view.current());
        }
        if self.requested.is_some() {
            return;
        }
        self.sync_text();
        let tiles = self.view.tiles();
        let mut ahead = vec![];
        if let Some((dx, dy)) = movement {
            let mut budget = CACHE.saturating_sub(tiles.iter().map(|t| t.bytes()).sum());
            for t in self.view.ahead(dx, dy) {
                if t.bytes() <= budget && !tiles.contains(&t) {
                    ahead.push(t);
                    budget -= t.bytes();
                    if ahead.len() == 2 {
                        break;
                    }
                }
            }
        }
        if tiles == self.tiles && ahead == self.ahead {
            return;
        }
        self.tiles = tiles;
        self.ahead = ahead;
        let mut want = Vec::new();
        for &t in self.tiles.iter().chain(&self.ahead) {
            if let Some(i) = self.cache.iter().position(|a| a.0 == t) {
                let item = self.cache.remove(i).unwrap();
                self.cache.push_front(item)
            } else {
                want.push(t)
            }
        }
        // Do not evict a visible preview before the replacement has arrived.
        if want.is_empty() {
            self.trim();
        }
        let _ = self.worker.tx.send(Task::Draw {
            tiles: want,
            defer,
            paper: self.paper,
        });
    }
    fn image(&mut self, t: Tile, pic: Option<Raster>) -> bool {
        let visible = self.tiles.contains(&t);
        if (!visible && !self.ahead.contains(&t)) || self.cache.iter().any(|v| v.0 == t) {
            return false;
        }
        if pic.is_some() {
            self.used += t.bytes()
        }
        self.cache.push_front((t, pic));
        self.trim();
        visible
    }
    pub(crate) fn touch_progress(&mut self) {
        self.progress_us = progress_time(self.progress_us);
    }
    pub(crate) fn stable_record(&self) -> Entry {
        if let Some(saved) = &self.restoring
            && self.requested.is_some()
            && saved.progress_us == self.progress_us
        {
            return (**saved).clone();
        }
        self.record()
    }
    // Keep the cache at its normal size. Only the settings preview needs
    // unmodified PDF tiles once a user starts trying different colors.
    fn update_paper(&mut self, desired: Option<u32>, preview: bool) {
        if self.paper == desired {
            return;
        }
        let next = if self.epub.is_none() && preview {
            None
        } else {
            desired
        };
        if self.paper == next {
            return;
        }
        if self.epub.is_none()
            && self.paper.is_none()
            && let Some(color) = next
        {
            // Applying the preview tints the existing tiles once in place.
            let map = crate::settings::PaperMap::new(color);
            for (_, tile) in &mut self.cache {
                if let Some(tile) = tile {
                    map.recolor(tile.pixels_mut());
                }
            }
        } else {
            self.cache.clear();
            self.used = 0;
        }
        self.paper = next;
        self.tiles.clear();
        self.ahead.clear();
    }
    pub fn record(&self) -> Entry {
        Entry {
            path: self.path.clone(),
            layout: self.layout,
            epub_offset: self.epub.as_ref().map(|m| m.offset(self.view.current())),
            pages: self.view.pages.len(),
            updated: now(),
            progress_us: self.progress_us,
            position: self.view.position(),
            progress: (self.view.progress() * 100.).round() / 100.,
        }
    }
    pub fn current_chapter(&self) -> Option<usize> {
        let page = self.view.current();
        if self.toc.is_empty() {
            return Some(page);
        }
        self.selected_chapter
            .or_else(|| self.toc.iter().rposition(|c| c.page <= page))
    }
    fn select_chapter(&mut self, index: usize) {
        // A row identifies a chapter, not a page. Only the fallback list is 1:1.
        let Some(chapter) = self.toc.get(index) else {
            if self.toc.is_empty() && index < self.view.pages.len() {
                self.view.go(index);
            }
            return;
        };
        let page = chapter.page;
        self.selected_chapter = Some(index);
        self.view.go(page);
        match chapter.destination {
            pdf::Destination::Epub(offset) => {
                // Preserve the exact fragment even when a resize is already
                // paginating the document at a different column width.
                if let Some(map) = &mut self.epub {
                    map.restore(offset);
                }
            }
            pdf::Destination::Pdf(point) => {
                let v = &mut self.view;
                let (w, h) = v.dims[page];
                let p = pdf::turn(v.rot, w, h) * point;
                let (rw, rh) = if v.rot % 2 == 0 { (w, h) } else { (h, w) };
                let r = v.rect(page);
                let x = r.x + ((p.x / rw).clamp(0., 1.) * r.w as f64).round() as i32;
                let y = ((p.y / rh).clamp(0., 1.) * r.h as f64).round() as i32;
                let margin = (14. * v.dpi).round() as i32;
                // Keep a fully visible page in place. Scroll large pages just
                // far enough to put the heading near the top of the viewport.
                let dy = y.min((r.h + 2 * margin - v.area.h).max(0));
                let dx = if x < v.area.x || x >= v.area.right() {
                    x - v.area.x - v.area.w / 2
                } else {
                    0
                };
                v.scroll(v.y + i64::from(dy), v.pan + dx);
                v.focus_page(page);
            }
            pdf::Destination::Page => (),
        }
    }
    pub fn hit_rects(&self) -> Vec<Box2> {
        let Some(h) = &self.hit else { return vec![] };
        let page = self.view.rect(h.page);
        let (w, height) = self.view.dims[h.page];
        let (rw, rh) = if self.view.rot % 2 == 0 {
            (w, height)
        } else {
            (height, w)
        };
        let t = pdf::turn(self.view.rot, w, height);
        h.boxes
            .iter()
            .map(|b| {
                let r = t.transform_rect_bbox(*b);
                let sx = page.w as f64 / rw;
                let sy = page.h as f64 / rh;
                let x = (sx * r.x0).clamp(0., page.w as f64) as i32;
                let y = (sy * r.y0).clamp(0., page.h as f64) as i32;
                bx(
                    page.x + x,
                    page.y + y,
                    (sx * r.width()).clamp(2., page.w as f64) as i32,
                    (sy * r.height()).clamp(2., page.h as f64) as i32,
                )
            })
            .collect()
    }
}
pub struct Pending {
    pub path: PathBuf,
    pub worker: Worker,
    pub retry: bool,
}
// Vertical positions relative to the scrollable part of the history page.
// Painting, keyboard stepping and the scrollbar share the same rounded sizes.
pub struct HistoryMetrics {
    pub card_top: i32,
    pub card_height: i32,
    pub heading_top: i32,
    pub list_top: i32,
    pub row_height: i32,
    pub stride: i32,
}
pub struct App {
    pub epub_font: ReaderFont,
    pub prefs: crate::settings::Preferences,
    pub system_dark: bool,
    pub settings: Option<Box<crate::settings::Session>>,
    pub filter: Filter,
    pub query: String,
    wheel_delta: f64,
    pub lib: Library,
    pub book: Option<Book>,
    pub opening: Option<Pending>,
    pub locked: Option<PathBuf>,
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    pub dark: bool,
    pub full: bool,
    pub controls_hidden: bool,
    window_controls_hidden: bool,
    pub sidebar: bool,
    pub show_marks: bool,
    pub toc_y: i32,
    pub home_y: i32,
    pub hover: Action,
    pub layout_cursor: usize,
    pub panel: Panel,
    pub notice: String,
    pub write_error: bool,
}
impl App {
    pub fn new(path: PathBuf, dark: bool) -> Self {
        Self {
            lib: Library::new(path),
            epub_font: ReaderFont::default(),
            prefs: Default::default(),
            system_dark: false,
            settings: None,
            filter: Filter::All,
            query: String::new(),
            wheel_delta: 0.,
            book: None,
            opening: None,
            locked: None,
            w: 1024,
            h: 788,
            scale: 1.,
            dark,
            full: false,
            controls_hidden: false,
            window_controls_hidden: false,
            sidebar: false,
            show_marks: false,
            toc_y: 0,
            home_y: 0,
            hover: Action::None,
            layout_cursor: 0,
            panel: Panel::None,
            notice: String::new(),
            write_error: false,
        }
    }
    pub fn d(&self, n: i32) -> i32 {
        (n as f64 * self.scale).round() as i32
    }
    // Called alongside the native style change, before resizing the viewport.
    // Tab in fullscreen must not change the previous window's layout.
    pub fn set_fullscreen(&mut self, full: bool) {
        if self.full == full {
            return;
        }
        self.full = full;
        if full {
            self.window_controls_hidden = self.controls_hidden;
            self.controls_hidden = true;
        } else {
            self.controls_hidden = self.window_controls_hidden;
        }
        self.hover = Action::None;
    }
    pub fn is_epub(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.epub.is_some())
    }
    pub fn picture(&self) -> Option<&crate::picture::Picture> {
        self.book.as_ref()?.picture.as_ref()
    }
    pub fn picture_mut(&mut self) -> Option<&mut crate::picture::Picture> {
        self.book.as_mut()?.picture.as_mut()
    }
    pub fn first_frame_ready(&self) -> bool {
        // A password prompt or an error must be shown as soon as it arrives.
        self.opening.is_none()
            && self.book.as_ref().is_none_or(|b| {
                b.requested.is_none()
                    && b.tiles
                        .iter()
                        .all(|t| b.cache.iter().any(|(key, _)| key == t))
            })
    }
    pub fn arrow(&self, right: bool) -> Action {
        if right != self.book.as_ref().is_some_and(|b| b.view.rtl()) {
            Action::Next
        } else {
            Action::Prev
        }
    }
    pub fn set_font(&mut self, font: ReaderFont) {
        self.epub_font = font.checked();
        self.relayout()
    }
    pub fn filtering(&self) -> bool {
        self.filter != Filter::All || !self.query.is_empty()
    }
    pub fn show_filters(&self) -> bool {
        self.filtering() || self.panel == Panel::Filter || !self.lib.data.recent.is_empty()
    }
    pub fn set_query(&mut self, q: String) {
        self.query = q;
        self.home_y = 0;
        self.hover = Action::None;
    }
    pub fn recent_indices(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        self.lib
            .data
            .recent
            .iter()
            .take(if self.filtering() {
                usize::MAX
            } else {
                self.prefs.recent
            })
            .enumerate()
            .filter_map(|(i, e)| {
                let kind = match self.filter {
                    Filter::All => true,
                    Filter::Pdf => e
                        .path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("pdf")),
                    Filter::Epub => epub::is_epub(&e.path),
                };
                (kind && (q.is_empty() || display(&e.path).to_lowercase().contains(&q)))
                    .then_some(i)
            })
            .collect()
    }
    pub fn toolbar_height(&self) -> i32 {
        self.d(36)
    }
    pub fn home_header(&self) -> i32 {
        self.d(48)
    }
    pub fn history_metrics(&self) -> HistoryMetrics {
        let card_top = self.d(16);
        let card_height = self.d(108);
        let heading_top = card_top + card_height + self.d(10);
        let row_height = self.d(52);
        HistoryMetrics {
            card_top,
            card_height,
            heading_top,
            list_top: heading_top + self.d(36),
            row_height,
            stride: row_height + self.d(4),
        }
    }
    fn reading_area(&self) -> Box2 {
        // The first layout is requested before we leave the history screen.
        let top = if self.controls_hidden {
            0
        } else {
            self.toolbar_height()
        };
        bx(0, top, self.w, (self.h - top - self.status()).max(1))
    }
    pub fn bar(&self) -> i32 {
        if self.controls_hidden {
            0
        } else if self.book.is_some() {
            self.toolbar_height()
        } else if self.show_filters() {
            self.home_header() + self.d(40)
        } else {
            self.home_header()
        }
    }
    pub fn status(&self) -> i32 {
        if self.controls_hidden { 0 } else { self.d(29) }
    }
    pub fn side(&self) -> i32 {
        if self.sidebar && !self.controls_hidden && self.book.is_some() {
            self.d(252).min(self.w / 3)
        } else {
            0
        }
    }
    // Reuse the toolbar for transient EPUB input, keeping the same page
    // numbers and search coordinates before and after confirming.
    pub fn inline_editor(&self) -> bool {
        matches!(self.panel, Panel::Rename(_))
            || self.is_epub()
                && (self.panel == Panel::Page
                    || self.panel == Panel::Search && !self.controls_hidden)
    }
    pub fn area(&self) -> Box2 {
        let top = self.bar()
            + if self.panel.edit() && self.panel != Panel::Filter && !self.inline_editor() {
                self.toolbar_height()
            } else {
                0
            };
        bx(
            self.side(),
            top,
            (self.w - self.side()).max(1),
            (self.h - top - self.status()).max(1),
        )
    }
    pub fn scroll_max(&self) -> i32 {
        let list = if self.filtering() {
            self.recent_indices().len()
        } else {
            self.lib.data.recent.len().min(self.prefs.recent)
        };
        if list == 0 {
            return 0;
        }
        let metrics = self.history_metrics();
        let tail = if list == 1 {
            self.d(36)
        } else {
            (list - 1) as i32 * metrics.stride
        };
        (metrics.list_top + tail + self.d(12) - self.area().h).max(0)
    }
    pub fn toc_max(&self) -> i32 {
        self.book.as_ref().map_or(0, |b| {
            if self.show_marks {
                return (b.marks.items.len() as i32 * self.d(52) + self.d(96) - self.area().h)
                    .max(0);
            }
            let n = if b.toc.is_empty() {
                b.view.pages.len()
            } else {
                b.toc.len()
            };
            (n as i32 * self.d(36) + self.d(60) - self.area().h).max(0)
        })
    }
    pub fn resize(&mut self, w: i32, h: i32, s: f64) {
        self.w = w;
        self.h = h;
        self.scale = s;
        self.relayout();
    }
    pub fn relayout(&mut self) {
        let area = self.area();
        self.home_y = self.home_y.clamp(0, self.scroll_max());
        if self.side() > 0 {
            self.toc_y = self.toc_y.clamp(0, self.toc_max());
        }
        if let Some(b) = self.book.as_mut() {
            let resizing = b.epub.is_none()
                && area != b.view.area
                && matches!(b.view.zoom, Zoom::Width | Zoom::Page);
            b.view.resize(area, self.scale);
            b.update_paper(
                self.prefs.background(b.epub.is_some()),
                self.settings.is_some(),
            );
            if let Some(epub) = &b.epub {
                b.view.set_layout(epub.effective(b.layout));
                let spec = Spec::new(area, self.scale, &self.epub_font, self.dark, b.layout)
                    .with_spacing(self.prefs.spacing);
                if b.requested.as_ref().unwrap_or(&epub.spec) != &spec {
                    b.serial += 1;
                    b.hit = None;
                    b.finding = false;
                    if b.worker.tx.send(Task::Reflow(spec.clone())).is_ok() {
                        b.requested = Some(spec);
                    }
                }
            } else {
                b.view.set_layout(b.layout);
            }
            b.refresh_for(resizing, None)
        }
    }
    pub fn panel(&mut self, p: Panel) {
        if self.panel == Panel::Search
            && p != Panel::Search
            && let Some(b) = &mut self.book
        {
            b.serial += 1;
            b.hit = None;
            b.finding = false;
            let _ = b.worker.tx.send(Task::Find(None));
        }
        if p != Panel::Password {
            self.locked = None;
        }
        self.notice.clear();
        self.panel = p;
        self.relayout();
    }
    pub fn save(&mut self) {
        if self.settings.is_some() {
            return;
        }
        // One new visit on open, then compare actual state, ignoring time.
        // A no-op checkpoint does not touch the file or acquire its lock.
        if let Some(b) = &mut self.book {
            let current = b.stable_record();
            if b.last_record
                .as_ref()
                .is_none_or(|old| !old.same_reading(&current))
            {
                b.last_record = Some(current.clone());
                self.lib.edit(Change::Book(current));
            }
        }
        self.write_error = self.lib.flush().is_err();
    }
    pub fn save_on_exit(
        &mut self,
        cfg: &mut Config,
        saved: &mut Config,
        path: &std::path::Path,
    ) -> Option<&'static str> {
        // Always try both files. Retrying a partial failure must not repeat
        // the successful write or overwrite another window's newer settings.
        self.finish_settings(false);
        self.save();
        cfg.preferences = self.prefs;
        if !self.prefs.follow_system {
            cfg.dark = self.dark;
        }
        cfg.epub_font = self.epub_font.clone();
        let config_error = cfg.save_on_exit(path, saved).is_err();
        if !config_error {
            *saved = cfg.clone();
        }
        match (self.write_error, config_error) {
            (false, false) => None,
            (true, false) => Some("阅读历史未保存（history.json）"),
            (false, true) => Some("窗口和阅读设置未保存（config.json）"),
            (true, true) => Some("阅读历史和设置未保存（history.json、config.json）"),
        }
    }
    pub fn open(&mut self, path: PathBuf, password: String, wake: impl Fn() + Send + 'static) {
        if let Some(b) = &mut self.book {
            b.picture = None;
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        self.opening = None;
        if !epub::is_epub(&path)
            && !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
        {
            self.notice = "请选择 PDF 或 EPUB 文件。".into();
            return;
        }
        self.finish_settings(false);
        self.panel(Panel::None);
        let retry = !password.is_empty();
        let spec = Spec::new(
            self.reading_area(),
            self.scale,
            &self.epub_font,
            self.dark,
            self.lib
                .data
                .find(&path)
                .map(|e| e.layout)
                .unwrap_or_default(),
        )
        .with_spacing(self.prefs.spacing);
        match Worker::start(path.clone(), password, spec, wake) {
            Ok(worker) => {
                self.opening = Some(Pending {
                    path,
                    worker,
                    retry,
                })
            }
            Err(_) => self.notice = "无法启动阅读线程。".into(),
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut repaint = false;
        if let Some(p) = self.opening.as_ref()
            && let Ok(e) = p.worker.rx.try_recv()
        {
            repaint = true;
            let p = self.opening.take().unwrap();
            match e {
                Event::Failed(e) => self.notice = e,
                Event::Password => {
                    self.locked = Some(p.path);
                    self.panel(Panel::Password);
                    if p.retry {
                        self.notice = "密码不正确，请重试。".into()
                    }
                }
                Event::Opened(mut info) => {
                    self.save();
                    self.lib.refresh();
                    self.book = None;
                    self.sidebar = false;
                    self.show_marks = false;
                    self.locked = None;
                    self.panel = Panel::None;
                    self.toc_y = 0;
                    self.home_y = 0;
                    self.wheel_delta = 0.;
                    let saved = self.lib.data.find(&p.path);
                    let pos = if let Some(map) = &mut info.epub {
                        map.restore(saved.and_then(|e| e.epub_offset).unwrap_or(0))
                    } else {
                        saved.map(|e| e.position).unwrap_or_else(|| Position {
                            zoom: self.prefs.zoom(),
                            ..Default::default()
                        })
                    };
                    // Use the final reading rectangle before clamping a saved
                    // anchor near the end of the last page.
                    let area = self.reading_area();
                    let layout = saved.map(|e| e.layout).unwrap_or_else(|| {
                        if info.epub.is_some() {
                            ReadingLayout::default()
                        } else {
                            self.prefs.pdf_layout()
                        }
                    });
                    let effective = info.epub.as_ref().map_or(layout, |m| m.effective(layout));
                    let view = View::with_layout(info.dims, area, self.scale, pos, effective);
                    let mut marks = crate::bookmarks::Bookmarks::new(&self.lib.path, &p.path);
                    let fault = marks.reload().err();
                    self.book = Some(Book {
                        last_record: None,
                        progress_us: saved.map_or(0, |entry| entry.progress_us),
                        marks,
                        navigation: Default::default(),
                        layout,
                        worker: p.worker,
                        paper: self.prefs.background(info.epub.is_some()),
                        restoring: None,
                        epub: info.epub,
                        picture: None,
                        picture_id: 0,
                        requested: None,
                        path: p.path,
                        view,
                        toc: info.toc,
                        selected_chapter: None,
                        tiles: vec![],
                        ahead: vec![],
                        cache: VecDeque::new(),
                        used: 0,
                        hit: None,
                        needle: String::new(),
                        serial: 0,
                        finding: false,
                        selection: None,
                    });
                    self.relayout();
                    self.notice = fault.unwrap_or_default().into();
                }
                _ => (),
            }
        }
        if let Some(b) = self.book.as_mut() {
            while let Ok(event) = b.worker.rx.try_recv() {
                if let Event::Image(key, pix, paper) = event {
                    if paper == b.paper {
                        repaint |= b.image(key, pix);
                    }
                    continue;
                }
                repaint = true;
                match event {
                    Event::Opened(info) => {
                        let Some(mut map) = info.epub else { continue };
                        if Some(&map.spec) != b.requested.as_ref() {
                            continue;
                        }
                        let old = b.epub.as_ref().unwrap().offset(b.view.current());
                        let pos = map.restore(old);
                        b.view = View::with_layout(
                            info.dims,
                            b.view.area,
                            self.scale,
                            pos,
                            map.effective(b.layout),
                        );
                        b.toc = info.toc;
                        b.epub = Some(map);
                        b.requested = None;
                        b.restoring = None;
                        b.tiles.clear();
                        b.ahead.clear();
                        b.cache.clear();
                        b.used = 0;
                        b.selection = b.selection.take().map(|_| Selection::default());
                        b.refresh();
                    }
                    Event::BookmarkTitle(id, text) => {
                        if let Err(err) = b.marks.fill_title(id, &text) {
                            self.notice = err.into();
                        }
                    }
                    Event::Picture(id, image) => {
                        if let Some(picture) = &mut b.picture
                            && picture.id == id
                        {
                            if image.is_some() {
                                picture.image = image;
                            } else {
                                b.picture = None;
                                self.notice = "无法显示插图，格式不受支持或文件已损坏。".into();
                            }
                        }
                    }
                    Event::Text(index, page) => {
                        if let Some(s) = &mut b.selection {
                            s.receive(index, page);
                            b.sync_text();
                        }
                    }
                    Event::Failed(e) => {
                        self.notice = e;
                        b.requested = None;
                        b.finding = false;
                    }
                    Event::Found(id, hit) if id == b.serial => {
                        b.finding = false;
                        b.hit = hit.filter(|h| h.page < b.view.pages.len());
                        if let Some(h) = &b.hit {
                            let before = b.location();
                            b.view.go(h.page);
                            if b.epub.is_none()
                                && let Some(r) = b.hit_rects().first()
                            {
                                let a = b.view.area;
                                // Keep an already visible result in its spread, without
                                // centring the gutter or scrolling to the previous row.
                                let dy = if r.y < a.y || r.bottom() > a.bottom() {
                                    r.y - a.y - a.h / 3
                                } else {
                                    0
                                };
                                let dx = if r.x < a.x || r.right() > a.right() {
                                    r.x - a.x + r.w / 2 - a.w / 2
                                } else {
                                    0
                                };
                                b.view.scroll(b.view.y + i64::from(dy), b.view.pan + dx);
                                b.view.focus_page(h.page);
                            }
                            b.refresh();
                            b.remember(before);
                        } else {
                            self.notice = if b.epub.is_some() {
                                "未找到匹配的文字。"
                            } else {
                                "未找到匹配的文字。扫描件需要已有文字层。"
                            }
                            .into()
                        }
                    }
                    _ => (),
                }
            }
        }
        repaint
    }
    pub fn search(&mut self, text: String, back: bool) {
        let Some(b) = self.book.as_mut() else { return };
        if text.trim().is_empty() {
            self.notice = "请输入要查找的文字。".into();
            return;
        }
        self.notice.clear();
        let prev = b.hit.as_ref().filter(|_| text == b.needle);
        b.serial += 1;
        let q = Lookup {
            id: b.serial,
            from: prev.map_or(b.view.current(), |h| h.page),
            after: prev.map(|h| h.index),
            query: text.clone(),
            prev: back,
            step: 0,
        };
        b.needle = text;
        b.finding = true;
        let _ = b.worker.tx.send(Task::Find(Some(q)));
    }
    pub fn pan_to(&mut self, y: i64, x: i32) -> bool {
        let Some(b) = &mut self.book else {
            return false;
        };
        let (px, py) = (b.view.pan, b.view.y);
        b.view.scroll(y, x);
        let (dx, dy) = (b.view.pan - px, b.view.y - py);
        if (dx, dy) == (0, 0) {
            return false;
        }
        let nearby =
            b.epub.is_none() && dy.abs() <= i64::from(b.view.area.h) && dx.abs() <= b.view.area.w;
        b.refresh_for(false, nearby.then_some((dx, dy)));
        b.touch_progress();
        true
    }
    pub fn change(&mut self, f: impl FnOnce(&mut View)) {
        self.change_for(false, f);
    }
    pub fn change_for(&mut self, defer: bool, f: impl FnOnce(&mut View)) {
        if let Some(b) = &mut self.book {
            let before = b.view.position();
            f(&mut b.view);
            b.refresh_for(defer, None);
            if before != b.view.position() {
                b.touch_progress();
            }
        }
    }
    pub fn zoom(&mut self, factor: f64, center: Option<(i32, i32)>) {
        if self.is_epub() {
            let mut font = self.epub_font.clone();
            font.points = if factor > 1. {
                font.points + 1
            } else {
                font.points - 1
            };
            self.set_font(font);
            return;
        }
        self.change_for(center.is_some(), |v| {
            let p = (v.percent() * factor).clamp(10., 800.);
            v.zoom_at(Zoom::Percent((p * 10.).round() / 10.), center)
        })
    }
    pub fn refresh_bookmarks(&mut self) {
        if let Some(b) = &mut self.book {
            if let Err(err) = b.marks.reload() {
                self.notice = err.into();
            }
            self.toc_y = self.toc_y.clamp(0, self.toc_max());
        }
    }
    fn reveal_side_row(&mut self) {
        if self.side() == 0 {
            return;
        }
        if let Some(b) = &self.book {
            let (row, h) = if self.show_marks {
                let location = b.location();
                let i = b.marks.at(location).unwrap_or_else(|| {
                    b.marks
                        .items
                        .partition_point(|m| b.mark_page(m).is_some_and(|p| p < b.view.current()))
                });
                (i, self.d(52))
            } else {
                (b.current_chapter().unwrap_or(0), self.d(36))
            };
            self.toc_y = (row as i32 * h - self.area().h / 3).clamp(0, self.toc_max());
        }
    }
    pub fn rename_bookmark(&mut self, name: &str) {
        if let Panel::Rename(id) = self.panel
            && let Some(b) = &mut self.book
        {
            match b.marks.rename(id, name) {
                Ok(()) => {
                    self.panel(Panel::None);
                    self.notice = crate::bookmarks::RENAMED.into();
                }
                Err(err) => self.notice = err.into(),
            }
        }
    }
    pub fn act(&mut self, action: Action) {
        use Action::*;
        self.notice.clear();
        let area = crate::picture::area(self);
        if let Some(pic) = self.picture_mut() {
            match action {
                Cancel | PictureBackdrop => {
                    self.book.as_mut().unwrap().picture = Option::None;
                    self.hover = None;
                }
                Plus | Minus => pic.zoom(
                    area,
                    if action == Plus { 1.2 } else { 1. / 1.2 },
                    Option::None,
                ),
                Actual | FitPage => pic.reset(action == Actual),
                _ => (),
            }
            return;
        }
        if self.settings.is_some() {
            match action {
                Cancel | Settings => self.finish_settings(false),
                Setting(c) => self.setting(c),
                _ => (),
            }
            return;
        }
        match action {
            Settings => self.show_settings(),
            Illustration(index) if self.panel == Panel::None => {
                if let Some(b) = self.book.as_mut()
                    && b.requested.is_none()
                    && b.selection.is_none()
                    && let Some(map) = &b.epub
                    && b.view.visible().any(|i| {
                        map.illustrations(i, b.view.rect(i))
                            .any(|(key, _)| key == index)
                    })
                {
                    b.picture_id += 1;
                    if b.worker.tx.send(Task::Picture(b.picture_id, index)).is_ok() {
                        b.picture = Some(crate::picture::Picture::new(b.picture_id));
                        self.hover = None;
                    }
                }
            }
            PageLayout if self.book.is_some() && !self.controls_hidden => {
                if self.panel == Panel::Layout {
                    self.panel(Panel::None);
                } else {
                    self.layout_cursor = usize::from(self.book.as_ref().unwrap().layout.paired);
                    self.panel(Panel::Layout);
                }
            }
            TogglePair | Pair(_) | Cover | WideAlone | Original(_) | Direction(_)
                if self.book.is_some() =>
            {
                let b = self.book.as_mut().unwrap();
                let previous = b.layout;
                match action {
                    TogglePair => b.layout.paired = !b.layout.paired,
                    Pair(value) => b.layout.paired = value,
                    Cover => {
                        b.layout.cover = !b.layout.cover;
                        b.layout.paired = true;
                    }
                    WideAlone if b.epub.is_none() => {
                        b.layout.wide_alone = !b.layout.wide_alone;
                    }
                    Original(enabled) if b.epub.is_some() => b.layout.original = Some(enabled),
                    WideAlone | Original(_) => return,
                    Direction(rtl) => {
                        b.layout.rtl = rtl;
                        b.layout.paired = true;
                    }
                    _ => unreachable!(),
                }
                self.hover = None;
                if previous != b.layout {
                    b.touch_progress();
                }
                self.wheel_delta = 0.;
                self.panel(Panel::None);
                if self.book.as_ref().is_some_and(|b| {
                    b.layout.paired
                        && b.epub.is_some()
                        && !b
                            .requested
                            .as_ref()
                            .map_or_else(|| b.view.layout.paired, |spec| spec.paired)
                }) {
                    self.notice =
                        "当前宽度不足，已临时使用单栏。加宽窗口或减小字号可恢复双栏。".into();
                }
            }
            History => {
                self.save();
                self.opening = Option::None;
                self.book = Option::None;
                self.controls_hidden = false;
                self.sidebar = false;
                self.home_y = 0;
                self.lib.refresh();
                self.panel(Panel::None)
            }
            Theme => {
                self.prefs.follow_system = false;
                self.dark = !self.dark;
                if self.is_epub() {
                    self.relayout()
                }
            }
            Format(kind) => {
                self.filter = kind;
                self.home_y = 0;
                self.hover = None;
                self.relayout()
            }
            ResetFilter | ClearQuery => {
                if action == ResetFilter {
                    self.filter = Filter::All;
                }
                self.set_query(String::new());
                self.panel(Panel::None);
            }
            Find if self.book.is_none() => self.panel(Panel::Filter),
            Actual if self.is_epub() => {
                let mut f = self.epub_font.clone();
                f.points = ReaderFont::default().points;
                self.set_font(f)
            }
            FitPage | FitWidth | Rotate if self.is_epub() => (),
            Help => self.panel(if self.panel == Panel::Help {
                Panel::None
            } else {
                Panel::Help
            }),
            Clear if !self.filtering() => self.panel(Panel::Clear),
            Confirm => {
                if self.panel == Panel::Clear {
                    self.lib.edit(Change::Clear);
                    self.save();
                    self.panel(Panel::None);
                }
            }
            Remove(i) => {
                if let Some(entry) = self.lib.data.recent.get(i) {
                    self.lib.edit(Change::Remove(entry.path.clone()));
                    self.save();
                    self.relayout()
                }
            }
            Cancel => {
                if self.panel == Panel::Filter {
                    self.set_query(String::new());
                }
                self.opening = Option::None;
                self.panel(Panel::None)
            }
            TextMode if self.panel != Panel::Password => {
                if let Some(b) = self.book.as_mut() {
                    if b.selection.take().is_some() {
                        let _ = b.worker.tx.send(Task::Text(Vec::new()));
                    } else {
                        b.selection = Some(Selection::default());
                        b.sync_text();
                    }
                }
            }
            ToggleControls
                if self.book.is_some()
                    && matches!(self.panel, Panel::None | Panel::Search | Panel::Page) =>
            {
                self.controls_hidden = !self.controls_hidden;
                self.hover = Action::None;
                self.panel(Panel::None);
            }
            SidebarTab(marks) if self.book.is_some() => {
                if matches!(self.panel, Panel::Rename(_)) {
                    self.panel(Panel::None);
                }
                self.show_marks = marks;
                self.hover = None;
                if marks {
                    self.refresh_bookmarks();
                }
                self.reveal_side_row();
            }
            ToggleBookmark | DeleteBookmark(_)
                if self.book.is_some()
                    && !matches!(self.panel, Panel::Password | Panel::Rename(_)) =>
            {
                let b = self.book.as_mut().unwrap();
                let result = if let DeleteBookmark(id) = action {
                    b.marks.remove(id).map(|_| crate::bookmarks::REMOVED)
                } else {
                    b.toggle_bookmark()
                };
                self.notice = result.unwrap_or_else(|e| e).into();
                self.hover = None;
                if self.show_marks {
                    if action == ToggleBookmark {
                        self.reveal_side_row();
                    }
                    self.toc_y = self.toc_y.min(self.toc_max());
                }
            }
            RenameBookmark(id)
                if self.side() > 0
                    && self.show_marks
                    && self
                        .book
                        .as_ref()
                        .is_some_and(|b| b.marks.get(id).is_some()) =>
            {
                self.panel(Panel::Rename(id));
            }
            Back | Forward | OpenBookmark(_)
                if self.book.is_some()
                    && matches!(self.panel, Panel::None | Panel::Search | Panel::Page) =>
            {
                if self.panel != Panel::None {
                    self.panel(Panel::None);
                }
                let b = self.book.as_mut().unwrap();
                if let OpenBookmark(id) = action {
                    let Some(mark) = b.marks.get(id).filter(|m| b.mark_page(m).is_some()) else {
                        self.notice = "无法定位书签，书籍内容可能已改变。".into();
                        return;
                    };
                    let location = mark.location;
                    let before = b.location();
                    b.restore_location(location);
                    b.remember(before);
                } else if !b.navigate(action == Forward) {
                    self.notice = if action == Forward {
                        "没有可前进的位置"
                    } else {
                        "没有可返回的位置"
                    }
                    .into();
                    return;
                }
                self.wheel_delta = 0.;
                self.reveal_side_row();
            }
            Sidebar if self.book.is_some() => {
                if matches!(self.panel, Panel::Rename(_)) {
                    self.panel(Panel::None);
                }
                self.sidebar = self.controls_hidden || !self.sidebar;
                self.controls_hidden = false;
                self.relayout();
                if self.sidebar && self.show_marks {
                    self.refresh_bookmarks();
                }
                self.reveal_side_row();
            }
            Go if self.book.is_some() => self.panel(Panel::Page),
            Find if self.book.is_some() => self.panel(Panel::Search),
            Jump(_) | Select(_) | End => {
                if let Some(b) = &mut self.book {
                    let before = b.location();
                    match action {
                        Select(index) => b.select_chapter(index),
                        Jump(i) => b.view.go(i),
                        End => b.view.seek(1.),
                        _ => unreachable!(),
                    }
                    b.refresh();
                    b.remember(before);
                }
            }
            Prev => self.change(|v| v.turn(-1)),
            Next => self.change(|v| v.turn(1)),
            Minus => self.zoom(1. / 1.15, Option::None),
            Plus => self.zoom(1.15, Option::None),
            FitPage => self.change(|v| v.zoom_at(Zoom::Page, Option::None)),
            FitWidth => self.change(|v| v.zoom_at(Zoom::Width, Option::None)),
            Actual => self.change(|v| v.zoom_at(Zoom::Percent(100.), Option::None)),
            Rotate => self.change(View::rotate),
            _ => (),
        }
    }
    pub fn wheel_pixels(&self, lines: f64) -> i32 {
        (lines * self.prefs.speed.choose([24., 42., 66.]) * self.scale).round() as i32
    }
    pub fn wheel(&mut self, x: i32, y: i32, lines: f64, horizontal: bool, zoom: bool) {
        if self.settings.is_some() {
            return;
        }
        let area = crate::picture::area(self);
        if let Some(pic) = self.picture_mut() {
            pic.zoom(area, 1.2f64.powf(-lines / 3.), Some((x, y)));
            return;
        }
        let delta = self.wheel_pixels(lines);
        if self.book.is_none() {
            self.home_y = (self.home_y + delta).clamp(0, self.scroll_max());
        } else if x >= 0 && x < self.side() {
            self.toc_y = (self.toc_y + delta).clamp(0, self.toc_max());
        } else if self.is_epub() && !horizontal {
            self.wheel_delta += lines;
            let steps = (self.wheel_delta / 3.).trunc() as i32;
            self.wheel_delta -= steps as f64 * 3.;
            if steps != 0 {
                if zoom {
                    self.zoom(if steps < 0 { 1.1 } else { 0.9 }, None)
                } else {
                    self.change(|v| v.turn(steps))
                }
            }
        } else if zoom {
            self.zoom(
                1.12f64.powf(-lines / 3.),
                self.area().contains(x, y).then_some((x, y)),
            )
        } else if let Some(b) = &self.book {
            let v = &b.view;
            if horizontal {
                self.pan_to(v.y, v.pan + delta);
            } else {
                self.pan_to(v.y + i64::from(delta), v.pan);
            }
        }
    }
}
