//! Portable preferences and the temporary state of the settings drawer.
use crate::{
    app::{Action, App, Panel},
    epub::ReaderFont,
    history::{Config, ReadingLayout, Zoom},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Low,
    #[default]
    Normal,
    High,
}

impl Level {
    pub fn choose<T>(self, choices: [T; 3]) -> T
    where
        T: Copy,
    {
        choices[self as usize]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Width,
    Page,
    Actual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Spacing {
    pub line: Level,
    pub paragraph: Level,
    pub margin: Level,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub follow_system: bool,
    pub paper: Option<u32>,
    pub pdf_original: bool,
    pub smooth_scroll: bool,
    pub smooth_zoom: bool,
    pub speed: Level,
    pub pdf_zoom: Fit,
    pub paired: bool,
    pub wide_alone: bool,
    pub spacing: Spacing,
    pub minutes: u8,
    pub recent: usize,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            follow_system: false,
            paper: None,
            pdf_original: false,
            smooth_scroll: true,
            smooth_zoom: true,
            speed: Level::Normal,
            pdf_zoom: Fit::Width,
            paired: false,
            wide_alone: true,
            spacing: Spacing::default(),
            minutes: (crate::history::CHECKPOINT_MS / 60_000) as u8,
            recent: 500,
        }
    }
}
impl Preferences {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn checked(mut self) -> Self {
        self.paper = self.paper.filter(|v| *v <= 0xffffff);
        if ![0, 1, 5, 15].contains(&self.minutes) {
            self.minutes = Self::default().minutes
        }
        if ![50, 100, 200, 500].contains(&self.recent) {
            self.recent = Self::default().recent
        }
        self
    }
    pub fn checkpoint_ms(self) -> u32 {
        u32::from(self.minutes) * 60_000
    }
    pub fn pdf_layout(self) -> ReadingLayout {
        ReadingLayout {
            paired: self.paired,
            wide_alone: self.wide_alone,
            ..Default::default()
        }
    }
    pub fn zoom(self) -> Zoom {
        match self.pdf_zoom {
            Fit::Width => Zoom::Width,
            Fit::Page => Zoom::Page,
            Fit::Actual => Zoom::Percent(100.),
        }
    }
    pub fn background(self, epub: bool) -> Option<u32> {
        if epub {
            self.paper
        } else {
            self.paper
                .filter(|&rgb| !self.pdf_original && rgb != 0xffffff)
        }
    }
    // Merge fields separately so that e.g. a font or zoom change in another
    // window cannot get lost when this window only changes its paper color.
    pub fn merge(&mut self, old: Self, latest: Self) {
        macro_rules! keep {
            ($($head:ident $(.$tail:ident)?),*)=>{$(
                if self.$head$(.$tail)?==old.$head$(.$tail)? {
                    self.$head$(.$tail)?=latest.$head$(.$tail)?;
                }
            )*}
        }
        keep!(
            paper,
            pdf_original,
            smooth_scroll,
            smooth_zoom,
            speed,
            pdf_zoom,
            paired,
            wide_alone,
            spacing.line,
            spacing.paragraph,
            spacing.margin,
            minutes,
            recent
        );
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Appearance,
    Reading,
    Pdf,
    Epub,
    History,
}
pub const TABS: [(Tab, &str); 5] = [
    (Tab::Appearance, "外观"),
    (Tab::Reading, "阅读"),
    (Tab::Pdf, "PDF"),
    (Tab::Epub, "EPUB"),
    (Tab::History, "历史"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Section(Tab),
    Theme(Option<bool>),
    Paper(Option<u32>),
    Pick,
    OriginalPdf,
    SmoothScroll,
    SmoothZoom,
    Speed(Level),
    Zoom(Fit),
    Paired(bool),
    Wide,
    Font,
    Size(i16),
    Line(Level),
    Paragraph(Level),
    Margin(Level),
    Minutes(u8),
    Recent(usize),
    Reset,
    Apply,
    Cancel,
}

pub struct Session {
    prefs: Preferences,
    font: ReaderFont,
    dark: bool,
    home_y: i32,
    reading: Option<Box<crate::history::Entry>>,
    pub tab: Tab,
    pub focus: Option<Control>,
    pub slide: f64,
}

impl App {
    pub fn load_settings(&mut self, cfg: &Config, system_dark: bool) {
        self.prefs = cfg.preferences.checked();
        self.epub_font = cfg.epub_font.clone().checked();
        self.system_dark = system_dark;
        self.dark = if self.prefs.follow_system {
            system_dark
        } else {
            cfg.dark
        };
    }
    pub fn system_theme(&mut self, dark: bool) {
        self.system_dark = dark;
        if self.prefs.follow_system && self.dark != dark {
            self.dark = dark;
            self.relayout();
        }
    }
    pub fn show_settings(&mut self) {
        if self.opening.is_some()
            || self.picture().is_some()
            || !matches!(
                self.panel,
                Panel::None | Panel::Layout | Panel::Filter | Panel::Page | Panel::Search
            )
        {
            return;
        }
        self.panel(Panel::Settings);
        self.hover = Action::None;
        self.settings = Some(Box::new(Session {
            prefs: self.prefs,
            font: self.epub_font.clone(),
            dark: self.dark,
            home_y: self.home_y,
            reading: self
                .book
                .as_ref()
                .filter(|b| b.epub.is_some())
                .map(|b| Box::new(b.stable_record())),
            tab: Tab::Appearance,
            focus: None,
            slide: 1.,
        }));
    }
    pub fn finish_settings(&mut self, apply: bool) {
        let Some(initial) = self.settings.take() else {
            return;
        };
        if !apply {
            self.prefs = initial.prefs;
            self.epub_font = initial.font;
            self.dark = if self.prefs.follow_system {
                self.system_dark
            } else {
                initial.dark
            };
            self.home_y = initial.home_y;
        }
        self.hover = Action::None;
        self.panel(Panel::None);
        if !apply
            && let Some(b) = &mut self.book
            && b.requested.is_some()
        {
            b.restoring = initial.reading;
        }
    }
    pub fn setting(&mut self, control: Control) {
        use Control::*;
        let Some(session) = self.settings.as_mut() else {
            return;
        };
        let prefs = &mut self.prefs;
        match control {
            Section(t) => {
                session.tab = t;
                session.focus = None;
                return;
            }
            Theme(value) => {
                prefs.follow_system = value.is_none();
                self.dark = value.unwrap_or(self.system_dark);
            }
            Paper(rgb) => prefs.paper = rgb.filter(|v| *v <= 0xffffff),
            OriginalPdf => prefs.pdf_original = !prefs.pdf_original,
            SmoothScroll => prefs.smooth_scroll = !prefs.smooth_scroll,
            SmoothZoom => prefs.smooth_zoom = !prefs.smooth_zoom,
            Speed(level) => prefs.speed = level,
            Zoom(fit) => prefs.pdf_zoom = fit,
            Paired(value) => prefs.paired = value,
            Wide => prefs.wide_alone = !prefs.wide_alone,
            Size(n) => {
                self.epub_font.points =
                    (i32::from(self.epub_font.points) + i32::from(n)).clamp(9, 36) as u16
            }
            Line(level) => prefs.spacing.line = level,
            Paragraph(level) => prefs.spacing.paragraph = level,
            Margin(level) => prefs.spacing.margin = level,
            Minutes(n) => prefs.minutes = n,
            Recent(n) => prefs.recent = n,
            Reset => {
                *prefs = Preferences::default();
                self.epub_font = ReaderFont::default();
                self.dark = false;
            }
            Apply | Cancel => return self.finish_settings(control == Apply),
            Font | Pick => return, // Native dialogs run outside the host borrow.
        }
        *prefs = prefs.checked();
        self.relayout();
    }
}

// Use relative luminance to select ink for arbitrary RGB colors.
pub fn ink(background: u32) -> u32 {
    let linear = |v: u32| {
        let x = f64::from(v & 255) / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = 0.2126 * linear(background >> 16)
        + 0.7152 * linear(background >> 8)
        + 0.0722 * linear(background);
    if l < 0.179 {
        0xffffff
    } else if l < 0.35 {
        0x000000
    } else {
        0x20262e
    }
}

// Remap neutral and nearly neutral PDF pixels in the worker's BGRA raster.
// No per-frame color conversion is needed while reading.
pub struct PaperMap([[u8; 4]; 256]);
impl PaperMap {
    pub fn new(paper: u32) -> Self {
        let base = if ink(paper) == 0xffffff { 255 } else { 0 };
        let end = paper.to_le_bytes();
        Self(std::array::from_fn(|i| {
            let channel =
                |target: u8| ((base * (255 - i) + usize::from(target) * i + 127) / 255) as u8;
            [channel(end[0]), channel(end[1]), channel(end[2]), 255]
        }))
    }
    pub fn recolor(&self, row: &mut [u8]) {
        let pixels = row.as_chunks_mut::<4>().0;
        // Flat white space dominates most text pages. Compare four pixels
        // together and skip the color checks for the whole block.
        let (blocks, tail) = pixels.as_chunks_mut::<4>();
        for block in blocks {
            if *block == [[255; 4]; 4] {
                *block = [self.0[255]; 4];
            } else {
                self.shade(block);
            }
        }
        self.shade(tail);
    }
    #[inline]
    fn shade(&self, pixels: &mut [[u8; 4]]) {
        for p in pixels {
            let [b, g, r, _] = *p;
            let high = r.max(g).max(b);
            let low = r.min(g).min(b);
            // Include antialiased contours of off-black type on dark paper.
            if high - low <= 32 {
                let gray = (usize::from(r) + 2 * usize::from(g) + usize::from(b) + 2) / 4;
                *p = self.0[gray];
            }
        }
    }
}

impl Session {
    pub fn move_focus(&mut self, layout: &crate::draw::Layout, back: bool) {
        let items: Vec<_> = layout
            .zones
            .iter()
            .filter_map(|(_, a)| match a {
                Action::Setting(c) => Some(*c),
                _ => None,
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let current = items.iter().position(|c| Some(*c) == self.focus);
        let next = if back {
            (current.unwrap_or(0) + items.len() - 1) % items.len()
        } else {
            current.map_or(0, |i| (i + 1) % items.len())
        };
        self.focus = Some(items[next]);
    }
    pub fn switch_tab(&mut self, back: bool) {
        let n = TABS.len();
        let next = (self.tab as usize + if back { n - 1 } else { 1 }) % n;
        self.tab = TABS[next].0;
        self.focus = None;
    }
}
