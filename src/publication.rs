//! Read EPUB resources in place. Never extract files, fetch URLs, or run scripts.
use roxmltree::{Document, Node};
use std::{collections::HashMap, fs::File, io::Read, path::Path};
use zip::ZipArchive;
type Result<T> = std::result::Result<T, &'static str>;
type Archive = ZipArchive<File>;
const TOO_LARGE: &str = "EPUB 内容过大，已停止加载。";
const INVALID: &str = "无法解析 EPUB 书籍结构，文件可能已损坏或受保护。";

pub struct Block {
    pub data: String,
    pub start: usize,
    pub heading: bool,
    pub image: bool,
    pub chapter: bool,
}
pub struct Publication {
    pub has_cover: bool,
    archive: std::cell::RefCell<Archive>,
    pub blocks: Vec<Block>,
    pub toc: Vec<(String, usize, usize)>, // title, source offset, nesting
}
fn read(archive: &mut Archive, name: &str, limit: usize) -> Result<Vec<u8>> {
    let file = archive
        .by_name(name)
        .map_err(|_| "无法读取 EPUB 内部文件，可能缺失或已加密。")?;
    if file.size() > limit as u64 {
        return Err(TOO_LARGE);
    }
    let mut result = Vec::with_capacity(file.size() as usize);
    file.take(limit as u64 + 1)
        .read_to_end(&mut result)
        .map_err(|_| INVALID)?;
    if result.len() > limit {
        return Err(TOO_LARGE);
    }
    Ok(result)
}
fn xml(archive: &mut Archive, name: &str, remaining: &mut usize) -> Result<String> {
    let bytes = read(archive, name, (*remaining).min(16 << 20))?;
    *remaining -= bytes.len();
    let mut s = if bytes.starts_with(&[255, 254]) || bytes.starts_with(&[254, 255]) {
        let units: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|b| {
                if bytes[0] == 255 {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8(bytes).map_err(|_| INVALID)?
    };
    if s.starts_with('\u{feff}') {
        s.remove(0);
    }
    // Drop the declaration only. Do not resolve DTDs, external entities or scripts.
    if let Some(start) = s.find("<!DOCTYPE") {
        let mut quote = None;
        let mut brackets = 0usize;
        let mut end = None;
        for (i, ch) in s[start..].char_indices() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None
                }
                continue;
            }
            match ch {
                '\'' | '"' => quote = Some(ch),
                '[' => brackets += 1,
                ']' => brackets = brackets.saturating_sub(1),
                '>' if brackets == 0 => {
                    end = Some(start + i + 1);
                    break;
                }
                _ => (),
            }
        }
        s.replace_range(start..end.ok_or(INVALID)?, "");
    }
    if s.contains('&') {
        for (entity, replacement) in [
            ("&nbsp;", "\u{a0}"),
            ("&emsp;", "　"),
            ("&ensp;", " "),
            ("&hellip;", "…"),
            ("&mdash;", "—"),
            ("&ndash;", "–"),
            ("&ldquo;", "“"),
            ("&rdquo;", "”"),
            ("&lsquo;", "‘"),
            ("&rsquo;", "’"),
            ("&copy;", "©"),
            ("&reg;", "®"),
            ("&middot;", "·"),
            ("&bull;", "•"),
            ("&laquo;", "«"),
            ("&raquo;", "»"),
            ("&shy;", ""),
        ] {
            if s.contains(entity) {
                s = s.replace(entity, replacement);
            }
        }
    }
    for (old, new) in [("<br>", "<br/>"), ("<hr>", "<hr/>")] {
        if s.contains(old) {
            s = s.replace(old, new);
        }
    }
    Ok(s)
}
fn parse(s: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        s,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 500_000,
            ..Default::default()
        },
    )
    .map_err(|_| INVALID)
}
fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut output = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(c) = u8::from_str_radix(hex, 16)
        {
            output.push(c);
            i += 3;
        } else {
            output.push(b[i]);
            i += 1
        }
    }
    String::from_utf8(output).ok()
}
fn resolve(base: &str, href: &str) -> Option<String> {
    let (file, fragment) = href.trim().split_once('#').unwrap_or((href.trim(), ""));
    let file = decode(file.split('?').next()?)?;
    if file.contains([':', '\\', '\0'])
        || file.starts_with("//")
        || file.len() > 4096
        || fragment.len() > 4096
    {
        return None;
    }
    let mut parts = Vec::new();
    if !file.starts_with('/') && !base.is_empty() {
        parts.extend(base.split('/'));
        if !file.is_empty() {
            parts.pop();
        }
    }
    for part in file.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    let mut path = parts.join("/");
    if !fragment.is_empty() {
        path.push('#');
        path.push_str(&decode(fragment)?);
    }
    Some(path)
}
fn attr<'a>(n: Node<'a, '_>, key: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == key).map(|a| a.value())
}
fn label(n: Node<'_, '_>) -> String {
    let text: String = n
        .descendants()
        .filter(Node::is_text)
        .filter_map(|a| a.text())
        .flat_map(str::chars)
        .take(512)
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn navigation(
    archive: &mut Archive,
    path: &str,
    bytes: &mut usize,
) -> Result<Vec<(String, String, usize)>> {
    let src = xml(archive, path, bytes)?;
    let doc = parse(&src)?;
    let mut toc = vec![];
    if let Some(nav) = doc.descendants().find(|n| {
        n.has_tag_name("nav")
            && (attr(*n, "type").is_some_and(|t| t.split_whitespace().any(|v| v == "toc"))
                || n.attribute("role") == Some("doc-toc"))
    }) {
        for a in nav
            .descendants()
            .filter(|n| n.has_tag_name("a"))
            .take(16000)
        {
            if let Some(target) = a.attribute("href").and_then(|h| resolve(path, h)) {
                toc.push((
                    label(a),
                    target,
                    a.ancestors()
                        .filter(|n| n.has_tag_name("ol"))
                        .count()
                        .saturating_sub(1),
                ));
            }
        }
    } else {
        for point in doc
            .descendants()
            .filter(|n| n.has_tag_name("navPoint"))
            .take(16000)
        {
            let title = point.children().find(|n| n.has_tag_name("navLabel"));
            let link = point
                .children()
                .find(|n| n.has_tag_name("content"))
                .and_then(|n| n.attribute("src"));
            if let (Some(title), Some(target)) = (title, link.and_then(|h| resolve(path, h))) {
                toc.push((
                    label(title),
                    target,
                    point
                        .ancestors()
                        .skip(1)
                        .filter(|n| n.has_tag_name("navPoint"))
                        .count(),
                ))
            }
        }
    }
    Ok(toc)
}
#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    loc: usize,
    chapter: bool,
    buffer: String,
    targets: HashMap<String, usize>,
    headings: Vec<(String, usize, usize)>,
}
impl Builder {
    fn push(&mut self, data: String, heading: bool, image: bool) {
        let start = self.loc;
        self.loc += if image { 1 } else { data.len() + 1 };
        self.blocks.push(Block {
            data,
            start,
            heading,
            image,
            chapter: std::mem::take(&mut self.chapter),
        })
    }
    fn flush(&mut self, heading: bool) {
        let mut line = std::mem::take(&mut self.buffer);
        line.truncate(line.trim_end().len());
        if !line.is_empty() {
            if heading && self.headings.len() < 16000 {
                self.headings
                    .push((line.chars().take(160).collect(), self.loc, 0));
            }
            self.push(line, heading, false);
        }
    }
    fn walk(&mut self, n: Node<'_, '_>, base: &str, heading: bool, depth: u32) -> Result<()> {
        if self.blocks.len() > 400_000 || self.loc > 80 << 20 || depth > 128 {
            return Err(TOO_LARGE);
        }
        if n.is_text() {
            let mut space = self.buffer.ends_with(' ');
            for c in n.text().unwrap_or("").chars() {
                if c.is_whitespace() && !matches!(c, '　' | '\u{a0}') {
                    if !space && !self.buffer.is_empty() {
                        self.buffer.push(' ')
                    }
                    space = true;
                } else {
                    self.buffer.push(c);
                    space = false;
                }
            }
            return Ok(());
        }
        if !n.is_element() {
            return Ok(());
        }
        let tag = n.tag_name().name();
        if matches!(
            tag,
            "script"
                | "style"
                | "head"
                | "rt"
                | "rp"
                | "noscript"
                | "audio"
                | "video"
                | "title"
                | "desc"
        ) || n.has_attribute("hidden")
            || n.attribute("aria-hidden") == Some("true") && !matches!(tag, "image" | "img" | "svg")
        {
            return Ok(());
        }
        let title = matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        let boundary = title
            || matches!(
                tag,
                "p" | "li"
                    | "div"
                    | "br"
                    | "hr"
                    | "pre"
                    | "tr"
                    | "blockquote"
                    | "section"
                    | "article"
                    | "figure"
                    | "figcaption"
                    | "dt"
                    | "dd"
                    | "aside"
                    | "img"
                    | "image"
                    | "header"
                    | "footer"
            );
        if boundary {
            self.flush(heading);
        }
        if let Some(id) = attr(n, "id").or_else(|| n.attribute("name"))
            && id.len() <= 1024
            && self.targets.len() < 100_000
        {
            let key = format!("{base}#{id}");
            if let Some(slot) = self.targets.get_mut(&key) {
                *slot = self.loc + self.buffer.len();
            }
        }
        if matches!(tag, "img" | "image") {
            if let Some(path) = attr(n, "src")
                .or_else(|| attr(n, "href"))
                .and_then(|s| resolve(base, s))
            {
                self.push(path, false, true);
            } else if let Some(s) = n.attribute("alt") {
                self.buffer.push_str(s);
            }
        } else {
            if tag == "li" {
                self.buffer.push_str("• ");
            }
            if matches!(tag, "td" | "th") && !self.buffer.is_empty() {
                self.buffer.push('　');
            }
            for child in n.children() {
                self.walk(child, base, heading || title, depth + 1)?;
            }
        }
        if boundary {
            self.flush(heading || title);
        }
        Ok(())
    }
}
impl Publication {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|_| "无法读取 EPUB，请检查文件位置和权限。")?;
        let mut archive = ZipArchive::new(file).map_err(|_| INVALID)?;
        if archive.len() > 100_000 {
            return Err(TOO_LARGE);
        }
        let mut bytes = 64 << 20;
        let container = xml(&mut archive, "META-INF/container.xml", &mut bytes)?;
        let root = parse(&container)?
            .descendants()
            .find(|n| n.has_tag_name("rootfile"))
            .and_then(|n| n.attribute("full-path"))
            .and_then(|h| resolve("", h))
            .ok_or(INVALID)?;
        let opf = xml(&mut archive, &root, &mut bytes)?;
        let package = parse(&opf)?;
        let cover_id = package
            .descendants()
            .find(|n| n.has_tag_name("meta") && n.attribute("name") == Some("cover"))
            .and_then(|n| n.attribute("content"));
        let mut cover_image = None;
        let cover_path = package
            .descendants()
            .find(|n| n.has_tag_name("reference") && n.attribute("type") == Some("cover"))
            .and_then(|n| n.attribute("href"))
            .and_then(|href| resolve(&root, href));
        let mut items = HashMap::new();
        let mut nav = None;
        let mut ncx = None;
        for item in package.descendants().filter(|n| n.has_tag_name("item")) {
            let (Some(id), Some(href)) = (
                item.attribute("id"),
                item.attribute("href").and_then(|h| resolve(&root, h)),
            ) else {
                continue;
            };
            let kind = item.attribute("media-type").unwrap_or_default();
            if Some(id) == cover_id
                || item
                    .attribute("properties")
                    .is_some_and(|s| s.split_whitespace().any(|p| p == "cover-image"))
            {
                cover_image = Some(href.clone());
            }
            if item
                .attribute("properties")
                .is_some_and(|x| x.split_whitespace().any(|p| p == "nav"))
            {
                nav = Some(href.clone())
            }
            if kind == "application/x-dtbncx+xml" {
                ncx = Some(href.clone())
            }
            items.insert(id, (href, kind));
        }
        let spine = package
            .descendants()
            .find(|n| n.has_tag_name("spine"))
            .ok_or(INVALID)?;
        let mut entries = vec![];
        for p in [nav, ncx].into_iter().flatten() {
            if let Ok(t) = navigation(&mut archive, &p, &mut bytes)
                && !t.is_empty()
            {
                entries = t;
                break;
            }
        }
        let mut builder = Builder::default();
        for (_, target, _) in &entries {
            builder.targets.insert(target.clone(), usize::MAX);
        }
        let mut fallback = vec![];
        let mut has_cover = false;
        for item in spine.children().filter(|n| n.has_tag_name("itemref")) {
            let Some((path, kind)) = item.attribute("idref").and_then(|id| items.get(id)) else {
                continue;
            };
            let offset = builder.loc;
            let is_cover = cover_path.as_deref().and_then(|p| p.split('#').next())
                == Some(path.as_str())
                || item
                    .attribute("idref")
                    .is_some_and(|id| id.eq_ignore_ascii_case("cover"));
            builder.targets.insert(path.clone(), offset);
            builder.chapter = true;
            if kind.starts_with("image/") && *kind != "image/svg+xml" {
                builder.push(path.clone(), false, true);
            } else {
                let src = xml(&mut archive, path, &mut bytes)?;
                let document = parse(&src)?;
                let body = document
                    .descendants()
                    .find(|n| n.has_tag_name("body"))
                    .unwrap_or_else(|| document.root_element());
                if offset == 0
                    && body.descendants().any(|n| {
                        n.attributes().any(|attr| {
                            attr.name() == "type"
                                && attr.value().split_whitespace().any(|s| s == "cover")
                        })
                    })
                {
                    has_cover = true;
                }
                builder.walk(body, path, false, 0)?;
                builder.flush(false);
                if builder.loc > offset {
                    let title = document
                        .descendants()
                        .find(|n| n.has_tag_name("title"))
                        .map(label)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("第 {} 节", fallback.len() + 1));
                    fallback.push((title, offset, 0));
                }
            }
            if offset == 0 && !builder.blocks.is_empty() {
                let first = &builder.blocks[0];
                // Do not insert a new page: legacy source offsets stay stable.
                has_cover = first.image
                    && (has_cover
                        || is_cover
                        || builder.blocks.len() == 1
                        || cover_image.as_deref() == first.data.split('#').next());
            }
        }
        if builder.blocks.is_empty() {
            return Err("EPUB 中没有可阅读的正文。");
        }
        let mut toc = vec![];
        for (name, target, level) in entries {
            if let Some(&loc) = builder
                .targets
                .get(&target)
                .filter(|&&i| i != usize::MAX)
                .or_else(|| builder.targets.get(target.split('#').next()?))
                && !name.is_empty()
            {
                toc.push((name, loc, level.min(6)))
            }
        }
        if toc.is_empty() {
            toc = if builder.headings.is_empty() {
                fallback
            } else {
                builder.headings
            };
        }
        Ok(Self {
            archive: archive.into(),
            has_cover,
            blocks: builder.blocks,
            toc,
        })
    }
    pub fn image(&self, index: usize) -> Option<Vec<u8>> {
        let name = self.blocks.get(index)?.data.split('#').next()?;
        read(&mut self.archive.borrow_mut(), name, 24 << 20).ok()
    }
}
#[test]
fn local_links_only() {
    assert_eq!(
        resolve("OEBPS/Text/ch.xhtml", "../Images/a%20b.jpg").as_deref(),
        Some("OEBPS/Images/a b.jpg")
    );
    assert_eq!(resolve("ncx", "../../oops"), None);
    assert_eq!(resolve("one", "https://invalid"), None);
    assert_eq!(resolve("one", "#part").as_deref(), Some("one#part"));
}
