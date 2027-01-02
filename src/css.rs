//! A bounded subset of publisher CSS for reflowable books. Values are relative
//! to the reader's base em so changing the text size preserves scale ratios.
use roxmltree::Node;
use std::{collections::HashMap, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Length {
    pub em: f32,
    pub ratio: f32,
}
impl Length {
    fn em(em: f32) -> Self {
        Self { em, ratio: 0. }
    }
    fn parse(value: &str, size: f32) -> Option<Self> {
        let (n, unit) = number(value)?;
        match unit {
            "%" => Some(Self {
                em: 0.,
                ratio: n / 100.,
            }),
            "rem" => Some(Self::em(n)),
            "em" => Some(Self::em(n * size)),
            "ex" | "ch" => Some(Self::em(n * size * 0.5)),
            "pt" => Some(Self::em(n / 12.)),
            "px" | "" => Some(Self::em(n / 16.)),
            _ => None,
        }
    }
    pub fn px(self, em: i32, extent: i32) -> i32 {
        (self.em * em as f32 + self.ratio * extent as f32)
            .round()
            .clamp(-65536., 65536.) as i32
    }
    fn relative(self, parent: f32) -> f32 {
        self.em + self.ratio * parent
    }
}
fn number(v: &str) -> Option<(f32, &str)> {
    let split = v
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-' | '+'))
        .unwrap_or(v.len());
    let n = v[..split].parse::<f32>().ok()?;
    (n.is_finite() && n.abs() <= 100000.).then_some((n, &v[split..]))
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    Justify,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Writing {
    #[default]
    Horizontal,
    RightToLeft,
    LeftToRight,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub size: f32,
    pub family: Option<Rc<str>>,
    pub embedded: Option<Rc<str>>,
    pub keep_next: bool,
    pub weight: Option<i32>,
    pub italic: Option<bool>,
    pub underline: bool,
    pub color: Option<u32>,
    pub paper: Option<u32>,
    pub background: Option<u32>,
    pub align: Align,
    pub line: f32,
    pub indent: Length,
    pub margin: [Length; 4],
    pub padding: [Length; 4],
    pub width: Option<Length>,
    pub max_width: Option<Length>,
    pub hidden: bool,
    pub before: bool,
    pub after: bool,
    pub writing: Writing,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            size: 1.,
            family: None,
            embedded: None,
            keep_next: false,
            weight: None,
            italic: None,
            underline: false,
            color: None,
            paper: None,
            background: None,
            align: Align::Start,
            line: 1.62,
            indent: Length::default(),
            margin: Default::default(),
            padding: Default::default(),
            width: None,
            max_width: None,
            hidden: false,
            before: false,
            after: false,
            writing: Writing::Horizontal,
        }
    }
}
fn color(v: &str) -> Option<u32> {
    if let Some(s) = v.strip_prefix('#') {
        if !s.bytes().all(|v| v.is_ascii_hexdigit()) {
            return None;
        }
        return match s.len() {
            3 => {
                let n = u32::from_str_radix(s, 16).ok()?;
                Some((((n & 0xf00) << 8) | ((n & 0xf0) << 4) | (n & 15)) * 17)
            }
            6 => u32::from_str_radix(s, 16).ok(),
            _ => None,
        };
    }
    if let Some(s) = v.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')) {
        let mut parts = s.split([',', ' ']).filter(|x| !x.is_empty());
        let mut out = 0;
        for _ in 0..3 {
            let (value, unit) = number(parts.next()?)?;
            let mult = match unit {
                "%" => 2.55,
                "" => 1.,
                _ => return None,
            };
            out = (out << 8) | (value * mult).round().clamp(0., 255.) as u32;
        }
        return parts.next().is_none().then_some(out);
    }
    Some(match v {
        "red" => 0xff0000,
        "green" => 0x008000,
        "blue" => 0x0000ff,
        "white" => 0xffffff,
        "black" => 0,
        "navy" => 0x000080,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "teal" => 0x008080,
        "purple" => 0x800080,
        "orange" => 0xffa500,
        "yellow" => 0xffff00,
        "brown" => 0xa52a2a,
        "crimson" => 0xdc143c,
        "darkred" => 0x8b0000,
        "darkblue" => 0x00008b,
        "darkgreen" => 0x006400,
        "silver" => 0xc0c0c0,
        "gray" | "grey" => 0x808080,
        "lightgray" | "lightgrey" => 0xd3d3d3,
        "cyan" | "aqua" => 0xffff,
        "pink" => 0xffc0cb,
        "lime" => 0x00ff00,
        "magenta" | "fuchsia" => 0xff00ff,
        _ => return None,
    })
}
fn edges(v: &str, size: f32) -> Option<[Length; 4]> {
    let a: Vec<_> = v
        .split_whitespace()
        .take(5)
        .map(|x| {
            if x == "auto" {
                Some(Length::default())
            } else {
                Length::parse(x, size)
            }
        })
        .collect::<Option<_>>()?;
    Some(match a.as_slice() {
        [t] => [*t; 4],
        [t, r] => [*t, *r, *t, *r],
        [t, r, b] => [*t, *r, *b, *r],
        [t, r, b, l] => [*t, *r, *b, *l],
        _ => return None,
    })
}
impl Style {
    fn child(&self, tag: &str) -> Self {
        let mut s = Self {
            margin: Default::default(),
            padding: Default::default(),
            width: None,
            max_width: None,
            before: false,
            after: false,
            keep_next: false,
            ..self.clone()
        };
        match tag {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                s.size *= match tag {
                    "h1" => 1.7,
                    "h2" => 1.42,
                    "h3" => 1.23,
                    _ => 1.08,
                };
                s.weight = Some(700);
                s.keep_next = true;
                s.indent = Length::default();
                s.line = 1.42;
                s.margin[0] = Length::em(0.6);
                s.margin[2] = Length::em(0.8);
            }
            "rt" => {
                s.size *= 0.5;
                s.weight = Some(400);
                s.underline = false;
            }
            "strong" | "b" | "th" => s.weight = Some(700),
            "em" | "i" | "cite" => s.italic = Some(true),
            "small" | "sub" | "sup" => s.size *= 0.83,
            "big" => s.size *= 1.2,
            "u" | "ins" => s.underline = true,
            "mark" => s.background = Some(0xffec97),
            "center" => s.align = Align::Center,
            "p" => s.margin[2] = Length::em(0.4),
            "blockquote" => {
                s.margin = [
                    Length::em(0.6),
                    Length::em(1.4),
                    Length::em(0.6),
                    Length::em(1.4),
                ]
            }
            "figcaption" => {
                s.size *= 0.85;
                s.align = Align::Center;
            }
            "img" | "image" => {
                s.indent = Length::default();
                s.margin[2] = Length::em(0.4);
            }
            _ => (),
        }
        s
    }
    fn apply(&mut self, name: &str, value: &str, parent: &Self) {
        let lower = value.to_ascii_lowercase();
        let v = lower.trim();
        let len = || Length::parse(v, self.size);
        match name {
            "font-family" => {
                let names = value
                    .split(',')
                    .take(8)
                    .map(|x| x.trim().trim_matches(['\'', '"']))
                    .filter(|x| {
                        !x.is_empty() && !x.contains('\0') && x.encode_utf16().count() <= 31
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                if !names.is_empty() {
                    self.family = Some(names.into())
                }
            }
            "font-weight" => {
                self.weight = match v {
                    "normal" => Some(400),
                    "bold" | "bolder" => Some(700),
                    "lighter" => Some(300),
                    _ => v
                        .parse::<i32>()
                        .ok()
                        .filter(|w| (1..=1000).contains(w))
                        .or(self.weight),
                }
            }
            "font-style" => match v {
                "italic" | "oblique" => self.italic = Some(true),
                "normal" => self.italic = Some(false),
                _ => (),
            },
            "text-decoration" | "text-decoration-line" => {
                self.underline = v.split_whitespace().any(|k| k == "underline")
            }
            "font-size" => {
                self.size = match v {
                    "smaller" => parent.size * 0.83,
                    "larger" => parent.size * 1.2,
                    "xx-small" => 0.62,
                    "x-small" => 0.75,
                    "small" => 0.87,
                    "medium" => 1.,
                    "large" => 1.17,
                    "x-large" => 1.5,
                    "xx-large" => 2.,
                    _ => Length::parse(v, parent.size)
                        .map(|l| l.relative(parent.size))
                        .filter(|&n| n > 0.)
                        .unwrap_or(self.size),
                }
                .clamp(0.45, 5.);
            }
            "line-height" => {
                let n = if v == "normal" {
                    1.4
                } else if let Ok(n) = v.parse::<f32>() {
                    n
                } else if let Some(l) = len() {
                    l.relative(self.size) / self.size
                } else {
                    return;
                };
                if n.is_finite() {
                    self.line = n.clamp(1.12, 4.);
                }
            }
            "text-indent" => {
                if let Some(l) = len() {
                    self.indent = l
                }
            }
            "text-align" => {
                self.align = match v {
                    "center" => Align::Center,
                    "right" | "end" => Align::End,
                    "left" | "start" => Align::Start,
                    "justify" => Align::Justify,
                    _ => self.align,
                }
            }
            "color" => {
                if let Some(c) = color(v) {
                    self.color = Some(c)
                }
            }
            "background" | "background-color" => {
                if let Some(c) = color(v) {
                    self.background = Some(c)
                } else if v == "transparent" || v == "none" {
                    self.background = None
                }
            }
            "margin" | "padding" => {
                if let Some(a) = edges(v, self.size) {
                    if name == "margin" {
                        self.margin = a
                    } else {
                        self.padding = a
                    }
                }
            }
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" | "padding-top"
            | "padding-right" | "padding-bottom" | "padding-left" => {
                let i = match &name[1 + name.find('-').unwrap()..] {
                    "top" => 0,
                    "right" => 1,
                    "bottom" => 2,
                    _ => 3,
                };
                if let Some(l) = len() {
                    if name.starts_with("margin") {
                        self.margin[i] = l
                    } else {
                        self.padding[i] = l
                    }
                }
            }
            "width" => self.width = len(),
            "max-width" => self.max_width = len(),
            "page-break-before" | "break-before" => {
                self.before = matches!(v, "always" | "page" | "left" | "right" | "column")
            }
            "page-break-after" | "break-after" => {
                self.keep_next = matches!(v, "avoid" | "avoid-page");
                self.after = matches!(v, "always" | "page" | "left" | "right" | "column")
            }
            "display" | "visibility" => {
                self.hidden = parent.hidden || matches!(v, "none" | "hidden" | "collapse")
            }
            "writing-mode" | "-epub-writing-mode" | "-webkit-writing-mode" => {
                self.writing = match v {
                    "vertical-rl" | "tb-rl" => Writing::RightToLeft,
                    "vertical-lr" | "tb-lr" => Writing::LeftToRight,
                    "horizontal-tb" | "lr-tb" => Writing::Horizontal,
                    _ => self.writing,
                }
            }
            _ => (),
        }
    }
}

#[derive(Default)]
struct Part {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    root: bool,
    first: bool,
    direct: bool,
}
impl Part {
    fn matches(&self, n: Node<'_, '_>) -> bool {
        (self.tag.is_empty() || self.tag.eq_ignore_ascii_case(n.tag_name().name()))
            && self
                .id
                .as_deref()
                .is_none_or(|s| n.attribute("id") == Some(s))
            && (!self.root || n.parent_element().is_none())
            && (!self.first || n.prev_sibling_element().is_none())
            && self.classes.iter().all(|class| {
                n.attribute("class")
                    .is_some_and(|v| v.split_ascii_whitespace().any(|item| item == class))
            })
    }
}
struct Rule {
    parts: Vec<Part>,
    priority: u32,
    values: Rc<Vec<Declaration>>,
}
impl Rule {
    fn parse(s: &str, values: Rc<Vec<Declaration>>) -> Option<Self> {
        if s.len() > 512 || s.contains(['[', ']', '+', '~', '\\', '(', ')', '@']) {
            return None;
        }
        let mut parts = vec![];
        let mut priority = 0;
        let mut direct = false;
        for token in s.replace('>', " > ").split_whitespace() {
            if token == ">" {
                if parts.is_empty() || direct {
                    return None;
                }
                direct = true;
                continue;
            }
            if parts.len() >= 12 {
                return None;
            }
            let mut part = Part {
                direct,
                ..Default::default()
            };
            direct = false;
            let mut rest = token;
            while !rest.is_empty() {
                let first = rest.chars().next()?;
                let trim = if matches!(first, '#' | '.' | ':') {
                    1
                } else {
                    0
                };
                let tail = &rest[trim..];
                let end = tail.find(['#', '.', ':']).unwrap_or(tail.len());
                let key = &tail[..end];
                if key.is_empty() {
                    return None;
                }
                match first {
                    '#' => {
                        part.id = Some(key.into());
                        priority += 1 << 16;
                    }
                    '.' => {
                        part.classes.push(key.into());
                        priority += 256;
                    }
                    ':' => {
                        match key {
                            "root" => part.root = true,
                            "first-child" => part.first = true,
                            _ => return None,
                        };
                        priority += 256;
                    }
                    _ if key != "*" => {
                        part.tag = key.to_string();
                        priority += 1;
                    }
                    _ => (),
                }
                rest = &tail[end..];
            }
            parts.push(part);
        }
        (!parts.is_empty() && !direct).then_some(Self {
            parts,
            priority,
            values,
        })
    }
    fn matches(&self, mut n: Node<'_, '_>) -> bool {
        let mut it = self.parts.iter().rev();
        let mut part = it.next().unwrap();
        if !part.matches(n) {
            return false;
        }
        for parent in it {
            loop {
                let Some(up) = n.parent_element() else {
                    return false;
                };
                n = up;
                if parent.matches(n) {
                    break;
                }
                if part.direct {
                    return false;
                }
            }
            part = parent;
        }
        true
    }
}
struct Declaration {
    name: String,
    value: String,
    important: bool,
}
fn declarations(src: &str) -> Vec<Declaration> {
    src.split(';')
        .take(128)
        .filter_map(|item| {
            let (k, v) = item.split_once(':')?;
            let v = v.trim();
            if k.len() > 128 || v.is_empty() || v.len() > 1024 {
                return None;
            }
            let important = v.to_ascii_lowercase().ends_with("!important");
            Some(Declaration {
                name: k.trim().to_ascii_lowercase(),
                value: if important {
                    v[..v.len() - 10].trim_end()
                } else {
                    v
                }
                .into(),
                important,
            })
        })
        .collect()
}
struct FontRule {
    family: String,
    weight: i32,
    italic: bool,
    path: Rc<str>,
}
impl FontRule {
    fn parse(body: &str, base: &str) -> Option<Self> {
        let decls = declarations(body);
        let value = |key: &str| {
            decls
                .iter()
                .rev()
                .find(|d| d.name == key)
                .map(|d| d.value.as_str())
        };
        let family = value("font-family")?.trim_matches(['\'', '"']).to_string();
        let weight = match value("font-weight") {
            Some("bold") => 700,
            Some(n) => n.parse::<i32>().unwrap_or(400).clamp(1, 1000),
            _ => 400,
        };
        let italic = matches!(value("font-style"), Some("italic" | "oblique"));
        let path = value("src")?.split("url(").skip(1).find_map(|part| {
            let url = part.split_once(')')?.0.trim().trim_matches(['\'', '"']);
            let file = crate::publication::resolve(base, url)?;
            let file = file.split('#').next()?;
            if file.to_ascii_lowercase().ends_with(".woff2")
                || file.to_ascii_lowercase().ends_with(".woff")
            {
                return None;
            }
            Some(Rc::from(file))
        })?;
        Some(Self {
            family,
            weight,
            italic,
            path,
        })
    }
}

#[derive(Default)]
pub struct Sheet {
    fonts: Vec<FontRule>,
    rules: Vec<Rule>,
    keys: HashMap<String, Vec<usize>>,
}
impl Sheet {
    pub fn parse(src: &str, base: &str) -> Self {
        let mut out = Self::default();
        let mut input = String::new();
        let mut tail = src;
        while let Some((before, after)) = tail.split_once("/*") {
            input.push_str(before);
            tail = after.split_once("*/").map(|(_, t)| t).unwrap_or_default();
        }
        input.push_str(tail);
        out.parse_blocks(&input, 0, base);
        out
    }
    fn parse_blocks(&mut self, mut s: &str, depth: u8, base: &str) {
        if depth > 4 {
            return;
        }
        while self.rules.len() < 4096 {
            s = s.trim_start();
            let Some((head, body)) = s.split_once('{') else {
                break;
            };
            let mut level = 1;
            let mut close = None;
            for (pos, ch) in body.match_indices(['{', '}']) {
                if ch == "{" {
                    level += 1
                } else {
                    level -= 1
                }
                if level == 0 {
                    close = Some(pos);
                    break;
                }
            }
            let Some(end) = close else {
                break;
            };
            s = &body[end + 1..];
            let group = head.rsplit(';').next().unwrap_or("").trim();
            let body = &body[..end];
            if group.eq_ignore_ascii_case("@font-face")
                && self.fonts.len() < 64
                && let Some(font) = FontRule::parse(body, base)
            {
                self.fonts.push(font);
                continue;
            }
            if group.starts_with('@') {
                if matches!(group, "@media all" | "@media screen" | "@media only screen") {
                    self.parse_blocks(body, depth + 1, base);
                }
                continue;
            }
            let values = Rc::new(declarations(body));
            if values.is_empty() {
                continue;
            }
            for item in group.split(',').take(128) {
                if let Some(rule) = Rule::parse(item.trim(), values.clone()) {
                    let last = rule.parts.last().unwrap();
                    let key = if let Some(id) = &last.id {
                        format!("#{id}")
                    } else if let Some(c) = last.classes.first() {
                        format!(".{c}")
                    } else {
                        last.tag.to_ascii_lowercase()
                    };
                    self.keys.entry(key).or_default().push(self.rules.len());
                    self.rules.push(rule);
                }
            }
        }
    }
    fn matches<'a>(&'a self, n: Node<'_, '_>, out: &mut Vec<&'a Rule>) {
        let mut indices = vec![];
        let mut add = |k: &str| {
            if let Some(ids) = self.keys.get(k) {
                indices.extend_from_slice(ids)
            }
        };
        add("");
        add(n.tag_name().name());
        if let Some(id) = n.attribute("id") {
            add(&format!("#{id}"))
        }
        if let Some(cl) = n.attribute("class") {
            for class in cl.split_ascii_whitespace().take(32) {
                add(&format!(".{class}"))
            }
        }
        indices.sort_unstable();
        indices.dedup();
        for i in indices {
            let rule = &self.rules[i];
            if rule.matches(n) {
                out.push(rule)
            }
        }
    }
}

pub struct Styles {
    pub items: Vec<Style>,
    pub sheets: Vec<Rc<Sheet>>,
}
impl Default for Styles {
    fn default() -> Self {
        Self {
            items: vec![Style::default()],
            sheets: vec![],
        }
    }
}
impl Styles {
    pub fn child(&mut self, n: Node<'_, '_>, parent: u16) -> u16 {
        let tag = n.tag_name().name();
        let base = &self.items[parent as usize];
        let mut style = base.child(tag);
        let mut rules = vec![];
        for sheet in &self.sheets {
            sheet.matches(n, &mut rules);
        }
        rules.sort_by_key(|r| r.priority);
        let inline = n.attribute("style").map(declarations).unwrap_or_default();
        if let Some(align) = n.attribute("align") {
            style.apply("text-align", align, base);
        }
        if let Some(w) = n.attribute("width") {
            style.apply("width", w, base);
        }
        for sizes in [true, false] {
            for important in [false, true] {
                for d in rules.iter().flat_map(|r| r.values.iter()).chain(&inline) {
                    if (d.name == "font-size") == sizes && d.important == important {
                        style.apply(&d.name, &d.value, base);
                    }
                }
            }
        }
        if matches!(tag, "body" | "html") {
            if style.background.is_some() {
                style.paper = style.background.take();
            }
        }
        style.size = style.size.clamp(if tag == "rt" { 0.3 } else { 0.45 }, 5.);
        // Resolve each face while its chapter's sheets are in scope. Only
        // referenced names are retained, never the font binary or the CSS.
        if let Some(names) = &style.family {
            let weight = style.weight.unwrap_or(400);
            let italic = style.italic.unwrap_or(false);
            style.embedded = names.split(',').find_map(|name| {
                self.sheets
                    .iter()
                    .rev()
                    .flat_map(|sheet| sheet.fonts.iter().rev())
                    .filter(|f| f.family.eq_ignore_ascii_case(name))
                    .min_by_key(|f| (f.italic != italic, (f.weight - weight).abs()))
                    .map(|f| f.path.clone())
            });
        }

        if &style == base {
            return parent;
        }
        if let Some(i) = self.items.iter().rposition(|v| *v == style) {
            return i as u16;
        }
        if self.items.len() >= 2048 {
            return parent;
        }
        self.items.push(style);
        (self.items.len() - 1) as u16
    }
}
