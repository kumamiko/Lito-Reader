//! The worker owns the PDF, the file mapping and all interpreter state.
//! No document work runs on the UI thread, even for search or outlines.
use crate::{
    find::{Hit, Lookup},
    raster::Raster,
    selection::PageText,
    view::Tile,
};
use hayro::{
    RenderCache, RenderSettings,
    hayro_interpret::{
        InterpreterCache, InterpreterSettings, TransformExt,
        font::{FontData, FontQuery},
        hayro_cmap::CidFamily,
    },
    hayro_syntax::{
        DecryptionError, LoadPdfError, Pdf,
        object::{Array, Dict, MaybeRef, Name, Object, String as PdfString},
    },
    kurbo::Affine,
    vello_cpu::{
        RasterizerSettings, RenderContext, Resources, TargetInit, color::palette::css::WHITE,
    },
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
};
#[derive(Clone, Copy)]
pub enum Destination {
    Page,
    Pdf(hayro::kurbo::Point),
    Epub(usize),
}
pub struct Chapter {
    pub destination: Destination,
    pub title: String,
    pub page: usize,
    pub level: usize,
}
pub struct Info {
    pub epub: Option<crate::epub::Map>,
    pub dims: Vec<(f64, f64)>,
    pub toc: Vec<Chapter>,
}
pub enum Event {
    BookmarkTitle(u64, String),
    Opened(Info),
    Failed(String),
    Password,
    Image(Tile, Option<Raster>, Option<u32>),
    Picture(u64, Option<tiny_skia::Pixmap>),
    Text(usize, PageText),
    Found(u64, Option<Hit>),
}
pub enum Task {
    BookmarkTitle(u64, usize),
    Picture(u64, usize),
    Reflow(crate::epub::Spec),
    Draw {
        tiles: Vec<Tile>,
        defer: bool,
        paper: Option<u32>,
    },
    Text(Vec<usize>),
    Find(Option<Lookup>),
}
pub struct Worker {
    pub tx: Sender<Task>,
    pub rx: Receiver<Event>,
}

#[cfg(windows)]
fn bytes(path: &Path) -> io::Result<Arc<impl AsRef<[u8]> + Send + Sync + use<>>> {
    use std::os::windows::fs::OpenOptionsExt;
    // Keep a deny-write file handle alive alongside the mapping. Other readers
    // can still open the file; Rust references remain valid for its lifetime.
    struct Mapped(memmap2::Mmap, #[allow(dead_code)] File);
    impl AsRef<[u8]> for Mapped {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }
    let file = File::options().read(true).share_mode(1).open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let map = unsafe { memmap2::Mmap::map(&file)? };
    Ok(Arc::new(Mapped(map, file)))
}
#[cfg(not(windows))]
fn bytes(path: &Path) -> io::Result<Arc<Vec<u8>>> {
    Ok(Arc::new(std::fs::read(path)?))
}

fn settings() -> InterpreterSettings {
    let font_dir =
        PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
            .join("Fonts");
    let files = std::sync::Mutex::new(HashMap::<&'static str, Option<FontData>>::new());
    InterpreterSettings {
        font_resolver: Arc::new(move |q| match q {
            FontQuery::Standard(s) => Some(s.get_font_data()),
            FontQuery::Fallback(f) => {
                let mut names: &[&str] = &[];
                if let Some(c) = &f.character_collection {
                    names = match c.family {
                        CidFamily::AdobeGB1 => {
                            if f.is_serif {
                                &["simsun.ttc", "msyh.ttc"]
                            } else if f.is_bold {
                                &["msyhbd.ttc", "simhei.ttf", "simsun.ttc"]
                            } else {
                                &["msyh.ttc", "simsun.ttc", "simhei.ttf"]
                            }
                        }
                        CidFamily::AdobeCNS1 => &["msjh.ttc", "mingliu.ttc", "msyh.ttc"],
                        CidFamily::AdobeJapan1 => {
                            &["yugothm.ttc", "msgothic.ttc", "meiryo.ttc", "msyh.ttc"]
                        }
                        CidFamily::AdobeKorea1 => &["malgun.ttf", "gulim.ttc"],
                        _ => &[],
                    };
                }
                if names.is_empty()
                    && let Some(n) = &f.post_script_name
                {
                    let n = n.to_ascii_lowercase();
                    if [
                        "simsun", "stsong", "songti", "simhei", "yahei", "fangsong", "kaiti",
                    ]
                    .iter()
                    .any(|s| n.contains(s))
                    {
                        names = &["simsun.ttc", "msyh.ttc"];
                    }
                }
                for &name in names {
                    let mut map = files.lock().ok()?;
                    let data = map
                        .entry(name)
                        .or_insert_with(|| bytes(&font_dir.join(name)).ok().map(|d| d as FontData));
                    if let Some(data) = data {
                        return Some((data.clone(), 0));
                    }
                }
                Some(f.pick_standard_font().get_font_data())
            }
        }),
        ..Default::default()
    }
}

fn title(b: &[u8]) -> String {
    let b = &b[..b.len().min(1024)];
    let s = if b.starts_with(&[0xfe, 0xff]) || b.starts_with(&[0xff, 0xfe]) {
        let units: Vec<_> = b[2..]
            .chunks_exact(2)
            .map(|x| {
                if b[0] == 0xfe {
                    u16::from_be_bytes([x[0], x[1]])
                } else {
                    u16::from_le_bytes([x[0], x[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(b)
            .trim_start_matches('\u{feff}')
            .to_owned()
    };
    s.chars().filter(|c| !c.is_control()).collect()
}
fn outline(pdf: &Pdf) -> Option<Vec<Chapter>> {
    let xref = pdf.xref();
    let root = xref.get::<Dict>(xref.root_id())?;
    let first = root.get::<Dict>("Outlines")?.get::<Dict>("First")?;
    let ids: HashMap<_, _> = pdf
        .pages()
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((p.raw().obj_id()?, i)))
        .collect();
    let page_of = |ar: Array| {
        let mut args = ar.raw_iter();
        let index = match args.next()? {
            MaybeRef::Ref(r) => ids.get(&r.into()).copied(),
            MaybeRef::NotRef(Object::Number(n)) => usize::try_from(n.as_i64())
                .ok()
                .filter(|i| *i < pdf.pages().len()),
            _ => None,
        }?;
        let page = &pdf.pages()[index];
        let kind = args.next();
        let mut number = || match args.next()? {
            MaybeRef::NotRef(Object::Number(n)) if n.as_f64().is_finite() => Some(n.as_f64()),
            _ => None,
        };
        // Preserve the page target even if its optional coordinates are absent.
        let (left, top) = match kind {
            Some(MaybeRef::NotRef(Object::Name(name))) => match name.as_str() {
                "XYZ" => (number(), number()),
                "FitH" | "FitBH" => (None, number()),
                "FitR" => {
                    let left = number();
                    let _bottom = number();
                    let _right = number();
                    (left, number())
                }
                _ => (None, None),
            },
            _ => (None, None),
        };
        let dest = if let Some(y) = top {
            let crop = page.crop_box();
            let x = left.unwrap_or((crop.x0 + crop.x1) / 2.);
            let point = page.initial_transform(true).to_kurbo() * hayro::kurbo::Point::new(x, y);
            Destination::Pdf(point)
        } else {
            Destination::Page
        };
        Some((index, dest))
    };
    let mut named = HashMap::new();
    if let Some(dest) = root.get::<Dict>("Dests") {
        for key in dest.keys().take(12000) {
            let ar = dest
                .get::<Array>(&key)
                .or_else(|| dest.get::<Dict>(&key)?.get::<Array>("D"));
            if let Some(p) = ar.and_then(page_of) {
                named.insert(key.as_ref().to_vec(), p);
            }
        }
    }
    if let Some(dests) = root
        .get::<Dict>("Names")
        .and_then(|d| d.get::<Dict>("Dests"))
    {
        let mut queue = vec![dests];
        let mut guard = HashSet::new();
        while let Some(node) = queue.pop() {
            if guard.len() > 12000 || named.len() > 36000 {
                break;
            }
            if !guard.insert(node.data().as_ptr()) {
                continue;
            }
            if let Some(kids) = node.get::<Array>("Kids") {
                queue.extend(
                    kids.filter_iter::<Dict>()
                        .take(12000usize.saturating_sub(queue.len())),
                );
            }
            if let Some(list) = node.get::<Array>("Names") {
                let mut it = list.filter_iter::<Object>();
                while let (Some(key), Some(value)) = (it.next(), it.next()) {
                    let Object::String(k) = key else { continue };
                    let ar = match value {
                        Object::Array(ar) => Some(ar),
                        Object::Dict(d) => d.get::<Array>("D"),
                        _ => None,
                    };
                    if k.as_bytes().len() <= 1024
                        && let Some(p) = ar.and_then(page_of)
                    {
                        named.insert(k.as_bytes().to_vec(), p);
                    }
                    if named.len() >= 36000 {
                        break;
                    }
                }
            }
        }
    }
    let mut queue = vec![(first, 0)];
    let mut seen = HashSet::new();
    let mut chapters = vec![];
    while let Some((node, level)) = queue.pop() {
        if seen.len() >= 12000 {
            break;
        }
        if !seen.insert(node.data().as_ptr()) {
            continue;
        }
        if let Some(next) = node.get::<Dict>("Next") {
            queue.push((next, level));
        }
        if level < 24
            && let Some(child) = node.get::<Dict>("First")
        {
            queue.push((child, level + 1));
        }
        let Some(t) = node.get::<PdfString>("Title") else {
            continue;
        };
        let dest = node.get::<Object>("Dest").or_else(|| {
            let action = node.get::<Dict>("A")?;
            if action.get::<Name>("S")?.as_str() != "GoTo" {
                return None;
            }
            action.get::<Object>("D")
        });
        let p = match dest {
            Some(Object::Array(ar)) => page_of(ar),
            Some(Object::Name(n)) => named.get(n.as_ref()).copied(),
            Some(Object::String(k)) => named.get(k.as_bytes()).copied(),
            _ => None,
        };
        if let Some((page, destination)) = p {
            chapters.push(Chapter {
                page,
                destination,
                title: title(t.as_bytes()),
                level,
            })
        }
    }
    Some(chapters)
}

pub fn turn(rot: u8, w: f64, h: f64) -> Affine {
    match rot % 4 {
        1 => Affine::new([0., 1., -1., 0., h, 0.]),
        2 => Affine::new([-1., 0., 0., -1., w, h]),
        3 => Affine::new([0., -1., 1., 0., 0., w]),
        _ => Affine::IDENTITY,
    }
}
fn render<'a>(
    pdf: &'a Pdf,
    t: Tile,
    settings: &InterpreterSettings,
    cache: &RenderCache<'a>,
) -> Raster {
    let page = &pdf.pages()[t.page];
    let (w, h) = page.render_dimensions();
    let (w, h) = (w as f64, h as f64);
    let (rw, rh) = if t.rot % 2 == 0 { (w, h) } else { (h, w) };
    let transform = Affine::translate((-(t.x as f64), -(t.y as f64)))
        * Affine::scale_non_uniform(t.pw as f64 / rw, t.ph as f64 / rh)
        * turn(t.rot, w, h)
        * page.initial_transform(true).to_kurbo();
    let mut ctx = RenderContext::new(t.w as u16, t.h as u16);
    hayro::render_into(
        page,
        cache,
        settings,
        &RenderSettings {
            // Many scanned PDFs leave /Interpolate unset. Smooth only bitmap
            // samples, preserving native-resolution glyphs and vector paths.
            force_image_interpolation: true,
            ..Default::default()
        },
        &mut ctx,
        transform,
    );
    ctx.flush();
    let mut pixmap = Raster::new(ctx.width(), ctx.height());
    ctx.render_with(
        pixmap.target(),
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    // Swizzle once, in place. GDI accepts top-down BGRA.
    for p in pixmap.pixels_mut().chunks_exact_mut(4) {
        p.swap(0, 2)
    }
    pixmap
}
impl Worker {
    pub fn start(
        path: PathBuf,
        password: String,
        spec: crate::epub::Spec,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, requests) = mpsc::channel();
        let (out, rx) = mpsc::sync_channel(3);
        std::thread::Builder::new()
            .name("Reader".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let emit = |event| {
                    if out.send(event).is_err() {
                        return false;
                    }
                    wake();
                    true
                };
                let failure = catch_unwind(AssertUnwindSafe(|| {
                    if crate::epub::is_epub(&path) {
                        crate::epub::work(path, spec, requests, &emit)
                    } else {
                        work(path, password, requests, &emit)
                    }
                }));
                match failure {
                    Ok(Ok(())) => (),
                    Ok(Err(e)) => {
                        emit(e);
                    }
                    Err(_) => {
                        emit(Event::Failed("文档处理失败，请尝试其他文件。".into()));
                    }
                }
            })?;
        Ok(Self { tx, rx })
    }
}
fn work(
    path: PathBuf,
    password: String,
    requests: Receiver<Task>,
    emit: &impl Fn(Event) -> bool,
) -> Result<(), Event> {
    let data = bytes(&path).map_err(|e| {
        Event::Failed(match e.kind() {
            io::ErrorKind::NotFound => "文件已移动或不存在，历史记录仍会保留。".into(),
            io::ErrorKind::PermissionDenied => "无法读取文件，请检查访问权限。".into(),
            _ => format!("无法读取此文件。{e}"),
        })
    })?;
    let mut pdf = Pdf::new_with_password(data.clone(), &password).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => Event::Password,
        _ => Event::Failed("无法打开 PDF，文件可能已损坏或加密格式不受支持。".into()),
    })?;
    if pdf.pages().is_empty() {
        return Err(Event::Failed("文档中没有可阅读的页面。".into()));
    }
    let dims = pdf
        .pages()
        .iter()
        .map(|p| {
            let (a, b) = p.render_dimensions();
            (a as f64, b as f64)
        })
        .collect();
    let toc = catch_unwind(AssertUnwindSafe(|| outline(&pdf)))
        .ok()
        .flatten()
        .unwrap_or_default();
    if !emit(Event::Opened(Info {
        dims,
        toc,
        epub: None,
    })) {
        return Ok(());
    }
    let settings = settings();
    let mut targets: VecDeque<Tile> = VecDeque::new();
    let mut deferred = false;
    let mut paper = None;
    let mut text_pages: VecDeque<usize> = VecDeque::new();
    let mut search: Option<Lookup> = None;

    let mut seen = HashSet::new();
    let mut decoded = 0usize;
    'document: loop {
        // Page streams in Hayro are memoized in Pdf itself. Recycle the parsed
        // document after a large walk, keeping the same backing mapping.
        let mut cache = RenderCache::new();
        let mut text_cache = InterpreterCache::new();
        let mut count = 0;
        loop {
            // During zoom or a live resize, reuse the last raster on screen and keep
            // only the latest set of requested tiles. Idle readers block on recv.
            let task = if deferred {
                match requests.recv_timeout(std::time::Duration::from_millis(35)) {
                    Ok(t) => Some(t),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break 'document,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        deferred = false;
                        None
                    }
                }
            } else if targets.is_empty() && text_pages.is_empty() && search.is_none() {
                match requests.recv() {
                    Ok(t) => Some(t),
                    Err(_) => break 'document,
                }
            } else {
                // try_iter alone hides disconnection. A search with no hit
                // would otherwise keep the old book mapped until its last page.
                match requests.try_recv() {
                    Ok(t) => Some(t),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => break 'document,
                }
            };
            for task in task.into_iter().chain(requests.try_iter()) {
                match task {
                    Task::BookmarkTitle(id, i) => {
                        let text = catch_unwind(AssertUnwindSafe(|| {
                            crate::find::page_text(&pdf.pages()[i], &settings, &text_cache)
                                .excerpt()
                        }))
                        .unwrap_or_default();
                        if !emit(Event::BookmarkTitle(id, text)) {
                            break 'document;
                        }
                    }
                    Task::Reflow(_) | Task::Picture(..) => (),
                    Task::Draw {
                        tiles,
                        defer,
                        paper: color,
                    } => {
                        paper = color;
                        deferred = defer && !tiles.is_empty();
                        targets = tiles.into();
                    }
                    Task::Text(list) => text_pages = list.into(),
                    Task::Find(q) => search = q,
                }
            }
            if deferred {
                continue;
            }
            let idx = if let Some(t) = targets.pop_front() {
                let mut bitmap =
                    catch_unwind(AssertUnwindSafe(|| render(&pdf, t, &settings, &cache))).ok();
                if let (Some(color), Some(pic)) = (paper, bitmap.as_mut()) {
                    crate::settings::PaperMap::new(color).recolor(pic.pixels_mut());
                }
                if bitmap.is_none() {
                    cache = RenderCache::new();
                }
                if !emit(Event::Image(t, bitmap, paper)) {
                    break 'document;
                }

                t.page
            } else if let Some(i) = text_pages.pop_front() {
                let layer = catch_unwind(AssertUnwindSafe(|| {
                    crate::find::page_text(&pdf.pages()[i], &settings, &text_cache)
                }))
                .unwrap_or_else(|_| PageText::failed());
                if !emit(Event::Text(i, layer)) {
                    break 'document;
                }
                i
            } else if let Some(mut q) = search.take() {
                let n = pdf.pages().len();
                let i = q.page(n);
                let hit = catch_unwind(AssertUnwindSafe(|| {
                    q.scan(&pdf.pages()[i], i, &settings, &text_cache)
                }))
                .ok()
                .flatten();
                q.step += 1;
                if hit.is_some() || q.step > n || (q.step == n && q.after.is_none()) {
                    if !emit(Event::Found(q.id, hit)) {
                        break 'document;
                    }
                } else {
                    search = Some(q)
                }
                i
            } else {
                continue;
            };
            if seen.insert(idx) {
                decoded += pdf.pages()[idx].page_stream().map_or(0, |s| s.len());
            }
            count += 1;
            if count >= 32 {
                cache = RenderCache::new();
                text_cache = InterpreterCache::new();
                count = 0
            }
            if decoded > 14 * 1024 * 1024 && seen.len() > 1 {
                break;
            }
        }
        drop(cache);
        drop(text_cache);
        seen.clear();
        decoded = 0;
        pdf = Pdf::new_with_password(data.clone(), &password)
            .map_err(|_| Event::Failed("重新载入文档失败。".into()))?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn disconnected_readers_abandon_background_search_on_both_formats() {
    use crate::{
        epub,
        tests::{Temp, epub_fixture, sample},
        view::bx,
    };
    let t = Temp::new();
    for (name, data) in [
        ("search.pdf", sample(12)),
        ("search.epub", epub_fixture(true)),
    ] {
        let path = t.0.join(name);
        std::fs::write(&path, data).unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(Task::Find(Some(Lookup {
            id: 1,
            query: "absent-451".into(),
            from: 0,
            prev: false,
            after: None,
            step: 0,
        })))
        .unwrap();
        drop(tx);
        let emit = |event| {
            let Event::Opened(info) = event else {
                panic!("a closed book finished a stale search")
            };
            assert!(info.dims.len() > 1);
            true
        };
        let result = if epub::is_epub(&path) {
            let spec = epub::Spec::new(
                bx(0, 0, 700, 500),
                1.,
                &Default::default(),
                false,
                Default::default(),
            );
            epub::work(path, spec, rx, &emit)
        } else {
            work(path, String::new(), rx, &emit)
        };
        assert!(result.is_ok());
    }
}
