use super::{app::*, history::*, view::*};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
pub struct Temp(pub PathBuf);
impl Temp {
    pub fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "lito-reader-tests-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
// A real PDF with nested outline destinations, a coloured square and Helvetica.
pub fn sample(n: usize) -> Vec<u8> {
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>".into(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {n} >>",
            (0..n)
                .map(|i| format!("{} 0 R", i * 2 + 6))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /Outlines /First 5 0 R /Last 5 0 R /Count 1 >>".into(),
        format!(
            "<< /Title <FEFF7B2C4E007AE0> /Parent 4 0 R /Dest [{} 0 R /Fit] >>",
            if n > 1 { 8 } else { 6 }
        ),
    ];
    for i in 0..n {
        let data = format!(
            "0.1 0.4 0.3 rg 24 660 300 44 re f 0 0 0 rg BT /F1 26 Tf 26 600 Td (Paper {:05}) Tj ET",
            i + 1
        );
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 540 740] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",i*2+7));
        objs.push(format!(
            "<< /Length {} >>\nstream\n{data}\nendstream",
            data.len()
        ));
    }
    make_pdf(&objs)
}
fn make_pdf(objs: &[String]) -> Vec<u8> {
    let mut s = "%PDF-1.7\n".to_string();
    let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for (i, body) in objs.iter().enumerate() {
        x += &format!("{:010} 00000 n \n", s.len());
        s += &format!("{} 0 obj\n{body}\nendobj\n", i + 1);
    }
    s += &format!(
        "{x}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        objs.len() + 1,
        s.len()
    );
    s.into_bytes()
}
// A black/white bitmap deliberately omitting PDF's optional /Interpolate flag.
fn bitmap_pdf(width: usize, height: usize, cells: &[u8]) -> Vec<u8> {
    assert_eq!(width * height, cells.len());
    let mut hex = cells.iter().map(|x| format!("{x:02X}")).collect::<String>();
    hex.push('>');
    let draw = format!("q {width} 0 0 {height} 0 0 cm /Im Do Q");
    make_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>"
        ),
        format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()),
        format!(
            "<< /Type /XObject /Subtype /Image /ColorSpace /DeviceGray /Width {width} /Height {height} /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{hex}\nendstream",
            hex.len()
        ),
    ])
}
pub fn wait(a: &mut App) {
    let start = Instant::now();
    loop {
        a.poll();
        if a.opening.is_none()
            && a.book.as_ref().is_none_or(|b| {
                b.requested.is_none()
                    && b.picture.as_ref().is_none_or(|p| p.image.is_some())
                    && !b.finding
                    && b.selection.as_ref().is_none_or(|s| s.idle())
                    && b.tiles.iter().all(|k| b.cache.iter().any(|(t, _)| k == t))
            })
        {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "worker timed out"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
}
#[test]
fn enlarged_pdf_image_blends_edges_even_without_interpolate() {
    let d = Temp::new();
    let file = d.0.join("scan.pdf");
    let cells: Vec<u8> = (0..32 * 32)
        .map(|n| if n % 32 > n / 32 { 255 } else { 0 })
        .collect();
    fs::write(&file, bitmap_pdf(32, 32, &cells)).unwrap();
    let mut a = App::new(d.0.join("history.json"), false);
    a.resize(208, 300, 1.);
    a.open(file, String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    let (t, img) = b.cache.front().unwrap();
    assert_eq!((t.w, t.h), (160, 160));
    let row = &img.as_ref().unwrap().pixels()[80 * 160 * 4..81 * 160 * 4];
    let luma: Vec<_> = row.chunks_exact(4).map(|p| p[0]).collect();
    assert_eq!((luma[10], luma[150]), (0, 255));
    assert!(
        luma[70..90]
            .iter()
            .filter(|&&v| (5..250).contains(&v))
            .count()
            >= 3
    );
    assert!(luma.windows(2).all(|p| p[0] <= p[1]));
}
#[test]
fn zoom_preview_interpolates_and_clips_to_viewport() {
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    a.resize(20, 10, 1.);
    let mut buf = vec![17; 20 * 10 * 4];
    let mut image = crate::raster::Raster::new(2, 1);
    image
        .pixels_mut()
        .copy_from_slice(&[0, 0, 0, 255, 255, 255, 255, 255]);
    let mut p = crate::draw::PaintUi::new(&a, &mut buf);
    p.preview(bx(-2, 0, 20, 10), bx(2, 2, 14, 6), &image);
    let at = |x: usize, y: usize| buf[(20 * y + x) * 4];
    assert_eq!((at(1, 5), at(16, 5), at(8, 1), at(8, 8)), (17, 17, 17, 17));
    assert_eq!((at(2, 5), at(15, 5)), (0, 255));
    assert!(at(7, 5) > 95 && at(7, 5) < 128 && at(8, 5) > 128 && at(8, 5) < 160);
}
#[test]
fn help_labels_match_bindings_and_toggle_on_home_screen() {
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    a.resize(524, 390, 1.);
    let mut buf = vec![0; (a.w * a.h * 4) as usize];
    let home = crate::ui::render(&a, &mut buf);
    assert!(home.labels.iter().any(|l| l.text.contains("Ctrl + /")));
    a.act(Action::Help);
    assert_eq!(a.panel, Panel::Help);
    let layout = crate::ui::render(&a, &mut buf);
    for expected in ["Ctrl + /", "F11 或 Alt + Enter", "Esc"] {
        let label = layout.labels.iter().find(|l| l.text == expected).unwrap();
        assert!(label.rect.h >= label.size && label.rect.bottom() <= a.h);
    }
    a.act(Action::Help);
    assert_eq!(a.panel, Panel::None);
}
#[test]
fn zoom_bindings_have_their_own_rows_at_small_window_sizes() {
    use crate::draw::Align;
    let dir = Temp::new();
    let mut a = App::new(dir.0.join("history.json"), false);
    a.act(Action::Help);
    for scale in [1., 1.25, 1.5, 1.75, 2., 2.5] {
        for (width, height) in [(524, 350), (536, 416), (720, 540)] {
            a.resize(
                (width as f64 * scale) as i32,
                (height as f64 * scale) as i32,
                scale,
            );
            let mut buf = vec![0; (a.w * a.h * 4) as usize];
            let layout = crate::ui::render(&a, &mut buf);
            let mut last_bottom = 0;
            for key in layout.labels.iter().filter(|l| l.align == Align::Right) {
                let row = key.rect;
                let left = layout
                    .labels
                    .iter()
                    .find(|l| l.align == Align::Left && l.rect.y == row.y)
                    .unwrap();
                assert!(left.rect.right() + a.d(10) <= row.x);
                assert!(row.y >= last_bottom && row.bottom() <= a.h && row.right() <= a.w);
                assert!(row.h >= key.size + a.d(4) && row.w >= a.d(200));
                last_bottom = row.bottom();
            }
            let mut y = -1;
            for (label, key) in [
                ("适合整页", "Ctrl + 0"),
                ("实际大小（100%）", "Ctrl + 1"),
                ("适合宽度", "Ctrl + 2"),
            ] {
                let find = |s: &str| layout.labels.iter().find(|l| l.text == s).unwrap().rect;
                let r = find(key);
                assert!(r.y > y);
                assert_eq!(r.y, find(label).y);
                y = r.y;
            }
        }
    }
}
#[test]
fn tab_reclaims_space_and_restores_sidebar_and_position() {
    let d = Temp::new();
    let file = d.0.join("book.pdf");
    fs::write(&file, sample(7)).unwrap();
    let mut a = App::new(d.0.join("history.json"), false);
    a.act(Action::ToggleControls);
    assert!(!a.controls_hidden);
    a.open(file, String::new(), || {});
    wait(&mut a);
    a.act(Action::Sidebar);
    a.act(Action::Jump(2));
    a.wheel(500, 300, 3., false, false);
    let area = a.area();
    let before = a.book.as_ref().unwrap().view.position();
    assert!(area.x > 0 && area.y > 0 && area.bottom() < a.h);
    let mut buf = vec![0; (a.w * a.h * 4) as usize];
    a.act(Action::ToggleControls);
    assert_eq!(a.area(), bx(0, 0, 1024, 788));
    assert_eq!(a.book.as_ref().unwrap().view.area, a.area());
    let layout = crate::ui::render(&a, &mut buf);
    assert_eq!(layout.zones, vec![(a.area(), Action::Canvas)]);
    a.act(Action::ToggleControls);
    assert_eq!(a.area(), area);
    let after = a.book.as_ref().unwrap().view.position();
    assert_eq!(before.page, after.page);
    assert!((before.in_page - after.in_page).abs() < 0.001);
    let layout = crate::ui::render(&a, &mut buf);
    for action in [
        Action::Progress,
        Action::Select(0),
        Action::Open,
        Action::Track,
    ] {
        assert!(layout.rect(action).w > 0, "{action:?}");
    }
    a.act(Action::Help);
    assert!(
        crate::ui::render(&a, &mut buf)
            .labels
            .iter()
            .any(|l| l.text == "Tab")
    );
    a.act(Action::Cancel);
    a.set_fullscreen(true);
    a.resize(1920, 1080, 1.);
    assert!(a.controls_hidden);
    a.act(Action::ToggleControls);
    assert!(a.full && !a.controls_hidden);
    a.set_fullscreen(false);
    a.resize(1024, 788, 1.);
    assert_eq!(a.area(), area);
    a.act(Action::ToggleControls);
    a.set_fullscreen(true);
    a.act(Action::ToggleControls);
    a.set_fullscreen(false);
    a.relayout();
    assert!(a.controls_hidden && !a.full);
    a.act(Action::Sidebar);
    assert!(a.side() > 0);
    a.act(Action::ToggleControls);
    a.act(Action::History);
    assert!(!a.controls_hidden && a.status() > 0 && a.bar() > 0);
}
#[test]
fn zoom_point() {
    let mut v = View::new(
        vec![(400., 600.); 12],
        bx(0, 50, 960, 700),
        1.,
        Default::default(),
    );
    v.go(7);
    let before = v.rect(7);
    v.zoom_at(Zoom::Percent(334.), Some((380, 200)));
    let after = v.rect(7);
    assert!(
        ((380 - before.x) as f64 / before.w as f64 - (380 - after.x) as f64 / after.w as f64).abs()
            < 0.002
    );
    assert!(
        ((200 - before.y) as f64 / before.h as f64 - (200 - after.y) as f64 / after.h as f64).abs()
            < 0.002
    );
    for t in v.tiles() {
        assert!(t.bytes() <= 8_800_000)
    }
}
#[test]
fn history_merge_and_remove() {
    let tmp = Temp::new();
    let p = tmp.0.join("history.json");
    let mut a = Library::new(p.clone());
    let mut b = Library::new(p.clone());
    for (lib, file) in [(&mut a, "书a.pdf"), (&mut b, "书b.pdf")] {
        lib.edit(Change::Book(Entry {
            path: file.into(),
            ..Default::default()
        }));
        lib.flush().unwrap()
    }
    assert_eq!(b.data.recent.len(), 2);
    a.edit(Change::Remove("书a.pdf".into()));
    a.flush().unwrap();
    assert_eq!(a.data.recent.len(), 1);
    b.edit(Change::Clear);
    b.flush().unwrap();
    assert!(History::read(&p).unwrap().recent.is_empty());
    fs::write(&p, b"bad history").unwrap();
    a.edit(Change::Clear);
    assert!(a.flush().is_err());
    assert_eq!(fs::read(&p).unwrap(), b"bad history");
    let mut missing = Library::new(tmp.0.join("missing/history.json"));
    missing.edit(Change::Clear);
    assert!(missing.flush().is_err())
}
#[test]
fn window_placement() {
    let tmp = Temp::new();
    let p = tmp.0.join("config.json");
    let c = Config {
        x: -1600,
        y: 112,
        width: 930,
        height: 766,
        dpi: 96,
        maximized: true,
        dark: true,
        ..Default::default()
    };
    atomic(&p, &c).unwrap();
    let c2 = Config::read(&p);
    assert_eq!(c, c2);
    assert_eq!(
        c.place(bx(-1920, 0, 1920, 1040), 96),
        bx(-1600, 112, 930, 766)
    );
    let r = c.place(bx(0, 0, 1600, 860), 120);
    assert!(r.x >= -10 && r.bottom() <= 870 && r.w == 1163);
}
#[test]
fn rendered_history_roundtrip() {
    let d = Temp::new();
    let file = d.0.join("中文 读本.pdf");
    let json = d.0.join("history.json");
    let pdf = sample(48);
    fs::write(&file, &pdf).unwrap();
    let mut a = App::new(json.clone(), false);
    a.open(file.clone(), String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.toc[0].title, "第一章");
    assert_eq!(b.toc[0].page, 1);
    let pixels = b.cache.front().unwrap().1.as_ref().unwrap().pixels();
    assert!(
        pixels
            .chunks_exact(4)
            .any(|b| b[1] > 90 && b[2] < 54 && b[1] < 135)
    );
    a.act(Action::Find);
    a.search("PAPER 00038".into(), false);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.hit.as_ref().unwrap().page, 37);
    let r = b.hit_rects()[0];
    assert!(r.w > 90 && r.h > 14 && r.y >= b.view.area.y, "{r:?}");
    a.act(Action::Cancel);
    a.act(Action::Jump(17));
    a.act(Action::Plus);
    a.wheel(500, 380, 6., false, false);
    wait(&mut a);
    let pos = a.book.as_ref().unwrap().view.position();
    assert_eq!(pos.page, 18);
    assert!(pos.in_page > 0.06);
    a.save();
    drop(a);
    let mut a = App::new(json, false);
    a.resize(870, 670, 1.5);
    a.open(file.clone(), String::new(), || {});
    wait(&mut a);
    let new = a.book.as_ref().unwrap().view.position();
    assert_eq!(pos.page, new.page);
    assert!((new.in_page - pos.in_page).abs() < 0.001);
    assert_eq!(new.zoom, pos.zoom);
    a.act(Action::Rotate);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().view.rot, 1);
    a.act(Action::History);
    assert_eq!(a.lib.data.recent.len(), 1);
    a.act(Action::Remove(0));
    assert_eq!(a.lib.data.recent.len(), 0);
    assert_eq!(fs::read(&file).unwrap(), pdf);
}
#[test]
fn rapid_seek_bounded_cache() {
    let d = Temp::new();
    let file = d.0.join("long.pdf");
    fs::write(&file, sample(1000)).unwrap();
    let mut a = App::new(d.0.join("history.json"), false);
    a.open(file, String::new(), || {});
    wait(&mut a);
    a.act(Action::FitPage);
    for i in (0..1000).step_by(51) {
        a.act(Action::Jump(i));
        wait(&mut a);
        assert!(a.book.as_ref().unwrap().used <= CACHE);
    }
    for i in 0..450 {
        a.act(Action::Jump(i * 2));
    }
    a.act(Action::Jump(999));
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.view.progress(), 100.);
    assert!(b.used <= CACHE);
    assert!(b.cache.iter().all(|t| t.1.is_some()));
}
#[test]
fn invalid_pdf_not_recorded() {
    let d = Temp::new();
    let bad = d.0.join("invalid.pdf");
    let mut a = App::new(d.0.join("history.json"), false);
    for _ in 0..2 {
        a.open(bad.clone(), String::new(), || {});
        wait(&mut a);
        assert!(a.book.is_none() && !a.notice.is_empty());
        a.save();
        assert!(a.lib.data.recent.is_empty());
        fs::write(&bad, b"no PDF").unwrap();
    }
}
#[test]
fn stale_zoom_and_last_page_offset() {
    let tmp = Temp::new();
    let file = tmp.0.join("rapid.pdf");
    fs::write(&file, sample(7)).unwrap();
    let mut a = App::new(tmp.0.join("history.json"), false);
    a.open(file.clone(), String::new(), || {});
    wait(&mut a);
    for _ in 0..30 {
        a.act(Action::FitPage);
        a.change(|v| v.zoom_at(Zoom::Percent(600.), Some((512, 328))));
        a.act(Action::FitWidth);
    }
    wait(&mut a);
    a.act(Action::Jump(6));
    a.change(|v| v.scroll(v.max_y - 28, 0));
    wait(&mut a);
    let old = a.book.as_ref().unwrap().view.y;
    a.act(Action::History);
    a.open(file, String::new(), || {});
    wait(&mut a);
    let new = &a.book.as_ref().unwrap().view;
    assert_eq!(old, new.y);
    assert!(new.progress() < 100.);
}
#[test]
fn same_filename_in_distinct_folders() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    let mut files = Vec::new();
    for (i, folder) in ["第一册", "第二册"].iter().enumerate() {
        let p = tmp.0.join(folder);
        fs::create_dir(&p).unwrap();
        let path = p.join("book.pdf");
        fs::write(&path, sample(15)).unwrap();
        a.open(path.clone(), String::new(), || {});
        wait(&mut a);
        a.act(Action::Jump(5 + i));
        files.push(path);
    }
    a.act(Action::History);
    for (i, path) in files.into_iter().enumerate() {
        assert_eq!(a.lib.data.find(&path).unwrap().position.page, 6 + i);
    }
    a.act(Action::Clear);
    a.act(Action::Cancel);
    assert_eq!(a.lib.data.recent.len(), 2);
    a.act(Action::Clear);
    a.act(Action::Confirm);
    assert_eq!(a.lib.data.recent.len(), 0);
    assert!(
        History::read(&tmp.0.join("history.json"))
            .unwrap()
            .recent
            .is_empty()
    )
}
#[test]
fn recycling_document_at_zoom() {
    let tmp = Temp::new();
    let path = tmp.0.join("test.pdf");
    fs::write(&path, sample(8)).unwrap();
    let mut a = App::new(tmp.0.join("history.json"), false);
    a.open(path, String::new(), || {});
    wait(&mut a);
    a.change(|v| v.zoom_at(Zoom::Percent(640.), None));
    wait(&mut a);
    for i in 0..14 {
        a.change(|v| v.scroll((i % 7) * 999, (i as i32 % 2) * 1000 - 500));
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(b.cache.iter().all(|t| t.1.is_some()));
        assert!(b.used <= CACHE.max(b.tiles.iter().map(|k| k.bytes()).sum()));
    }
}
#[test]
fn config_preserves_foreign_json() {
    let tmp = Temp::new();
    let p = tmp.0.join("config.json");
    let cfg = Config::default();
    cfg.save_on_exit(&p, &Config::default()).unwrap();
    for original in [b"{".as_slice(), br#"{"application":"other"}"#.as_slice()] {
        fs::write(&p, original).unwrap();
        assert!(
            cfg.save_on_exit(
                &p,
                &Config {
                    dark: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(&p).unwrap(), original)
    }
}
#[test]
fn control_layout() {
    let d = Temp::new();
    let file = d.0.join("book.pdf");
    fs::write(&file, sample(2)).unwrap();
    let mut a = App::new(d.0.join("history.json"), false);
    a.open(file, String::new(), || {});
    wait(&mut a);
    for (width, dpi) in [(524, 1.), (620, 1.25), (720, 1.5), (940, 1.75), (1080, 2.)] {
        a.resize((width as f64 * dpi) as i32, (465. * dpi) as i32, dpi);
        let mut img = vec![0; (a.w * a.h * 4) as usize];
        let layout = crate::ui::render(&a, &mut img);
        for act in [
            Action::Go,
            Action::Open,
            Action::Find,
            Action::TextMode,
            Action::History,
            Action::Full,
            Action::FitWidth,
            Action::FitPage,
            Action::Sidebar,
            Action::Plus,
            Action::Minus,
        ] {
            let r = layout.rect(act);
            assert!(r.w > 0 && r.right() <= a.w);
            assert_eq!(act, layout.at(r.x + r.w / 2, r.y + r.h / 2))
        }
    }
}
#[test]
fn search_forward_and_back() {
    let d = Temp::new();
    let file = d.0.join("book.pdf");
    fs::write(&file, sample(4)).unwrap();
    let mut a = App::new(d.0.join("history.json"), false);
    a.open(file, String::new(), || {});
    wait(&mut a);
    a.act(Action::Find);
    for (dir, i) in [(false, 0), (false, 1), (true, 0), (true, 3), (false, 0)] {
        a.search("Paper".into(), dir);
        wait(&mut a);
        assert_eq!(a.book.as_ref().unwrap().hit.as_ref().unwrap().page, i);
    }
    a.search("missing".into(), false);
    wait(&mut a);
    assert!(a.book.as_ref().unwrap().hit.is_none());
}
#[test]
fn check_extra_pdf_if_configured() {
    let Some(file) = std::env::var_os("READER_TEST_PDF") else {
        return;
    };
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    a.open(file.into(), String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.cache.iter().all(|t| t.1.is_some()));
    if let Ok(word) = std::env::var("READER_TEST_TEXT") {
        a.act(Action::Find);
        a.search(word, false);
        wait(&mut a);
        assert!(a.book.as_ref().unwrap().hit.is_some());
    }
}

// Positions below are expressed in the unrotated PDF page's top-left system.
fn select_point(a: &mut App, i: usize, x: f64, y: f64, start: bool) {
    let book = a.book.as_mut().unwrap();
    let v = &book.view;
    let r = v.rect(i);
    let (u, v) = match v.rot {
        0 => (x / v.dims[i].0, y / v.dims[i].1),
        1 => (1. - y / v.dims[i].1, x / v.dims[i].0),
        2 => (1. - x / v.dims[i].0, 1. - y / v.dims[i].1),
        _ => (y / v.dims[i].1, 1. - x / v.dims[i].0),
    };
    book.select_at(
        r.x + (u * r.w as f64).round() as i32,
        r.y + (v * r.h as f64).round() as i32,
        start,
    );
}
fn selected(a: &mut App) -> Result<String, &'static str> {
    a.book.as_mut().unwrap().copy_selection();
    wait(a);
    a.book
        .as_mut()
        .unwrap()
        .selection
        .as_mut()
        .unwrap()
        .take_copy()
        .unwrap()
}
fn loaded(a: &mut App, path: PathBuf, pdf: Vec<u8>) {
    fs::write(&path, &pdf).unwrap();
    a.open(path, String::new(), || {});
    wait(a);
    assert!(a.book.as_ref().unwrap().selection.is_none());
    a.act(Action::TextMode);
}
#[test]
fn select_reverse_zoom_rotate_and_toggle() {
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    let file = d.0.join("selection.pdf");
    loaded(&mut a, file.clone(), sample(1));
    // Start while the worker may still be extracting text.
    select_point(&mut a, 0, 225., 130., true);
    select_point(&mut a, 0, 23., 130., false);
    assert_eq!(selected(&mut a).unwrap(), "Paper 00001");
    a.act(Action::FitPage);
    a.act(Action::ToggleControls);
    for rot in 0..4 {
        a.resize(1150, 860, 1.25);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        let rects = b.selection.as_ref().unwrap().rects(&b.view);
        assert_eq!(rects.len(), 1);
        assert_eq!(rot % 2 == 0, rects[0].w > rects[0].h);
        assert_eq!(selected(&mut a).unwrap(), "Paper 00001");
        select_point(&mut a, 0, 25., 130., true);
        select_point(&mut a, 0, 94., 130., false);
        assert_eq!(selected(&mut a).unwrap(), "Paper");
        select_point(&mut a, 0, 25., 130., true);
        select_point(&mut a, 0, 224., 130., false);
        a.act(Action::Rotate);
    }
    a.act(Action::TextMode);
    assert!(a.book.as_ref().unwrap().selection.is_none());
    assert_eq!(fs::read(file).unwrap(), sample(1));
}
#[test]
fn selection_preserves_case_word_gaps_and_line_breaks() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    let draw = "BT /F1 18 Tf 32 235 Td (My  PDF) Tj 0 -32 Td [(Rust) -280 (Hayro)] TJ ET";
    let pdf=make_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 300] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{draw}\nendstream",draw.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into()
    ]);
    loaded(&mut a, tmp.0.join("lines.pdf"), pdf);
    wait(&mut a);
    select_point(&mut a, 0, 30., 59., true);
    select_point(&mut a, 0, 200., 92., false);
    assert_eq!(selected(&mut a).unwrap(), "My  PDF\r\nRust Hayro");
    let b = a.book.as_ref().unwrap();
    let marks = b.selection.as_ref().unwrap().rects(&b.view);
    assert_eq!(marks.len(), 2);
    let mut pixels = vec![0; (a.w * a.h * 4) as usize];
    crate::ui::render(&a, &mut pixels);
    let idx = ((marks[0].y + 1) * a.w + marks[0].x + 1) as usize * 4;
    assert!(pixels[idx] > pixels[idx + 2]); // Blue highlight on white paper (BGRA).
    select_point(&mut a, 0, 100., 90., true);
    assert!(selected(&mut a).is_err());
    a.act(Action::Find);
    a.search("mypdf".into(), false);
    wait(&mut a);
    assert!(a.book.as_ref().unwrap().hit.is_some());
}
#[test]
fn selection_crosses_offscreen_pages_and_cancels_safely() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    loaded(&mut a, tmp.0.join("range.pdf"), sample(8));
    a.act(Action::Jump(4));
    select_point(&mut a, 4, 209., 131., true);
    a.act(Action::Jump(0));
    select_point(&mut a, 0, 22., 131., false);
    assert_eq!(
        selected(&mut a).unwrap(),
        "Paper 00001\r\nPaper 00002\r\nPaper 00003\r\nPaper 00004\r\nPaper 00005"
    );
    a.book.as_mut().unwrap().copy_selection();
    a.act(Action::TextMode);
    a.act(Action::TextMode);
    wait(&mut a);
    let s = a.book.as_mut().unwrap().selection.as_mut().unwrap();
    assert!(s.take_copy().is_none() && !s.has_range());
}
#[test]
fn image_only_pdf_has_no_copyable_text() {
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    loaded(&mut a, d.0.join("scan.pdf"), bitmap_pdf(8, 8, &[0; 64]));
    select_point(&mut a, 0, 0., 0., true);
    select_point(&mut a, 0, 7., 5., false);
    assert!(selected(&mut a).is_err());
    let b = a.book.as_ref().unwrap();
    assert!(b.selection.as_ref().unwrap().rects(&b.view).is_empty());
}

pub fn epub_fixture(v3: bool) -> Vec<u8> {
    epub_with_cover(v3, false)
}
fn epub_with_cover(v3: bool, cover: bool) -> Vec<u8> {
    let first = if cover {
        r#"<itemref idref="img"/>"#
    } else {
        ""
    };
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(Cursor::new(vec![]));
    let mut add = |name: &str, data: &[u8]| {
        let method = if name == "mimetype" {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        writer
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(method),
            )
            .unwrap();
        writer.write_all(data).unwrap();
    };
    add("mimetype", b"application/epub+zip");
    add("META-INF/container.xml",br#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#);
    let nav = if v3 {
        add("OEBPS/nav.xhtml",r#"<!DOCTYPE html><html xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="Text/start.xhtml">第一章　海风</a><ol><li><a href="Text/start.xhtml#pier">码头</a></li></ol></li><li><a href="Text/end.xhtml">第二章　归途</a></li></ol></nav></body></html>"#.as_bytes());
        r#"<item id="toc" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#
    } else {
        add("OEBPS/toc.ncx",r#"<!DOCTYPE ncx PUBLIC "ncx" "ncx.dtd"><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap><navPoint><navLabel><text>第一章　海风</text></navLabel><content src="Text/start.xhtml"/><navPoint><navLabel><text>码头</text></navLabel><content src="Text/start.xhtml#pier"/></navPoint></navPoint><navPoint><navLabel><text>第二章　归途</text></navLabel><content src="Text/end.xhtml"/></navPoint></navMap></ncx>"#.as_bytes());
        r#"<item id="toc" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#
    };
    add("OEBPS/package.opf",format!(r#"<package xmlns="http://www.idpf.org/2007/opf" version="{}"><manifest>{nav}<item id="a" href="Text/start.xhtml" media-type="application/xhtml+xml"/><item id="b" href="Text/end.xhtml" media-type="application/xhtml+xml"/><item id="img" href="Images/ill%20a.png" media-type="image/png"/></manifest><spine toc="toc">{first}<itemref idref="a"/><itemref idref="b"/></spine></package>"#,if v3{"3.0"}else{"2.0"}).as_bytes());
    let story = "<p>清晨六点，我沿着海岸走到旧码头。天还没有完全亮，卖咖啡的小店已经开了门。店主把纸杯递给我，指了指海上的一条白线。</p><p>“那是从岛上回来的第一班船。”他说。</p><p>潮水慢慢退去，木桩上露出一圈青苔。风里有盐和烘焙的香味，我在长椅上坐下，把昨天没有读完的书翻到折角的那一页。</p><p>船靠岸的时候，阳光刚好越过防波堤。一位穿浅蓝衬衫的老人推着自行车走过，后座绑着一只藤箱，箱盖上露出两片绿叶。</p>";
    add("OEBPS/Text/start.xhtml",format!(r#"<!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml"><head><title>海岸</title><style>unsearchable</style></head><body><h1>第一章　海风</h1>{}<h2 id="pier">码头</h2><p>Sea&nbsp;Breeze<br/>慢慢读。</p><img src="../Images/ill%20a.png"/></body></html>"#,story.repeat(12)).as_bytes());
    add("OEBPS/Text/end.xhtml",r#"<html><body><h1>第二章　归途</h1><script>unsearchable</script><p>风停了，灯塔亮了。</p></body></html>"#.as_bytes());
    // A known RGB swatch tests channel order without depending on the app artwork.
    let mut swatch = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut swatch, 2, 2);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[244, 126, 26].repeat(4)).unwrap();
    }
    add("OEBPS/Images/ill a.png", &swatch);
    writer.finish().unwrap().into_inner()
}
#[test]
fn epub2_and_3_toc_spine_images_and_search() {
    for modern in [false, true] {
        let tmp = Temp::new();
        let mut a = App::new(tmp.0.join("history.json"), false);
        let file = tmp.0.join("航海.EpUb");
        let bytes = epub_fixture(modern);
        fs::write(&file, &bytes).unwrap();
        a.open(file.clone(), String::new(), || {});
        wait(&mut a);
        assert!(a.is_epub(), "{}", a.notice);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.toc.len(), 3);
        assert_eq!(b.toc[0].page, 0);
        assert_eq!(b.toc[1].level, 1);
        let pier = b.toc[1].page;
        let last = b.view.pages.len() - 1;
        assert!(pier > 1 && pier < last - 1);
        assert_eq!(b.toc[2].page, last);
        assert_eq!(b.view.zoom, Zoom::Page);
        a.act(Action::Jump(last - 1));
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        let pixels = b.cache.front().unwrap().1.as_ref().unwrap().pixels();
        assert!(pixels.chunks_exact(4).any(|p| p == [26, 126, 244, 255]));
        a.search("SeaBREEZE".into(), false);
        wait(&mut a);
        assert_eq!(a.book.as_ref().unwrap().hit.as_ref().unwrap().page, pier);
        a.act(Action::Find);
        a.search("灯塔".into(), false);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.hit.as_ref().unwrap().page, b.view.pages.len() - 1);
        assert!(b.hit_rects().iter().all(|r| r.intersect(b.view.area).w > 0));
        a.act(Action::TextMode);
        wait(&mut a);
        let hit = a.book.as_ref().unwrap().hit.as_ref().unwrap();
        let page = hit.page;
        let rect = hit.boxes[0];
        select_point(&mut a, page, rect.x0 + 1., rect.center().y, true);
        select_point(&mut a, page, rect.x1 - 1., rect.center().y, false);
        assert_eq!(selected(&mut a).unwrap(), "灯塔");
        a.search("unsearchable".into(), false);
        wait(&mut a);
        assert!(a.book.as_ref().unwrap().hit.is_none());
        a.act(Action::History);
        assert_eq!(bytes, fs::read(&file).unwrap());
    }
}
#[test]
fn epub_reflow_anchor_font_and_config_roundtrip() {
    let tmp = Temp::new();
    let hist = tmp.0.join("history.json");
    let cfg = tmp.0.join("config.json");
    fs::write(&cfg, br#"{"width":720,"height":480,"dark":true}"#).unwrap();
    let mut c = Config::read(&cfg);
    assert!(c.dark);
    assert_eq!(c.epub_font.points, 15);
    let mut a = App::new(hist.clone(), false);
    let path = tmp.0.join("a.epub");
    fs::write(&path, epub_fixture(true)).unwrap();
    a.open(path.clone(), String::new(), || {});
    wait(&mut a);
    let pages = a.book.as_ref().unwrap().view.pages.len();
    a.act(Action::Jump(3));
    wait(&mut a);
    let key = || {};
    let start = a.book.as_ref().unwrap().record().epub_offset.unwrap();
    assert!(start > 0);
    a.set_font(crate::epub::ReaderFont {
        family: "Noto Serif CJK SC".into(),
        points: 21,
        weight: 700,
        italic: true,
    });
    for w in (560..810).step_by(17) {
        a.resize(w, 568, 1.)
    }
    a.act(Action::Sidebar);
    a.act(Action::Theme);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.view.pages.len() > pages);
    assert!(b.view.current() > 3);
    assert_eq!(b.record().epub_offset, Some(start));
    assert!(b.cache.front().unwrap().1.as_ref().unwrap().pixels()[0] < 70);
    a.act(Action::History);
    c.epub_font = a.epub_font.clone();
    c.save_on_exit(&cfg, &Config::default()).unwrap();
    assert_eq!(Config::read(&cfg).epub_font, c.epub_font);
    let mut a = App::new(hist, false);
    a.open(path, String::new(), key);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 3);
    a.wheel(200, 200, 3., false, false);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 4);
    a.act(Action::Plus);
    wait(&mut a);
    assert_eq!(a.epub_font.points, 16);
    a.act(Action::Actual);
    wait(&mut a);
    assert_eq!(a.epub_font.points, 15);
}
#[test]
fn epub_controls_and_history_filters() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    let file = tmp.0.join("海风.epub");
    fs::write(&file, epub_fixture(false)).unwrap();
    a.open(file, String::new(), || {});
    wait(&mut a);
    for (width, dpi) in [(524, 1.), (620, 1.25), (720, 1.5), (940, 1.75), (1080, 2.)] {
        a.resize((width as f64 * dpi) as i32, (500. * dpi) as i32, dpi);
        let mut pixels = vec![0; (a.w * a.h * 4) as usize];
        let layout = crate::ui::render(&a, &mut pixels);
        for action in [
            Action::Font,
            Action::Minus,
            Action::Plus,
            Action::History,
            Action::Go,
            Action::TextMode,
            Action::Find,
            Action::Next,
            Action::Full,
        ] {
            let r = layout.rect(action);
            assert!(r.w > 0 && r.right() <= a.w);
            assert_eq!(layout.at(r.x + r.w / 2, r.y + r.h / 2), action);
        }
        assert_eq!(layout.rect(Action::Rotate).w, 0);
    }
    a.act(Action::History);
    for path in [
        "D:/Reading/英语.EPUB",
        "D:/Other/旅行.epub",
        "D:/ReadING/海风.PDF",
    ] {
        a.lib.edit(Change::Book(Entry {
            path: path.into(),
            ..Default::default()
        }));
    }
    a.save();
    a.resize(720, 660, 1.);
    a.act(Action::Format(Filter::Pdf));
    assert_eq!(a.recent_indices(), [0]);
    a.act(Action::Format(Filter::Epub));
    assert_eq!(a.recent_indices(), [1, 2, 3]);
    a.act(Action::Find);
    assert_eq!(a.panel, Panel::Filter);
    a.set_query("reading".into());
    assert_eq!(a.recent_indices(), [2]);
    let mut pixels = vec![0; (a.w * a.h * 4) as usize];
    let l = crate::ui::render(&a, &mut pixels);
    assert_ne!(l.rect(Action::Book(2)).w, 0);
    assert_eq!(l.rect(Action::Book(0)).w, 0);
    assert_eq!(l.rect(Action::Clear).w, 0);
    assert_ne!(l.rect(Action::ResetFilter).w, 0);
    a.act(Action::Clear);
    assert_ne!(a.panel, Panel::Clear);
    let r = l.rect(Action::Remove(2));
    assert!(r.w > 0);
    a.act(l.at(r.x + 2, r.y + 2));
    assert_eq!(a.lib.data.recent.len(), 3);
    assert!(a.recent_indices().is_empty());
    assert!(a.lib.data.recent[0].path.ends_with("海风.PDF"));
    a.act(Action::ResetFilter);
    assert_eq!(a.recent_indices(), [0, 1, 2]);
    a.set_query(" 海风 ".into());
    assert_eq!(a.recent_indices(), [0, 2]);
    let l = crate::ui::render(&a, &mut pixels);
    assert_ne!(l.rect(Action::Book(2)).w, 0);
}
#[test]
fn invalid_epub_keeps_current_document() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    let pdf = tmp.0.join("book.pdf");
    fs::write(&pdf, sample(2)).unwrap();
    a.open(pdf.clone(), String::new(), || {});
    wait(&mut a);
    let bad = tmp.0.join("bad.epub");
    fs::write(&bad, b"broken archive").unwrap();
    a.open(bad, String::new(), || {});
    wait(&mut a);
    assert!(!a.notice.is_empty());
    assert!(!a.is_epub());
    assert_eq!(a.book.as_ref().unwrap().path, pdf);
    a.save();
    assert_eq!(a.lib.data.recent.len(), 1);
}

#[test]
fn epub_transient_input_preserves_current_pagination() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    let path = tmp.0.join("轻小说.epub");
    fs::write(&path, epub_fixture(true)).unwrap();
    a.open(path, String::new(), || {});
    wait(&mut a);
    a.act(Action::Jump(2));
    wait(&mut a);
    let start = a.area();
    let mut pixels = vec![0; (a.w * a.h * 4) as usize];
    for action in [Action::Go, Action::Find] {
        a.act(action);
        assert_eq!(a.area(), start);
        assert!(a.book.as_ref().unwrap().requested.is_none());
        let l = crate::ui::render(&a, &mut pixels);
        assert!(l.edit.w > 0 && l.edit.bottom() <= start.y);
        assert!(l.rect(Action::Cancel).w > 0);
        assert_eq!(l.rect(Action::Font).w, 0);
        a.act(Action::Cancel);
        assert_eq!(a.book.as_ref().unwrap().view.current(), 2);
    }
    a.act(Action::ToggleControls);
    wait(&mut a);
    let full = a.area();
    a.act(Action::Go);
    assert_eq!(a.area(), full);
    a.act(Action::Cancel);
    a.act(Action::ToggleControls);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 2);
}

#[test]
fn filtered_history_can_scroll_and_reset_at_minimum_width() {
    let tmp = Temp::new();
    let mut a = App::new(tmp.0.join("history.json"), false);
    for i in 0..70 {
        let ext = if i % 3 == 1 { "epub" } else { "pdf" };
        a.lib.data.recent.push(Entry {
            path: format!("dir/Book-{i}.{ext}").into(),
            ..Default::default()
        });
    }
    a.resize(524, 350, 1.);
    let initial = a.scroll_max();
    a.act(Action::Format(Filter::Epub));
    assert!(a.scroll_max() > 0 && a.scroll_max() < initial);
    a.wheel(200, 240, 1000., false, false);
    assert_eq!(a.home_y, a.scroll_max());
    let mut pixels = vec![0; (a.w * a.h * 4) as usize];
    let l = crate::ui::render(&a, &mut pixels);
    let last = *a.recent_indices().last().unwrap();
    assert!(l.rect(Action::Book(last)).h > 0);
    for action in [
        Action::Find,
        Action::Format(Filter::All),
        Action::Format(Filter::Pdf),
        Action::Format(Filter::Epub),
    ] {
        let r = l.rect(action);
        assert_eq!(l.at(r.x + r.w / 2, r.y + r.h / 2), action)
    }
    a.act(Action::Find);
    a.set_query("no matches".into());
    assert_eq!(a.home_y, 0);
    let l = crate::ui::render(&a, &mut pixels);
    assert!(l.rect(Action::ResetFilter).w > 0);
    assert!(
        !l.zones
            .iter()
            .any(|(_, a)| matches!(a, Action::Book(_) | Action::Remove(_) | Action::Clear))
    );
    a.act(Action::ResetFilter);
    assert_eq!(a.scroll_max(), initial);
    assert_eq!(a.recent_indices().len(), 70);
}

#[test]
fn epub_style_change_rebuilds_text_without_losing_position() {
    let tmp = Temp::new();
    let file = tmp.0.join("样书.epub");
    fs::write(&file, epub_fixture(true)).unwrap();
    let mut a = App::new(tmp.0.join("history.json"), false);
    a.open(file, String::new(), || {});
    wait(&mut a);
    a.act(Action::Jump(2));
    wait(&mut a);
    let original = a.book.as_ref().unwrap().record().epub_offset;
    let mut font = a.epub_font.clone();
    font.weight = 700;
    font.italic = true;
    a.set_font(font.clone());
    assert!(a.book.as_ref().unwrap().requested.is_some());
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.epub.as_ref().unwrap().spec.font, font);
    assert_eq!(b.record().epub_offset, original);
    a.act(Action::Plus);
    wait(&mut a);
    a.act(Action::Actual);
    wait(&mut a);
    assert_eq!(a.epub_font, font);
}

#[test]
fn icon_assets_have_alpha_and_common_windows_scales() {
    let ico = include_bytes!("../assets/reader.ico");
    assert_eq!(&ico[..4], &[0, 0, 1, 0]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut sizes = vec![];
    for entry in ico[6..6 + count * 16].chunks_exact(16) {
        assert_eq!(entry[0], entry[1]);
        let size = if entry[0] == 0 {
            256
        } else {
            entry[0] as usize
        };
        let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        assert!(start >= 6 + count * 16 && start + len <= ico.len() && len > 40);
        assert_eq!(entry[6], 32);
        sizes.push(size);
    }
    for size in [16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 128, 256] {
        assert!(sizes.contains(&size));
    }
    let logo = crate::epub::decode_image(include_bytes!("../assets/logo.png")).unwrap();
    assert_eq!(logo.width(), logo.height());
    assert!(logo.data()[3] < 8);
    assert!(logo.data().chunks_exact(4).any(|p| p[3] == 255));
}

#[test]
fn portable_021_config_and_progress_are_preserved() {
    let d = Temp::new();
    let config = d.0.join("config.json");
    let hist = d.0.join("history.json");
    let pdf = d.0.join("旧版记录.pdf");
    let epub = d.0.join("阅读 锚点.epub");
    fs::write(&pdf, sample(45)).unwrap();
    fs::write(&epub, epub_fixture(true)).unwrap();
    let old_config = serde_json::json!({
        "x":-1320,"y":65,"width":1030,"height":696,"dpi":144,"maximized":true,
        "dark":true,"epub_font":{"family":"Microsoft YaHei","points":16,"weight":700,"italic":true}
    });
    let old_history = serde_json::json!({"recent":[
        {"path":pdf,"page":14,"in_page":0.33,"center_x":0.5,"zoom":{"percent":130.0},"rotation":1,"at_end":false,"updated":100,"pages":45,"progress":30.0},
        {"path":epub,"page":2,"epub_offset":900,"zoom":"page","updated":90,"pages":80,"progress":1.25}
    ]});
    fs::write(&config, old_config.to_string()).unwrap();
    fs::write(&hist, old_history.to_string()).unwrap();
    let cfg = Config::read(&config);
    assert_eq!(serde_json::to_value(&cfg).unwrap(), old_config);
    assert!(cfg.epub_font.italic && cfg.dark && cfg.maximized);
    let mut a = App::new(hist.clone(), cfg.dark);
    a.epub_font = cfg.epub_font;
    a.open(pdf.clone(), String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.view.current(), 13);
    assert_eq!(b.view.rot, 1);
    assert_eq!(b.view.zoom, Zoom::Percent(130.));
    assert!((b.view.position().in_page - 0.33).abs() < 0.002);
    a.act(Action::History);
    a.open(epub.clone(), String::new(), || {});
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().record().epub_offset, Some(900));
    a.act(Action::History);
    let reread = History::read(&hist).unwrap();
    assert_eq!(reread.recent.len(), 2);
    assert_eq!(reread.find(&epub).unwrap().epub_offset, Some(900));
    assert_eq!(reread.find(&pdf).unwrap().position.page, 14);
}

#[test]
fn release_identity_matches_cargo_and_icons() {
    let rc = include_str!("../assets/windows.rc");
    let manifest = include_str!("../assets/reader.manifest");
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(TITLE, "Lito Reader");
    assert_eq!(env!("CARGO_BIN_NAME"), "LitoReader");
    assert!(rc.contains(&format!("\"ProductName\", \"{TITLE}\"")));
    assert!(rc.contains(&format!("\"FileVersion\", \"{version}\"")));
    assert!(rc.contains(&format!("FILEVERSION {},0", version.replace('.', ","))));
    assert!(rc.contains("\"OriginalFilename\", \"LitoReader.exe\""));
    assert!(manifest.contains("name=\"LitoReader\""));
    assert!(manifest.contains(&format!("version=\"{version}.0\"")));
    assert!(manifest.contains("PerMonitorV2"));
    assert!(
        include_str!("../THIRD-PARTY-NOTICES.txt").starts_with(&format!("{TITLE} {version} |"))
    );
    let ico = include_bytes!("../assets/reader.ico");
    assert_eq!(ico[4], 18);
    for entry in ico[6..6 + 18 * 16].chunks_exact(16) {
        let n = if entry[0] == 0 { 256 } else { entry[0] as u32 };
        let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let pos = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        let frame = &ico[pos..pos + len];
        let decoded = crate::epub::decode_image(frame).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (n, n));
        assert_eq!(decoded.data()[3], 0);
        // Internal UI pixels are BGRA. Check the cover, not a white line.
        assert!(
            decoded
                .data()
                .chunks_exact(4)
                .any(|p| p == [0xdf, 0x89, 0x52, 255])
        );
        if n == 96 {
            assert_eq!(frame, include_bytes!("../assets/logo.png"));
        }
    }
}

#[test]
fn tips_follow_document_mode_and_selection() {
    use crate::tooltip::hint;
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    assert_eq!(hint(&a, Action::Find).unwrap().title, "搜索阅读历史");
    assert!(hint(&a, Action::Canvas).is_none());
    assert!(hint(&a, Action::Book(0)).is_none());
    assert!(
        hint(&a, Action::Remove(1))
            .unwrap()
            .title
            .contains("保留原文件")
    );
    let path = d.0.join("demo.epub");
    fs::write(&path, epub_fixture(true)).unwrap();
    a.open(path, String::new(), || {});
    wait(&mut a);
    assert_eq!(hint(&a, Action::Font).unwrap().key, "F");
    assert_eq!(hint(&a, Action::Plus).unwrap().title, "增大字号");
    assert_eq!(hint(&a, Action::Find).unwrap().title, "查找文字");
    assert_eq!(hint(&a, Action::TextMode).unwrap().key, "V");
    a.act(Action::TextMode);
    assert!(hint(&a, Action::TextMode).unwrap().title.contains("拖动"));
    a.act(Action::Find);
    assert_eq!(hint(&a, Action::Submit).unwrap().key, "F3");
    assert_eq!(hint(&a, Action::Backward).unwrap().key, "Shift + F3");
    a.act(Action::Cancel);
    a.act(Action::Sidebar);
    assert!(hint(&a, Action::Sidebar).unwrap().title.starts_with("收起"));
}

#[test]
fn tips_stay_in_bounds_and_never_take_mouse_input() {
    use crate::{
        tooltip::{self, Target},
        ui,
    };
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    loaded(&mut a, d.0.join("sample.pdf"), sample(6));
    for (w, scale) in [(524, 1.), (720, 1.25), (950, 1.5), (524, 2.)] {
        a.resize((w as f64 * scale) as i32, (350. * scale) as i32, scale);
        let mut buf = vec![0; (a.w * a.h * 4) as usize];
        let layout = ui::render(&a, &mut buf);
        for action in [
            Action::Open,
            Action::History,
            Action::TextMode,
            Action::FitWidth,
            Action::Full,
            Action::Progress,
            Action::Go,
            Action::FitPage,
            Action::Minus,
        ] {
            let r = layout.rect(action);
            let hit = Target::at(&a, &layout, r.x + r.w / 2, r.y + r.h / 2).unwrap();
            assert_eq!(hit.action, action);
            a.hover = action;
            let tip = hit.current(&a, &layout).unwrap();
            let measure = |s: &str| a.d(s.chars().count() as i32 * 13);
            let layer = tooltip::overlay(&a, &mut buf, r, tip, measure);
            assert!(layer.zones.is_empty());
            assert_eq!(layer.labels.len(), if tip.key.is_empty() { 1 } else { 2 });
            for label in &layer.labels {
                let t = label.rect;
                assert!(t.x >= 0 && t.y >= 0 && t.right() <= a.w && t.bottom() <= a.h);
                assert!(t.w >= measure(&label.text));
                assert!(t.bottom() <= r.y || t.y >= r.bottom());
            }
            if action == Action::FitWidth {
                assert_eq!(layer.labels[1].text, "Ctrl + 2");
            }
            a.hover = Action::Canvas;
            assert!(hit.current(&a, &layout).is_none());
            a.act(Action::ToggleControls);
            assert!(Target::at(&a, &layout, r.x + 2, r.y + 2).is_none());
            a.act(Action::ToggleControls);
        }
        assert!(Target::at(&a, &layout, a.w / 2, a.h / 2).is_none());
        a.dark = !a.dark;
    }
}

#[test]
fn spreads_group_every_page_once_in_both_directions() {
    for n in 1..=10 {
        for cover in [false, true] {
            for rtl in [false, true] {
                let mut v = View::with_layout(
                    vec![(510., 720.); n],
                    bx(65, 47, 1141, 790),
                    1.25,
                    Position {
                        zoom: Zoom::Page,
                        ..Default::default()
                    },
                    ReadingLayout {
                        paired: true,
                        cover,
                        rtl,
                        ..Default::default()
                    },
                );
                let mut i = 0;
                let mut starts = vec![];
                while i < n {
                    let end = if cover && i == 0 { 1 } else { (i + 2).min(n) };
                    starts.push(i);
                    assert_eq!(v.current(), i);
                    assert_eq!(v.spread(i), i..end);
                    assert_eq!(
                        v.tiles().iter().map(|t| t.page).collect::<Vec<_>>(),
                        (i..end).collect::<Vec<_>>()
                    );
                    let r = v.rect(i);
                    if end == i + 1 {
                        assert!((r.x + r.right() - 2 * v.area.x - v.area.w).abs() <= 1);
                    } else {
                        let q = v.rect(i + 1);
                        assert_eq!(v.spread(i + 1), i..end);
                        assert_eq!(r.x > q.x, rtl);
                        assert_eq!(r.y, q.y);
                        assert_eq!(r.x.max(q.x) - r.right().min(q.right()), gutter(1.25));
                        assert_eq!(v.hit_page(r.right().min(q.right()) + 2, r.y + 80), None);
                        assert_eq!(v.hit_page(q.x + 12, q.y + 12), Some(i + 1));
                    }
                    v.turn(1);
                    i = end;
                }
                assert_eq!(v.progress(), 100.);
                for &j in starts.iter().rev() {
                    assert_eq!(v.current(), j);
                    v.turn(-1);
                }
                assert_eq!(v.current(), 0);
                v.seek(1.);
                assert_eq!(v.current(), n - 1);
                assert_eq!(v.progress(), 100.);
            }
        }
    }
}
#[test]
fn forced_pairing_keeps_a_common_scale_and_zoom_anchor() {
    let mut v = View::with_layout(
        vec![(480., 800.), (720., 320.), (500., 700.), (510., 720.)],
        bx(63, 48, 1050, 722),
        1.,
        Position::default(),
        ReadingLayout {
            paired: true,
            cover: false,
            wide_alone: false,
            original: None,
            rtl: false,
        },
    );
    for _ in 0..4 {
        let (p, q) = (v.rect(0), v.rect(1));
        assert!(p.bottom().max(q.bottom()) < v.rect(2).y);
        let (a, b) = if v.rot % 2 == 0 {
            (480., 720.)
        } else {
            (800., 320.)
        };
        assert!((p.w as f64 / a - q.w as f64 / b).abs() < 0.004);
        assert_eq!(v.page_at(v.pages[0].y + i64::from(p.h.max(q.h) - 1)), 0);
        v.rotate();
    }
    let r = v.rect(1);
    let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
    v.zoom_at(Zoom::Percent(330.), Some((x, y)));
    let q = v.rect(1);
    assert_eq!(v.hit_page(x, y), Some(1));
    assert!((x - q.x - q.w / 2).abs() <= 4 && (y - q.y - q.h / 2).abs() <= 4);
    assert!(v.tiles().iter().all(|t| t.page == 1));
    let pos = v.position();
    v.resize(bx(20, 30, 670, 522), 1.);
    assert_eq!(v.current(), 1);
    assert!((v.position().in_page - pos.in_page).abs() < 0.002);
    v.zoom_at(Zoom::Page, None);
    v.set_layout(ReadingLayout::default());
    assert_eq!(v.current(), 1);
    assert_eq!(v.rect(1).intersect(v.area), v.rect(1));
}
#[test]
fn pdf_spreads_select_search_and_reopen_the_second_page() {
    let d = Temp::new();
    let h = d.0.join("history.json");
    let f = d.0.join("spread.pdf");
    let mut a = App::new(h.clone(), false);
    a.resize(1080, 820, 1.);
    loaded(&mut a, f.clone(), sample(8));
    a.act(Action::FitPage);
    a.act(Action::TogglePair);
    a.act(Action::Next);
    for rtl in [false, true] {
        a.act(Action::Direction(rtl));
        wait(&mut a);
        assert_eq!(a.arrow(!rtl), Action::Next);
        assert_eq!(a.arrow(rtl), Action::Prev);
        let b = a.book.as_mut().unwrap();
        assert_eq!(b.view.page_label(), "2–3");
        let edge = b.view.rect(1).right().min(b.view.rect(2).right());
        b.select_at(edge + 3, 200, true);
        select_point(&mut a, 2, 209., 131., false);
        assert!(
            !a.book
                .as_ref()
                .unwrap()
                .selection
                .as_ref()
                .unwrap()
                .has_range()
        );
        select_point(&mut a, 1, 22., 131., true);
        select_point(&mut a, 2, 209., 131., false);
        assert_eq!(selected(&mut a).unwrap(), "Paper 00002\r\nPaper 00003");
    }
    a.act(Action::Find);
    a.search("PAPER 00003".into(), false);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.view.current(), 2);
    let rect = b.hit_rects()[0];
    assert_eq!(b.view.hit_page(rect.x + 1, rect.y + 1), Some(2));
    a.act(Action::History);
    let mut a = App::new(h, false);
    a.open(f, String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.view.current(), 2);
    assert!(b.view.rtl() && b.layout.cover);
    a.act(Action::TogglePair);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 2);
    a.act(Action::Cover);
    assert_eq!(a.book.as_ref().unwrap().view.page_label(), "3–4");
    loaded(&mut a, d.0.join("new.pdf"), sample(2));
    assert_eq!(a.book.as_ref().unwrap().layout, ReadingLayout::default());
}
#[test]
fn resize_and_fast_flipping_reuse_a_bounded_pdf_cache() {
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    loaded(&mut a, d.0.join("long.pdf"), sample(300));
    a.act(Action::TogglePair);
    a.act(Action::FitPage);
    a.act(Action::Next);
    for i in 0..125 {
        a.resize(820 + 2 * i, 580 + i, 1.);
    }
    wait(&mut a);
    for i in (1..300).step_by(18) {
        a.act(Action::Jump(i));
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(b.used <= CACHE);
        assert!(b.tiles.iter().all(|t| b.view.spread(i).contains(&t.page)));
        assert!(
            b.tiles
                .iter()
                .all(|t| b.cache.iter().any(|(key, pic)| key == t && pic.is_some()))
        );
    }
}

#[test]
fn two_columns_reflow_around_the_same_text_and_remember_the_choice() {
    let t = Temp::new();
    let file = t.0.join("story.epub");
    let history = t.0.join("history.json");
    let mut a = App::new(history.clone(), false);
    a.resize(1040, 740, 1.);
    loaded(&mut a, file.clone(), epub_fixture(true));
    a.act(Action::Jump(3));
    let initial = a.book.as_ref().unwrap().record();
    a.act(Action::TogglePair);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.view.layout.paired && !b.view.layout.cover);
    assert!(!crate::layout_menu::options(b).contains(&Action::Cover));
    assert!(b.view.pages.len() > initial.pages);
    assert_eq!(b.record().epub_offset, initial.epub_offset);
    assert_eq!(b.tiles.len(), 2);
    let first = b.view.spread(b.view.current()).start;
    a.act(Action::Direction(true));
    assert!(a.book.as_ref().unwrap().requested.is_none());
    a.wheel(430, 200, 3., false, false);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.view.current(), first + 2);
    assert!(b.view.rect(first + 2).x > b.view.rect(first + 3).x);
    let anchor = b.record().epub_offset;
    a.resize(630, 570, 1.);
    a.act(Action::Sidebar);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(!b.view.layout.paired && b.layout.paired);
    assert_eq!(b.record().epub_offset, anchor);
    assert_eq!(a.arrow(true), Action::Next);
    a.act(Action::History);
    let mut a = App::new(history, false);
    a.resize(1040, 740, 1.);
    a.open(file, String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.view.rtl());
    assert_eq!(b.record().epub_offset, anchor);
    a.set_font(crate::epub::ReaderFont {
        points: 36,
        ..Default::default()
    });
    wait(&mut a);
    assert!(!a.book.as_ref().unwrap().view.layout.paired);
    a.act(Action::Actual);
    a.act(Action::TogglePair);
    a.act(Action::TogglePair);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.view.rtl());
    assert_eq!(b.record().epub_offset, anchor);
    a.act(Action::Find);
    a.search("灯塔".into(), false);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    let last = b.view.pages.len() - 1;
    assert_eq!(b.view.current(), last);
    assert_eq!(b.toc.last().unwrap().page, last);
    assert_eq!(b.hit.as_ref().unwrap().page, last);
    assert_eq!(b.view.progress(), 100.);
}
#[test]
fn epub_cover_is_optional_and_preserves_the_first_chapter() {
    let t = Temp::new();
    for v3 in [false, true] {
        let mut a = App::new(t.0.join(format!("history{v3}.json")), false);
        a.resize(960, 680, 1.);
        loaded(
            &mut a,
            t.0.join(format!("cover{v3}.epub")),
            epub_with_cover(v3, true),
        );
        a.act(Action::Pair(true));
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(crate::layout_menu::options(b).contains(&Action::Cover));
        assert_eq!(b.view.spread(0), 0..1);
        assert_eq!(b.tiles.len(), 1);
        assert_eq!(b.toc[0].page, 1);
        a.act(Action::Next);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.view.spread(b.view.current()), 1..3);
        let anchor = b.record().epub_offset;
        a.act(Action::Cover);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.view.spread(b.view.current()), 0..2);
        assert_eq!(b.record().epub_offset, anchor);
    }
}
#[test]
fn layout_menu_owns_hits_in_both_themes_at_minimum_size() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    loaded(&mut a, t.0.join("spread.pdf"), sample(15));
    a.act(Action::Pair(true));
    a.act(Action::Jump(2));
    a.act(Action::PageLayout);
    for dpi in [1., 1.25, 1.5, 1.75, 2., 2.5] {
        a.resize((524. * dpi) as i32, (350. * dpi) as i32, dpi);
        a.act(Action::Theme);
        assert_eq!(a.panel, Panel::Layout);
        let mut buf = vec![0; (a.w * a.h * 4) as usize];
        let l = crate::ui::render(&a, &mut buf);
        let anchor = l.rect(Action::PageLayout);
        assert!(anchor.w >= a.d(22));
        assert_eq!(
            l.at(anchor.x + anchor.w / 2, anchor.y + anchor.h / 2),
            Action::PageLayout
        );
        let menu = crate::layout_menu::render(&a, &mut buf, anchor);
        for &act in crate::layout_menu::options(a.book.as_ref().unwrap()) {
            let r = menu.rect(act);
            assert!(r.w > 0 && r.right() <= a.w && r.y >= anchor.bottom() && r.bottom() < a.h);
            assert_eq!(menu.at(r.x + r.w / 2, r.y + r.h / 2), act);
        }
        assert_eq!(menu.at(a.w - 1, a.h - 1), Action::Cancel);
    }
    a.act(Action::Cancel);
    assert_eq!(a.panel, Panel::None);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 2);
}

#[test]
fn pdf_switch_and_reopen_keep_in_page_anchor_until_the_reader_moves() {
    let area = bx(0, 50, 1024, 824);
    let dims = vec![(540., 740.); 8];
    let mut v = View::new(
        dims.clone(),
        area,
        1.,
        Position {
            page: 3,
            in_page: 0.39,
            ..Default::default()
        },
    );
    let before = v.position();
    let paired = ReadingLayout {
        paired: true,
        ..Default::default()
    };
    v.set_layout(paired);
    assert_eq!(v.current(), 2);
    assert_eq!(v.rect(2).intersect(area), v.rect(2));
    let record = serde_json::to_string(&v.position()).unwrap();
    let mut v = View::with_layout(
        dims,
        area,
        1.,
        serde_json::from_str(&record).unwrap(),
        paired,
    );
    assert_eq!(v.rect(2).intersect(area), v.rect(2));
    v.set_layout(ReadingLayout::default());
    assert_eq!(v.current(), 2);
    assert!((v.position().in_page - before.in_page).abs() < 0.001);
    v.set_layout(paired);
    let r = v.rect(1);
    v.focus_at(r.x + 10, r.y + 10);
    assert_eq!(v.current(), 1);
    assert_eq!(v.position().in_page, 0.);
    v.turn(1);
    v.set_layout(ReadingLayout::default());
    assert_eq!(v.current(), 3);
    assert_eq!(v.position().in_page, 0.);
}

#[test]
fn epub_copy_across_rtl_columns_and_reflow_again_after_a_jump() {
    let d = Temp::new();
    let mut a = App::new(d.0.join("history.json"), false);
    a.resize(920, 660, 1.);
    loaded(&mut a, d.0.join("columns.epub"), epub_fixture(true));
    a.act(Action::Direction(true));
    wait(&mut a);
    let v = &a.book.as_ref().unwrap().view;
    let left = v.rect(1);
    let right = v.rect(0);
    let b = a.book.as_mut().unwrap();
    b.select_at(right.x + 2, right.y + 2, true);
    b.select_at(left.right() - 2, left.bottom() - 2, false);
    let text = selected(&mut a).unwrap();
    assert!(text.starts_with("第一章"));
    assert!(text.contains("清晨六点"));
    assert!(text.chars().count() > 350);
    a.act(Action::Jump(3));
    let offset = a.book.as_ref().unwrap().record().epub_offset;
    for (w, h, scale) in [(755, 610, 1.), (1216, 912, 1.5), (910, 728, 1.25)] {
        a.resize(w, h, scale);
    }
    a.act(Action::Plus);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.view.rtl());
    assert!(!b.selection.as_ref().unwrap().has_range());
    assert_eq!(b.record().epub_offset, offset);
}

#[test]
fn layout_preferences_survive_two_writers_removal_and_clear() {
    let d = Temp::new();
    let path = d.0.join("history.json");
    let mut a = Library::new(path.clone());
    let mut b = Library::new(path.clone());
    let first = Entry {
        path: "one.pdf".into(),
        layout: ReadingLayout {
            paired: true,
            cover: true,
            wide_alone: true,
            original: None,
            rtl: true,
        },
        ..Default::default()
    };
    let second = Entry {
        path: "two.epub".into(),
        layout: ReadingLayout {
            paired: true,
            cover: false,
            wide_alone: false,
            original: None,
            rtl: false,
        },
        ..Default::default()
    };
    a.edit(Change::Book(first.clone()));
    b.edit(Change::Book(second.clone()));
    b.flush().unwrap();
    a.flush().unwrap();
    for entry in [&first, &second] {
        assert_eq!(a.data.find(&entry.path).unwrap().layout, entry.layout);
    }
    b.edit(Change::Remove(first.path.clone()));
    b.flush().unwrap();
    assert_eq!(b.data.recent.len(), 1);
    assert_eq!(b.data.recent[0].layout, second.layout);
    a.edit(Change::Clear);
    a.flush().unwrap();
    assert!(History::read(&path).unwrap().recent.is_empty());
}

fn click_toc_row(a: &mut App, index: usize) {
    let mut pixels = vec![0; (a.w * a.h * 4) as usize];
    let layout = crate::ui::render(a, &mut pixels);
    let row = layout.rect(Action::Select(index));
    assert!(row.w > 0 && row.h > 0);
    let act = layout.at(row.x + row.w / 2, row.y + row.h / 2);
    assert_eq!(act, Action::Select(index));
    a.act(act);
}

#[test]
fn regression_pdf_outline_click_uses_the_destination_not_the_row() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    loaded(&mut a, t.0.join("outline.pdf"), sample(8));
    a.act(Action::Sidebar);
    for mode in [
        Action::Pair(false),
        Action::Pair(true),
        Action::Direction(true),
    ] {
        a.act(mode);
        a.act(Action::Jump(6));
        click_toc_row(&mut a, 0);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.toc[0].page, 1);
        assert_eq!(b.view.current(), 1);
    }
    a.book.as_mut().unwrap().toc.clear();
    click_toc_row(&mut a, 4);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 4);
}

#[test]
fn regression_epub_outline_click_survives_the_sidebar_reflow() {
    let t = Temp::new();
    for v3 in [false, true] {
        let mut a = App::new(t.0.join("history.json"), false);
        a.resize(1050, 720, 1.);
        loaded(&mut a, t.0.join(format!("book{v3}.epub")), epub_fixture(v3));
        a.act(Action::Sidebar);
        assert!(a.book.as_ref().unwrap().requested.is_some());
        // Click a nested XHTML anchor before new page numbers have arrived.
        click_toc_row(&mut a, 1);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(b.toc[1].page > 1);
        assert_eq!(b.view.current(), b.toc[1].page);
        let offset = b.record().epub_offset;
        a.act(Action::Direction(true));
        a.act(Action::Plus);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.view.current(), b.toc[1].page);
        assert_eq!(b.record().epub_offset, offset);
        click_toc_row(&mut a, 2);
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.view.current(), b.toc[2].page);
        assert_eq!(b.view.current() + 1, b.view.pages.len());
        a.act(Action::Sidebar);
        wait(&mut a);
        assert_eq!(a.book.as_ref().unwrap().view.progress(), 100.);
    }
}

#[test]
fn regression_opening_first_document_never_paints_history_or_home_hit_targets() {
    let t = Temp::new();
    for ext in ["pdf", "epub"] {
        let mut a = App::new(t.0.join("history.json"), ext == "epub");
        a.lib.data.apply(Change::Book(Entry {
            path: t.0.join("private-history.pdf"),
            ..Default::default()
        }));
        let f = t.0.join(format!("startup.{ext}"));
        fs::write(
            &f,
            if ext == "epub" {
                epub_fixture(true)
            } else {
                sample(4)
            },
        )
        .unwrap();
        assert!(a.first_frame_ready());
        a.open(f, String::new(), || {});
        assert!(!a.first_frame_ready());
        let mut buf = vec![0; (a.w * a.h * 4) as usize];
        let l = crate::ui::render(&a, &mut buf);
        assert!(!l.labels.iter().any(|l| l.text.contains("private-history")));
        assert!(!l.zones.iter().any(|(_, a)| matches!(
            a,
            Action::Book(_) | Action::Remove(_) | Action::Clear | Action::Format(_)
        )));
        wait(&mut a);
        assert!(a.first_frame_ready());
        let l = crate::ui::render(&a, &mut buf);
        assert!(l.rect(Action::Canvas).w > 0);
    }
}

#[test]
fn outline_named_and_direct_targets_can_share_a_pdf_page() {
    let doc = make_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R /Dests << /middle [3 0 R /FitH 500] >> >>"
            .into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 400 1000] /Contents 7 0 R >>"
            .into(),
        "<< /Type /Outlines /First 5 0 R /Last 6 0 R /Count 2 >>".into(),
        "<< /Title (start) /Parent 4 0 R /Next 6 0 R /Dest [3 0 R /XYZ null 800 null] >>".into(),
        "<< /Title (middle) /Parent 4 0 R /Prev 5 0 R /A << /S /GoTo /D /middle >> >>".into(),
        "<< /Length 0 >>\nstream\n\nendstream".into(),
    ]);
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    a.resize(1040, 620, 1.);
    loaded(&mut a, t.0.join("sections.pdf"), doc);
    a.act(Action::Sidebar);
    a.act(Action::FitWidth);
    for (index, fraction) in [(0, 0.2), (1, 0.5), (0, 0.2)] {
        click_toc_row(&mut a, index);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.view.current(), 0);
        assert_eq!(b.current_chapter(), Some(index));
        assert!((b.view.position().in_page - fraction).abs() < 0.002);
    }
    a.act(Action::FitPage);
    click_toc_row(&mut a, 1);
    let v = &a.book.as_ref().unwrap().view;
    assert_eq!(v.rect(0), v.rect(0).intersect(v.area));
}

#[test]
fn startup_password_prompt_and_failure_have_a_visible_exit() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    a.lib.data.apply(Change::Book(Entry {
        path: t.0.join("private.pdf"),
        ..Default::default()
    }));
    let mut buf = vec![0; (a.w * a.h * 4) as usize];
    assert!(crate::ui::render(&a, &mut buf).rect(Action::Book(0)).w > 0);
    a.panel(Panel::Password);
    let l = crate::ui::render(&a, &mut buf);
    assert!(a.first_frame_ready() && l.edit.w > 0 && l.rect(Action::Cancel).w > 0);
    assert!(!l.labels.iter().any(|l| l.text.contains("private.pdf")));
    a.act(Action::Cancel);
    a.open(t.0.join("missing.epub"), String::new(), || {});
    wait(&mut a);
    let l = crate::ui::render(&a, &mut buf);
    assert!(a.first_frame_ready() && !a.notice.is_empty());
    assert!(l.rect(Action::Book(0)).w > 0);
}

#[test]
fn landscape_breaks_restart_spreads_and_follow_the_display_rotation() {
    let p = (500., 710.);
    let w = (842., 595.);
    let sq = (600., 600.);
    let dims = vec![w, p, p, p, w, w, p, p, sq, p, w, p];
    let rows = [0..1, 1..3, 3..4, 4..5, 5..6, 6..8, 8..10, 10..11, 11..12];
    for rtl in [false, true] {
        let layout = ReadingLayout {
            paired: true,
            rtl,
            ..Default::default()
        };
        let mut v = View::with_layout(
            dims.clone(),
            bx(31, 53, 1048, 906),
            1.,
            Position::default(),
            layout,
        );
        for row in &rows {
            let first = row.start;
            assert_eq!(v.current(), first);
            for i in row.clone() {
                assert_eq!(&v.spread(i), row);
                let r = v.rect(i);
                assert_eq!(v.hit_page(r.x + r.w / 2, r.y + r.h / 2), Some(i));
                assert_eq!(v.page_at(v.pages[i].y), first);
                if row.len() == 1 {
                    assert_eq!(r.w, if dims[i] == w { 1000 } else { 494 });
                    assert!((r.x + r.right() - 2 * v.area.x - v.area.w).abs() <= 1);
                } else {
                    assert_eq!(v.rect(first).x > v.rect(first + 1).x, rtl);
                }
            }
            let bottom = row
                .clone()
                .map(|i| v.pages[i].y + i64::from(v.pages[i].h))
                .max()
                .unwrap();
            assert_eq!(v.page_at(bottom - 1), first);
            if row.end < dims.len() {
                assert_eq!(v.page_at(bottom), row.end);
            }
            assert_eq!(
                v.tiles().iter().map(|t| t.page).collect::<Vec<_>>(),
                row.clone().collect::<Vec<_>>()
            );
            v.turn(1);
        }
        for row in rows.iter().rev() {
            assert_eq!(v.current(), row.start);
            v.turn(-1);
        }
        v.turn(4);
        assert_eq!(v.current(), 5);
        v.turn(-2);
        assert_eq!(v.current(), 3);
        v.go(4);
        v.resize(bx(15, 10, 540, 830), 1.);
        assert_eq!(v.spread(4), 4..5);
        v.zoom_at(Zoom::Percent(150.), None);
        assert_eq!(v.rect(4).w, 1684);
        v.rotate();
        assert_eq!(v.current(), 4);
        assert_eq!(v.spread(4), 4..6);
        assert_eq!(v.spread(1), 1..2);
        v.rotate();
        assert_eq!(v.spread(4), 4..5);
        v.seek(1.);
        assert_eq!(v.current(), 11);
        assert_eq!(v.progress(), 100.);
    }
}

#[test]
fn mixed_portrait_widths_are_compared_at_equal_height() {
    let p = (400., 900.);
    let double = (800., 900.);
    let high_res = (800., 1800.);
    let mut v = View::with_layout(
        vec![
            p,
            high_res,
            double,
            p,
            (599., 900.),
            (600., 900.),
            double,
            p,
            p,
        ],
        bx(0, 0, 1048, 906),
        1.,
        Position::default(),
        ReadingLayout {
            paired: true,
            cover: false,
            ..Default::default()
        },
    );
    // At 1.5 times the reference width the page gets the entire row.
    for row in [0..2, 2..3, 3..5, 5..6, 6..7, 7..9] {
        for i in row.clone() {
            assert_eq!(v.spread(i), row);
            if row.len() == 1 {
                assert_eq!(v.rect(i).w, 1000);
            }
        }
    }
    v.go(2);
    v.set_layout(ReadingLayout {
        wide_alone: false,
        ..v.layout
    });
    assert_eq!(v.page_label(), "3–4");
    v.set_layout(ReadingLayout {
        wide_alone: true,
        ..v.layout
    });
    assert_eq!(v.page_label(), "3");
    v.rotate();
    v.rotate();
    v.turn(1);
    assert_eq!(v.page_label(), "4–5");
}

#[test]
fn one_thin_insert_does_not_turn_a_whole_book_into_single_pages() {
    let p = (800., 900.);
    let mut dims = vec![p; 10];
    dims[0] = (210., 900.);
    let v = View::with_layout(
        dims,
        bx(0, 0, 1048, 906),
        1.,
        Position::default(),
        ReadingLayout {
            paired: true,
            cover: false,
            ..Default::default()
        },
    );
    for i in (0..10).step_by(2) {
        assert_eq!(v.spread(i), i..i + 2);
    }
}

#[test]
fn rotated_and_cropped_pdf_pages_use_effective_bounds_and_remember_the_override() {
    let t = Temp::new();
    let path = t.0.join("mixed.pdf");
    let hist = t.0.join("history.json");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R 7 0 R 8 0 R] /Count 6 >>".into(),
    ];
    for attr in ["", "", "/Rotate 90", "/CropBox [0 0 500 300]", "", ""] {
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 720] {attr} /Contents 9 0 R /Resources << >> >>"));
    }
    objects.push("<< /Length 0 >>\nstream\n\nendstream".into());
    let mut a = App::new(hist.clone(), false);
    loaded(&mut a, path.clone(), make_pdf(&objects));
    a.act(Action::FitPage);
    a.act(Action::TogglePair);
    a.act(Action::Jump(2));
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(crate::layout_menu::options(b).contains(&Action::WideAlone));
    assert_eq!(b.view.dims[2], (720., 500.));
    assert_eq!(b.view.dims[3], (500., 300.));
    assert_eq!(b.view.spread(1), 1..2);
    assert_eq!(b.view.spread(2), 2..3);
    assert_eq!(b.view.spread(3), 3..4);
    assert_eq!(b.view.spread(5), 4..6);
    assert_eq!(b.view.page_label(), "3");
    a.act(Action::PageLayout);
    a.act(Action::WideAlone);
    assert_eq!(a.panel, Panel::None);
    let v = &a.book.as_ref().unwrap().view;
    assert_eq!(v.current(), 2);
    assert_eq!(v.page_label(), "2–3");
    assert_eq!(v.spread(3), 3..5);
    a.act(Action::History);
    let mut a = App::new(hist, false);
    a.open(path, String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(!b.layout.wide_alone);
    assert_eq!(b.view.current(), 2);
    assert_eq!(b.view.spread(2), 1..3);
    a.act(Action::WideAlone);
    assert_eq!(a.book.as_ref().unwrap().view.spread(2), 2..3);
    let prior: ReadingLayout =
        serde_json::from_str(r#"{"paired":true,"cover":false,"rtl":true}"#).unwrap();
    assert!(prior.wide_alone && prior.rtl && !prior.cover);
}

#[test]
fn wide_epub_columns_stay_paired_in_a_short_window() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    a.resize(1490, 420, 1.);
    loaded(&mut a, t.0.join("wide.epub"), epub_fixture(true));
    a.act(Action::Pair(true));
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.view.dims[0].0 > b.view.dims[0].1);
    assert!(!crate::layout_menu::options(b).contains(&Action::WideAlone));
    assert_eq!(b.view.spread(0), 0..2);
    assert_eq!(b.tiles.len(), 2);
}

fn single_pdf(d: &Temp, w: i32, h: i32, dpi: f64) -> App {
    let file = d.0.join("portrait.pdf");
    fs::write(&file, sample(15)).unwrap();
    let mut a = App::new(d.0.join("history.json"), false);
    a.resize(w, h, dpi);
    a.open(file, String::new(), || {});
    wait(&mut a);
    a
}

#[test]
fn wheel_motion_accumulates_clamps_and_immediately_reverses() {
    use crate::motion::Motion;
    let t = Temp::new();
    let mut a = single_pdf(&t, 920, 640, 1.);
    let start = Instant::now();
    let v = |a: &App| a.book.as_ref().unwrap().view.y;
    let scroll = |a: &App, old, lines, time| {
        Motion::scroll(
            &a.book.as_ref().unwrap().view,
            old,
            a.wheel_pixels(lines),
            false,
            time,
        )
    };
    assert!(scroll(&a, None, -3., start).is_none());
    let initial = scroll(&a, None, 3., start).unwrap();
    assert!(initial.step(&mut a, start));
    let first = v(&a);
    assert!((1..126).contains(&first));
    let again = start + Duration::from_millis(30);
    initial.step(&mut a, again);
    assert!(v(&a) > first && v(&a) < 126);
    let repeated = scroll(&a, Some(initial), 3., again).unwrap();
    assert!(!repeated.step(&mut a, again + Duration::from_secs(1)));
    assert_eq!(v(&a), 252);
    let forward = scroll(&a, None, 3., again).unwrap();
    forward.step(&mut a, again);
    let before = v(&a);
    let reverse = scroll(&a, Some(forward), -3., again).unwrap();
    reverse.step(&mut a, again);
    assert!(v(&a) < before);
    reverse.finish(&mut a);
    assert_eq!(v(&a), before - 126);
    scroll(&a, None, 30000., start).unwrap().finish(&mut a);
    assert_eq!(v(&a), a.book.as_ref().unwrap().view.max_y);
    assert!(scroll(&a, None, 3., start).is_none());
}

#[test]
fn animated_zoom_uses_one_paper_anchor_and_restores_exact_progress() {
    use crate::motion::Motion;
    let t = Temp::new();
    let mut a = single_pdf(&t, 1120, 768, 1.25);
    a.act(Action::Jump(4));
    a.pan_to(a.book.as_ref().unwrap().view.y + 180, 0);
    let start = Instant::now();
    let (x, y) = (628, 378);
    let v = &a.book.as_ref().unwrap().view;
    let r = v.rect(4);
    let u = (x - r.x) as f64 / r.w as f64;
    let s = (y - r.y) as f64 / r.h as f64;
    let pct = (v.percent() * 1.12 * 10.).round() / 10.;
    let zoom = Motion::zoom(v, None, 1.12, Some((x, y)), start).unwrap();
    let mut last = v.percent();
    for ms in [0, 16, 35, 56, 85, 110] {
        assert_eq!(
            zoom.step(&mut a, start + Duration::from_millis(ms)),
            ms < 110
        );
        let v = &a.book.as_ref().unwrap().view;
        let r = v.rect(4);
        assert_eq!(v.current(), 4);
        assert!(((x - r.x) as f64 - u * r.w as f64).abs() <= 0.51);
        assert!(((y - r.y) as f64 - s * r.h as f64).abs() <= 0.51);
        let Zoom::Percent(now) = v.zoom else { panic!() };
        assert!(now > last && now <= pct);
        last = now;
    }
    wait(&mut a);
    let v = &a.book.as_ref().unwrap().view;
    assert_eq!(v.zoom, Zoom::Percent(pct));
    let end = v.position();
    a.save();
    drop(a);
    let a = single_pdf(&t, 1120, 768, 1.25);
    let restored = a.book.as_ref().unwrap().view.position();
    assert_eq!(restored.page, end.page);
    assert_eq!(restored.zoom, end.zoom);
    assert!((restored.in_page - end.in_page).abs() < 0.001);
}

#[test]
fn tiled_zoom_preview_has_no_white_seams_before_the_worker_returns() {
    use crate::motion::Motion;
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    a.resize(2880, 1920, 1.);
    let file = t.0.join("solid.pdf");
    let data = "0.1 0.4 0.3 rg 0 0 540 740 re f";
    fs::write(&file,make_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 540 740] /Resources << >> /Contents 4 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{data}\nendstream",data.len()),
    ])).unwrap();
    a.open(file, String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.tiles.len() >= 4 && b.cache.iter().all(|(k, _)| k.w < k.pw));
    assert!(b.used > CACHE); // The visible tiles alone exceed the normal budget.
    let now = Instant::now();
    let zoom = Motion::zoom(&b.view, None, 1.12, Some((1439, 754)), now).unwrap();
    let mut buf = vec![0; 2880 * 1920 * 4];
    for ms in [0, 64, 110] {
        zoom.step(&mut a, now + Duration::from_millis(ms));
        assert!(!a.first_frame_ready());
        crate::ui::render(&a, &mut buf);
        for row in buf.chunks_exact(2880 * 4).skip(80).take(1460) {
            assert!(
                row[40 * 4..2840 * 4]
                    .chunks_exact(4)
                    .all(|c| c[1] > 70 && c[1] < 130 && c[2] < 50)
            );
        }
    }
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.used <= CACHE.max(b.tiles.iter().map(|k| k.bytes()).sum()));
    assert!(
        b.tiles
            .iter()
            .all(|t| b.cache.iter().any(|(k, pic)| k == t && pic.is_some()))
    );
}

#[test]
fn horizontal_zoom_pan_and_read_ahead_respect_cache_and_stop_at_rest() {
    use crate::motion::Motion;
    let t = Temp::new();
    let mut a = single_pdf(&t, 1000, 738, 1.);
    let now = Instant::now();
    assert!(Motion::scroll(&a.book.as_ref().unwrap().view, None, 126, true, now).is_none());
    a.change(|v| v.zoom_at(Zoom::Percent(250.), None));
    wait(&mut a);
    let v = &a.book.as_ref().unwrap().view;
    let y = v.y;
    let pan = Motion::scroll(v, None, 126, true, now).unwrap();
    pan.finish(&mut a);
    assert_eq!(a.book.as_ref().unwrap().view.pan, 126);
    assert!(!a.pan_to(y, 126));
    a.act(Action::FitWidth);
    a.act(Action::Jump(0));
    a.pan_to(500, 0);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().tiles.len(), 1);
    let start = Instant::now();
    loop {
        let redraw = a.poll();
        let b = a.book.as_ref().unwrap();
        assert!(b.used <= CACHE);
        if b.cache.iter().any(|(k, p)| k.page == 1 && p.is_some()) {
            assert!(!redraw);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(2));
    }
    a.pan_to(800, 0);
    assert!(a.first_frame_ready());
    assert!(a.book.as_ref().unwrap().tiles.iter().any(|k| k.page == 1));
}

fn styled_fixture() -> Vec<u8> {
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    let mut original = zip::ZipArchive::new(Cursor::new(epub_fixture(true))).unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(vec![]));
    for i in 0..original.len() {
        let part = original.by_index(i).unwrap();
        if !part.name().contains("Text/") {
            w.raw_copy_file(part).unwrap();
        }
    }
    let mut add = |name: &str, s: &str| {
        w.start_file(name, SimpleFileOptions::default()).unwrap();
        w.write_all(s.as_bytes()).unwrap();
    };
    add(
        "OEBPS/Text/start.xhtml",
        r#"<html><head>
       <link rel="stylesheet" href="../Styles/book.css"/>
       <style>h1 {color:teal} .secret {display:none} p > span {color: red} </style>
       </head><body class="story">
       <h1>潮声</h1><p class="lead">海<span class="key" style="color:#987654">风</span><em>来了</em>。<span class="secret">略过</span></p>
       <p class="secret">整段隐藏</p>
       <img src="../Images/ill%20a.png"/>
       <p style="text-align:right">木船</p>
       <h2 id="pier">码头</h2><p>岸边的村庄。</p>
       </body></html>"#,
    );
    add(
        "OEBPS/Styles/book.css",
        r#"
       /* Local links and inherited styles */ body.story {background-color:#fef9f4; color:navy}
       @media screen { .story > h1 {font-size:200%; text-align:center; color:#146} }
       @media print {h1 {display:none}}
       .lead{ text-indent:2em; background:#edf9fa; padding:0.4em 0}
       .story p.lead > .key{color:#164b7c !important; font-weight:bold; text-decoration:underline}
       #pier {page-break-before:always}
       img {width:40%;max-width:18%}
    "#,
    );
    add(
        "OEBPS/Text/end.xhtml",
        r#"<html><head><style>html{-epub-writing-mode:vertical-rl} p {line-height:1.8}</style></head><body>
       <h2 style="display:none">暗标题</h2><p>灯塔来信。</p><p>清晨听见船笛。</p><p style="writing-mode:vertical-lr">小船</p><p style="writing-mode:vertical-lr">大海</p></body></html>"#,
    );
    w.finish().unwrap().into_inner()
}

#[test]
fn publisher_cascade_preserves_source_positions_and_scopes_styles_to_chapter() {
    use crate::{
        css::{Align, Writing},
        publication::Publication,
    };
    let t = Temp::new();
    let path = t.0.join("sample.epub");
    fs::write(&path, styled_fixture()).unwrap();
    let simple = Publication::open(&path, false).unwrap();
    assert!(simple.styles.is_none() && simple.blocks.iter().all(|b| b.spans.is_empty()));
    let rich = Publication::open(&path, true).unwrap();
    assert_eq!(simple.toc, rich.toc);
    assert_eq!(simple.blocks.len(), rich.blocks.len());
    for (a, b) in simple.blocks.iter().zip(&rich.blocks) {
        assert_eq!((a.start, &a.data), (b.start, &b.data));
    }
    let styles = &rich.styles.as_ref().unwrap().items;
    let st = |i: usize| &styles[rich.blocks[i].style as usize];
    assert_eq!(st(0).size, 2.);
    assert_eq!(st(0).color, Some(0x114466));
    assert_eq!(st(0).align, Align::Center);
    assert_eq!(st(1).paper, Some(0xfef9f4));
    assert_eq!(st(1).indent.px(20, 480), 40);
    let spans = &rich.blocks[1].spans;
    assert_eq!(spans[0].start, "海".len());
    let key = &styles[spans[0].style as usize];
    assert_eq!(
        (key.color, key.weight, key.underline),
        (Some(0x164b7c), Some(700), true)
    );
    assert_eq!(styles[spans[1].style as usize].italic, Some(true));
    assert!(st(2).hidden);
    assert_eq!(rich.image_size(3), Some((2, 2)));
    assert!(st(5).before);
    assert_eq!(st(7).writing, Writing::RightToLeft);
    assert_eq!(st(7).color, None);
    assert_eq!(st(10).writing, Writing::LeftToRight);
}

fn epub_hit(a: &mut App, query: &str) -> crate::find::Hit {
    a.search(query.into(), false);
    wait(a);
    a.book
        .as_ref()
        .unwrap()
        .hit
        .clone()
        .unwrap_or_else(|| panic!("missing {query}"))
}

#[test]
fn publisher_applies_page_paper_images_alignment_and_visible_text() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    a.resize(760, 800, 1.);
    loaded(&mut a, t.0.join("illustrated.epub"), styled_fixture());
    a.act(Action::Original(true));
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(b.toc.iter().map(|c| c.page).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(b.view.pages.len(), 4);
    let width = b.view.dims[0].0;
    let pixels = b
        .cache
        .iter()
        .find(|(tile, _)| tile.page == 0 && tile.x == 0 && tile.y == 0)
        .unwrap()
        .1
        .as_ref()
        .unwrap()
        .pixels();
    assert_eq!(pixels[..4], [244, 249, 254, 255]);
    assert!(pixels.chunks_exact(4).any(|p| p == [250, 249, 237, 255]));
    let n = pixels
        .chunks_exact(4)
        .filter(|p| *p == [26, 126, 244, 255])
        .count();
    assert!(
        n > 5000 && n < 16000,
        "image should respect max-width, got {n} pixels"
    );
    let heading = epub_hit(&mut a, "潮声").boxes[0];
    assert!((heading.center().x - width / 2.).abs() < 3.);
    let lead = epub_hit(&mut a, "海风来了").boxes[0];
    assert!(lead.height() < heading.height() && lead.x0 >= 72.);
    select_point(&mut a, 0, lead.x0 + 1., lead.center().y, true);
    select_point(&mut a, 0, lead.x1 - 1., lead.center().y, false);
    assert_eq!(selected(&mut a).unwrap(), "海风来了");
    let right = epub_hit(&mut a, "木船");
    assert_eq!(right.page, 0);
    assert!(right.boxes[0].x1 > width * 0.86);
    for hidden in ["略过", "整段隐藏"] {
        a.search(hidden.into(), false);
        wait(&mut a);
        assert!(a.book.as_ref().unwrap().hit.is_none());
    }
    a.act(Action::Theme);
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    let pixels = b
        .cache
        .iter()
        .find(|(tile, _)| tile.page == 0 && tile.x == 0 && tile.y == 0)
        .unwrap()
        .1
        .as_ref()
        .unwrap()
        .pixels();
    assert_eq!(pixels[..4], [39, 36, 32, 255]);
    assert!(pixels.chunks_exact(4).any(|p| p == [26, 126, 244, 255]));
    a.act(Action::Original(false));
    wait(&mut a);
    assert_eq!(epub_hit(&mut a, "整段隐藏").page, 0);
}

#[test]
fn publisher_vertical_search_selection_and_column_direction() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    loaded(&mut a, t.0.join("letter.epub"), styled_fixture());
    a.act(Action::Original(true));
    wait(&mut a);
    a.act(Action::Select(2));
    wait(&mut a);
    let first = epub_hit(&mut a, "灯塔来信");
    assert_eq!(first.page, 2);
    let (begin, end) = (first.boxes[0], *first.boxes.last().unwrap());
    assert!(begin.center().x == end.center().x && begin.y0 < end.y1);
    select_point(&mut a, first.page, begin.center().x, begin.y0 + 1., true);
    select_point(&mut a, first.page, end.center().x, end.y1 - 1., false);
    assert_eq!(selected(&mut a).unwrap(), "灯塔来信");
    let second = epub_hit(&mut a, "清晨").boxes[0];
    assert!(second.x1 < begin.x0);
    let left = epub_hit(&mut a, "小船");
    assert_eq!(left.page, 3);
    let right = epub_hit(&mut a, "大海");
    assert!(left.boxes[0].x1 < right.boxes[0].x0);
}

#[test]
fn publisher_preference_is_local_and_anchor_survives_reflow_and_reopen() {
    let t = Temp::new();
    let hist = t.0.join("history.json");
    let mut a = App::new(hist.clone(), false);
    let path = t.0.join("book.epub");
    loaded(&mut a, path.clone(), epub_fixture(true));
    a.act(Action::Select(1));
    wait(&mut a);
    let anchor = a.book.as_ref().unwrap().record().epub_offset;
    assert!(anchor.unwrap() > 0);
    a.act(Action::Original(true));
    a.act(Action::Pair(true));
    for n in [610, 750, 890, 1150] {
        a.resize(n, 560, 1.);
    }
    a.act(Action::Plus);
    wait(&mut a);
    for mode in [true, false, true] {
        a.act(Action::Original(mode));
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.epub.as_ref().unwrap().spec.original, mode);
        assert_eq!(b.record().epub_offset, anchor);
        assert_eq!(b.view.current(), b.toc[1].page);
    }
    a.act(Action::History);
    let mut a = App::new(hist, false);
    loaded(&mut a, t.0.join("other.epub"), epub_fixture(false));
    assert!(
        a.book
            .as_ref()
            .unwrap()
            .epub
            .as_ref()
            .unwrap()
            .spec
            .original
    );
    a.open(path, String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.layout.original_epub() && b.epub.as_ref().unwrap().spec.original);
    assert_eq!(b.record().epub_offset, anchor);
    assert_eq!(b.view.current(), b.toc[1].page);
    loaded(&mut a, t.0.join("book.pdf"), sample(2));
    a.act(Action::Original(true));
    let b = a.book.as_ref().unwrap();
    assert!(
        b.layout.original.is_none()
            && !crate::layout_menu::options(b).contains(&Action::Original(true))
    );
}

#[test]
fn epub_layout_menu_all_seven_rows_fit_at_minimum_size() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    loaded(&mut a, t.0.join("cover.epub"), epub_with_cover(true, true));
    a.act(Action::PageLayout);
    for dpi in [1., 1.25, 1.5, 1.75, 2., 2.5] {
        a.resize((524. * dpi) as i32, (350. * dpi) as i32, dpi);
        let mut buf = vec![0; (a.w * a.h * 4) as usize];
        let anchor = crate::ui::render(&a, &mut buf).rect(Action::PageLayout);
        let menu = crate::layout_menu::render(&a, &mut buf, anchor);
        let options = crate::layout_menu::options(a.book.as_ref().unwrap());
        assert_eq!(options.len(), 7);
        let mut last = anchor.bottom();
        for &act in options {
            let r = menu.rect(act);
            assert!(r.w > 0 && r.right() <= a.w && r.y >= last && r.bottom() < a.h);
            assert_eq!(menu.at(r.x + r.w / 2, r.y + r.h / 2), act);
            last = r.bottom();
        }
    }
    a.act(Action::Original(true));
    wait(&mut a);
    assert!(a.book.as_ref().unwrap().epub.as_ref().unwrap().has_cover);
}

#[test]
fn epub_prefers_publisher_unless_simple_was_saved_for_that_book() {
    let t = Temp::new();
    let hist = t.0.join("history.json");
    let first = t.0.join("first.epub");
    let old = t.0.join("legacy.epub");
    let simple = t.0.join("simple.epub");
    for name in [&first, &old, &simple] {
        fs::write(name, styled_fixture()).unwrap();
    }
    // Both omitted layouts and pre-0.5 layouts lack a choice of stylesheet.
    fs::write(
        &hist,
        serde_json::to_vec(&serde_json::json!({"recent":[
            {"path":old,"layout":{"paired":true}},
            {"path":simple,"layout":{"original":false}}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let mut a = App::new(hist.clone(), false);
    a.open(first.clone(), String::new(), || {});
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.epub.as_ref().unwrap().spec.original);
    assert_eq!(b.layout, ReadingLayout::default());
    assert_eq!(b.toc[1].page, 1);
    a.act(Action::Select(1));
    let anchor = a.book.as_ref().unwrap().record().epub_offset;
    a.act(Action::Original(false));
    wait(&mut a);
    a.act(Action::History);
    let stored = History::read(&hist).unwrap();
    assert_eq!(stored.find(&first).unwrap().layout.original, Some(false));
    let mut a = App::new(hist, false);
    for (path, mode) in [(&old, true), (&simple, false), (&first, false)] {
        a.open(path.clone(), String::new(), || {});
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.epub.as_ref().unwrap().spec.original, mode);
        assert_eq!(b.layout.original_epub(), mode);
        assert_eq!(b.view.area, a.area());
    }
    assert_eq!(a.book.as_ref().unwrap().record().epub_offset, anchor);
    a.act(Action::Original(true));
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert!(b.epub.as_ref().unwrap().spec.original);
    assert_eq!(b.record().epub_offset, anchor);
}

#[test]
fn compact_toolbars_keep_hit_targets_and_edit_fields_in_bounds() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    for (name, bytes) in [("test.pdf", sample(5)), ("test.epub", styled_fixture())] {
        loaded(&mut a, t.0.join(name), bytes);
        for (width, dpi) in [
            (524, 1.),
            (524, 1.25),
            (619, 1.5),
            (620, 1.75),
            (719, 2.),
            (720, 1.25),
            (960, 2.5),
        ] {
            a.resize(
                (width as f64 * dpi).round() as i32,
                (360. * dpi) as i32,
                dpi,
            );
            let mut buf = vec![0; (a.w * a.h * 4) as usize];
            assert_eq!(a.bar(), a.d(36));
            let layout = crate::ui::render(&a, &mut buf);
            let mut buttons: Vec<_> = layout.zones.iter().filter(|(r, _)| r.y < a.bar()).collect();
            buttons.sort_by_key(|(r, _)| r.x);
            let mut end = 0;
            for &(r, act) in buttons {
                assert!(
                    r.x >= end && r.right() <= a.w && r.y >= 0 && r.bottom() <= a.bar(),
                    "{act:?} {r:?}"
                );
                assert!(r.h >= a.d(25) && r.h <= a.d(28));
                assert_eq!(layout.at(r.x + r.w / 2, r.y + r.h / 2), act);
                end = r.right();
            }
            for action in [Action::Find, Action::Go] {
                a.act(action);
                let l = crate::ui::render(&a, &mut buf);
                let top = if a.is_epub() { 0 } else { a.bar() };
                assert_eq!(a.area().y, top + a.d(36));
                assert_eq!(l.edit, crate::ui::edit_box(&a));
                assert!(l.edit.y >= top && l.edit.bottom() <= a.area().y && l.edit.h >= a.d(20));
                for button in [Action::Submit, Action::Cancel] {
                    let r = l.rect(button);
                    assert!(r.x >= l.edit.right() && r.right() <= a.w && r.bottom() <= a.area().y);
                    assert_eq!(l.at(r.x + r.w / 2, r.y + r.h / 2), button);
                }
                a.act(Action::Cancel);
            }
        }
        wait(&mut a);
    }
}

#[test]
fn compact_history_clips_rows_and_scrolls_exactly_to_last_entry() {
    let t = Temp::new();
    let mut a = App::new(t.0.join("history.json"), false);
    for i in 0..27 {
        a.lib.data.recent.push(Entry {
            path: format!("Books/story-{i}.epub").into(),
            pages: 300,
            progress: 55.,
            ..Default::default()
        });
    }
    for scale in [1., 1.25, 1.5, 1.75, 2., 2.5] {
        a.home_y = 0;
        a.resize((820. * scale) as i32, (586. * scale) as i32, scale);
        let mut buf = vec![0; (a.w * a.h * 4) as usize];
        let layout = crate::ui::render(&a, &mut buf);
        let m = a.history_metrics();
        assert_eq!(a.bar(), a.d(88));
        assert_eq!(layout.rect(Action::Book(0)).h, a.d(108));
        for i in 1..=5 {
            let r = layout.rect(Action::Book(i));
            assert_eq!(r.h, a.d(52));
            assert_eq!(r.y, a.bar() + m.list_top + (i as i32 - 1) * m.stride);
            let close = layout.rect(Action::Remove(i));
            assert_eq!(
                layout.at(close.x + close.w / 2, close.y + close.h / 2),
                Action::Remove(i)
            );
        }
        a.home_y = m.list_top + m.row_height / 2;
        let layout = crate::ui::render(&a, &mut buf);
        let half = layout.rect(Action::Book(1));
        assert_eq!(half.y, a.bar());
        assert_eq!(layout.at(half.x + 2, half.y + 2), Action::Book(1));
        assert_ne!(layout.at(half.x + 2, half.y - 1), Action::Book(1));
        a.home_y = a.scroll_max();
        let layout = crate::ui::render(&a, &mut buf);
        let last = layout.rect(Action::Book(26));
        assert_eq!(last.h, m.row_height);
        assert_eq!(last.bottom() + a.d(4) + a.d(12), a.area().bottom());
        assert_eq!(layout.at(last.x + 2, last.bottom() - 2), Action::Book(26));
    }
}

pub fn typography_fixture(row: &str, vertical: &str) -> Vec<u8> {
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    let mut original = zip::ZipArchive::new(Cursor::new(epub_fixture(true))).unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(vec![]));
    for i in 0..original.len() {
        let part = original.by_index(i).unwrap();
        if !part.name().contains("Text/") {
            w.raw_copy_file(part).unwrap();
        }
    }
    let mut add = |name: &str, data: &[u8]| {
        w.start_file(name, SimpleFileOptions::default()).unwrap();
        w.write_all(data).unwrap();
    };
    for (file, mode, text) in [
        ("start", "horizontal-tb", row),
        ("end", "vertical-rl", vertical),
    ] {
        add(&format!("OEBPS/Text/{file}.xhtml"),format!(r#"<html><head><link rel="stylesheet" href="../Styles/book.css"/></head><body style="writing-mode:{mode}">{text}</body></html>"#).as_bytes());
    }
    add(
        "OEBPS/Styles/book.css",
        br#"
        @font-face {font-family:'Logo'; src: url('../Fonts/test%20face.ttf') format('truetype')}
        @font-face {font-family:'Logo'; font-weight:700; src:url(../Fonts/bad.otf)}
        .logo {font-family:'Logo',sans-serif;color:#067853}
        h2,p {margin:0; font-size:1em;line-height:1.5}
        img {width:38%}
    "#,
    );
    // Original test font with four square-advance glyphs, L I T O.
    add(
        "OEBPS/Fonts/test face.ttf",
        include_bytes!("../tests/fixtures/letters.ttf"),
    );
    add("OEBPS/Fonts/bad.otf", b"incomplete");
    w.finish().unwrap().into_inner()
}

#[test]
fn ruby_never_changes_source_offsets_search_or_copied_text() {
    use crate::publication::Publication;
    let t = Temp::new();
    let path = t.0.join("reading.epub");
    let mut a = App::new(t.0.join("history.json"), false);
    let row = "<p>新<ruby>橋<rp>（</rp><rt>はしばし</rt><rp>）</rp></ruby>駅</p><p><ruby><rb>東</rb><rb>京</rb><rt>とう</rt><rt>きょう</rt></ruby><ruby>町<rt style='display:none'>まち</rt></ruby></p>";
    let column = "<p>第12章<ruby>海辺<rt>うみべ</rt></ruby>ABC</p>";
    loaded(&mut a, path.clone(), typography_fixture(row, column));
    let rich = Publication::open(&path, true).unwrap();
    let plain = Publication::open(&path, false).unwrap();
    assert_eq!(rich.blocks.len(), plain.blocks.len());
    for (r, p) in rich.blocks.iter().zip(&plain.blocks) {
        assert_eq!((&r.data, r.start), (&p.data, p.start));
        assert!(p.ruby.is_empty());
    }
    assert_eq!(rich.blocks[0].data, "新橋駅");
    let second = &rich.blocks[1];
    assert_eq!(
        second
            .ruby
            .iter()
            .map(|r| (&second.data[r.start..r.end], r.text.as_str()))
            .collect::<Vec<_>>(),
        [("東", "とう"), ("京", "きょう")]
    );
    a.search("はしばし".into(), false);
    wait(&mut a);
    assert!(a.book.as_ref().unwrap().hit.is_none());
    let hit = epub_hit(&mut a, "新橋駅");
    let (start, end) = (hit.boxes[0], *hit.boxes.last().unwrap());
    select_point(&mut a, 0, start.x0 + 1., start.center().y, true);
    select_point(&mut a, 0, end.x1 - 1., end.center().y, false);
    assert_eq!(selected(&mut a).unwrap(), "新橋駅");
    let hit = epub_hit(&mut a, "第12章海辺ABC");
    let (start, end) = (hit.boxes[0], *hit.boxes.last().unwrap());
    select_point(&mut a, hit.page, start.center().x, start.y0 + 1., true);
    select_point(&mut a, hit.page, end.center().x, end.y1 - 1., false);
    assert_eq!(selected(&mut a).unwrap(), "第12章海辺ABC");
}

#[test]
fn illustration_preview_uses_original_and_keeps_location() {
    for original in [true, false] {
        let t = Temp::new();
        let mut a = App::new(t.0.join("history.json"), false);
        a.resize(950, 630, 1.);
        loaded(
            &mut a,
            t.0.join("picture.epub"),
            typography_fixture("<img src='../Images/ill%20a.png'/>", "<p>海</p>"),
        );
        a.act(Action::Original(original));
        a.act(Action::Pair(true));
        wait(&mut a);
        let mut buf = vec![0; (a.w * a.h * 4) as usize];
        let l = crate::ui::render(&a, &mut buf);
        assert!(
            !l.zones
                .iter()
                .any(|(_, z)| matches!(z, Action::Illustration(_)))
        );
        a.act(Action::TextMode);
        let l = crate::ui::render(&a, &mut buf);
        let (r, action) = *l
            .zones
            .iter()
            .find(|(_, z)| matches!(z, Action::Illustration(_)))
            .unwrap();
        assert_eq!(l.at(r.x + r.w / 2, r.y + r.h / 2), action);
        assert!(r.w.abs_diff(r.h) <= 1);
        let location = |a: &App| {
            let b = a.book.as_ref().unwrap();
            let map = b.epub.as_ref().unwrap();
            (
                b.view.current(),
                map.offset(b.view.current()),
                map.spec.font.points,
                b.view.progress(),
            )
        };
        let saved = location(&a);
        a.act(action);
        let first = a.picture().unwrap().id;
        a.act(Action::Cancel);
        a.act(action);
        assert_ne!(a.picture().unwrap().id, first);
        wait(&mut a);
        let bounds = crate::picture::area(&a);
        let pic = a.picture().unwrap();
        assert_eq!(pic.image.as_ref().unwrap().width(), 2);
        let old = pic.rect(bounds);
        let l = crate::ui::render(&a, &mut buf);
        assert_eq!(l.at(a.w / 2, a.h / 2), Action::PictureArea);
        assert!(l.rect(Action::FitPage).w > 0);
        let center = ((a.h / 2 * a.w + a.w / 2) * 4) as usize;
        assert_eq!(buf[center..center + 4], [26, 126, 244, 255]);
        let anchor = old.y + old.h / 4;
        a.wheel(a.w / 2, anchor, -3., false, false);
        let new = a.picture().unwrap().rect(bounds);
        assert!(new.h > old.h);
        assert!((new.y + new.h / 4 - anchor).abs() <= 1);
        a.picture_mut().unwrap().pan(bounds, 0, 2000);
        assert_eq!(a.picture().unwrap().rect(bounds).y, bounds.y);
        a.act(Action::Actual);
        assert_eq!(a.picture().unwrap().rect(bounds).w, 2);
        a.act(Action::FitPage);
        assert_eq!(a.picture().unwrap().rect(bounds), old);
        a.act(Action::Cancel);
        assert!(a.picture().is_none());
        assert_eq!(location(&a), saved);
    }
}

fn bookmark_window(t: &Temp, name: &str, bytes: Vec<u8>) -> App {
    let mut a = App::new(t.0.join("history.json"), false);
    a.resize(1050, 740, 1.);
    let p = t.0.join(name);
    if !p.exists() {
        fs::write(&p, bytes).unwrap();
    }
    a.open(p, String::new(), || {});
    wait(&mut a);
    assert!(a.book.is_some(), "{}", a.notice);
    a
}

// Stamp the file in the past so even a same-byte rewrite is observable on
// filesystems with coarse timestamp resolution.
fn stamp_for_write_check(path: &std::path::Path) -> std::time::SystemTime {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(946684800))
        .unwrap();
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn checkpoints_write_only_a_visit_or_changed_reading_state() {
    assert_eq!(CHECKPOINT_MS, 300_000);
    let t = Temp::new();
    let history = t.0.join("history.json");
    let config = t.0.join("config.json");
    let mut a = bookmark_window(&t, "reading.pdf", sample(9));
    a.act(Action::Theme);
    a.resize(1030, 720, 1.);
    a.act(Action::Jump(3));
    a.act(Action::ToggleBookmark);
    assert!(t.0.join("bookmarks.json").exists());
    assert!(!history.exists() && !config.exists());
    a.save();
    let old = stamp_for_write_check(&history);
    assert_eq!(History::read(&history).unwrap().recent[0].position.page, 4);
    a.save();
    a.act(Action::Next);
    a.act(Action::Prev);
    a.save();
    assert_eq!(fs::metadata(&history).unwrap().modified().unwrap(), old);
    a.act(Action::Plus);
    a.change(|v| v.scroll(v.y + 127, v.pan));
    let expected = a.book.as_ref().unwrap().record();
    assert_eq!(fs::metadata(&history).unwrap().modified().unwrap(), old);
    a.save();
    assert_ne!(fs::metadata(&history).unwrap().modified().unwrap(), old);
    assert!(History::read(&history).unwrap().recent[0].same_reading(&expected));
    let old = stamp_for_write_check(&history);
    a.act(Action::History);
    a.save();
    assert_eq!(fs::metadata(&history).unwrap().modified().unwrap(), old);
    assert!(!config.exists());
}

#[test]
fn successful_switch_and_return_home_save_the_outgoing_book() {
    let t = Temp::new();
    let history = t.0.join("history.json");
    let mut a = bookmark_window(&t, "first.pdf", sample(9));
    a.act(Action::Jump(5));
    a.open(t.0.join("missing.epub"), String::new(), || {});
    wait(&mut a);
    assert!(!history.exists());
    assert_eq!(a.book.as_ref().unwrap().view.current(), 5);
    let path = t.0.join("next.epub");
    fs::write(&path, epub_fixture(true)).unwrap();
    a.open(path.clone(), String::new(), || {});
    wait(&mut a);
    let disk = History::read(&history).unwrap();
    assert_eq!(disk.recent.len(), 1);
    assert_eq!(disk.recent[0].position.page, 6);
    a.act(Action::Select(1));
    let offset = a.book.as_ref().unwrap().record().epub_offset;
    assert!(offset.is_some_and(|o| o > 0));
    a.act(Action::Plus);
    wait(&mut a);
    a.act(Action::History);
    let disk = History::read(&history).unwrap();
    assert_eq!(disk.recent.len(), 2);
    assert_eq!(disk.find(&path).unwrap().epub_offset, offset);
    assert!(!t.0.join("config.json").exists());
}

#[test]
fn later_close_and_resize_do_not_supersede_newer_reading_actions() {
    let t = Temp::new();
    let history = t.0.join("history.json");
    let mut first = bookmark_window(&t, "shared.pdf", sample(10));
    let mut second = bookmark_window(&t, "shared.pdf", vec![]);
    let mut idle = bookmark_window(&t, "shared.pdf", vec![]);
    first.act(Action::Jump(6));
    std::thread::sleep(Duration::from_millis(2));
    second.act(Action::Jump(2));
    second.save();
    let old = stamp_for_write_check(&history);
    first.resize(970, 670, 1.);
    first.save();
    idle.act(Action::History);
    assert_eq!(fs::metadata(&history).unwrap().modified().unwrap(), old);
    assert_eq!(History::read(&history).unwrap().recent[0].position.page, 3);
    assert_eq!(first.lib.data.recent[0].position.page, 3);
    first.act(Action::Jump(4));
    first.act(Action::History);
    assert_eq!(History::read(&history).unwrap().recent[0].position.page, 5);
}

#[test]
fn failed_checkpoint_is_retried_without_further_navigation() {
    let t = Temp::new();
    let history = t.0.join("history.json");
    let mut a = bookmark_window(&t, "retry.pdf", sample(7));
    a.act(Action::Jump(3));
    fs::write(&history, b"{").unwrap();
    a.save();
    assert!(a.write_error && a.lib.pending());
    assert_eq!(fs::read(&history).unwrap(), b"{");
    fs::remove_file(&history).unwrap();
    a.save();
    assert!(!a.write_error && !a.lib.pending());
    assert_eq!(History::read(&history).unwrap().recent[0].position.page, 4);
}

#[test]
fn exiting_windows_merge_only_their_own_settings() {
    let t = Temp::new();
    let path = t.0.join("config.json");
    let original = Config {
        width: 900,
        height: 650,
        dpi: 96,
        ..Default::default()
    };
    original.save_on_exit(&path, &Config::default()).unwrap();
    let mut style = original.clone();
    style.dark = true;
    style.epub_font.points = 21;
    style.save_on_exit(&path, &original).unwrap();
    let moved = Config {
        x: -400,
        y: 70,
        width: 1024,
        ..original.clone()
    };
    moved.save_on_exit(&path, &original).unwrap();
    let old = stamp_for_write_check(&path);
    original.save_on_exit(&path, &original).unwrap();
    style.save_on_exit(&path, &original).unwrap();
    let disk = Config::read(&path);
    assert_eq!(
        disk,
        Config {
            dark: true,
            epub_font: style.epub_font,
            ..moved
        }
    );
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), old);
}

#[test]
fn pdf_bookmarks_keep_distinct_page_positions_even_after_history_clear() {
    let t = Temp::new();
    let mut a = bookmark_window(&t, "book.pdf", sample(9));
    assert!(!t.0.join("bookmarks.json").exists());
    a.act(Action::Jump(3));
    a.change(|v| v.zoom_at(Zoom::Percent(235.), None));
    a.change(|v| v.scroll(v.y + 360, 176));
    let original = a.book.as_ref().unwrap().view.position();
    assert!(original.in_page > 0. && original.center_x > 0.5);
    a.act(Action::ToggleBookmark);
    a.change(|v| v.scroll(v.y + 300, v.pan));
    a.act(Action::ToggleBookmark);
    let marks = &a.book.as_ref().unwrap().marks.items;
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[0].title, "第一章");
    let id = marks[0].id;
    a.act(Action::Sidebar);
    a.act(Action::SidebarTab(true));
    let before = a.area();
    a.act(Action::RenameBookmark(id));
    assert_eq!(a.panel, Panel::Rename(id));
    assert_eq!(a.area(), before);
    a.rename_bookmark("  ");
    assert_eq!(a.panel, Panel::Rename(id));
    a.rename_bookmark("  第二节 · 重要例题  ");
    assert_eq!(a.panel, Panel::None);
    a.act(Action::Rotate);
    a.act(Action::FitPage);
    a.act(Action::History);
    a.act(Action::Clear);
    a.act(Action::Confirm);
    assert!(
        History::read(&t.0.join("history.json"))
            .unwrap()
            .recent
            .is_empty()
    );
    drop(a);
    let mut a = bookmark_window(&t, "book.pdf", vec![]);
    let marks = &a.book.as_ref().unwrap().marks.items;
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[0].title, "第二节 · 重要例题");
    a.act(Action::OpenBookmark(id));
    assert_eq!(a.book.as_ref().unwrap().view.position(), original);
    a.act(Action::ToggleBookmark);
    assert_eq!(a.book.as_ref().unwrap().marks.items.len(), 1);
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 0);
    a.act(Action::Forward);
    assert_eq!(a.book.as_ref().unwrap().view.position(), original);
}

#[test]
fn epub_bookmark_tracks_a_fragment_through_pending_reflow_and_reopen() {
    let t = Temp::new();
    let mut a = bookmark_window(&t, "reflow.epub", epub_fixture(true));
    a.act(Action::Select(1));
    let target = a.book.as_ref().unwrap().location();
    let old_page = a.book.as_ref().unwrap().view.current();
    a.act(Action::ToggleBookmark);
    let mark = &a.book.as_ref().unwrap().marks.items[0];
    assert_eq!(mark.title, "码头");
    let id = mark.id;
    a.act(Action::End);
    let end = a.book.as_ref().unwrap().location();
    a.act(Action::Sidebar);
    a.act(Action::SidebarTab(true));
    a.act(Action::Plus);
    a.act(Action::Pair(true));
    a.act(Action::OpenBookmark(id));
    wait(&mut a);
    let b = a.book.as_ref().unwrap();
    assert_eq!(target, b.location());
    assert_eq!(b.mark_page(&b.marks.items[0]), Some(b.view.current()));
    assert_ne!(b.view.current(), old_page);
    a.act(Action::Back);
    assert_eq!(end, a.book.as_ref().unwrap().location());
    a.act(Action::Forward);
    a.act(Action::Original(false));
    a.resize(575, 470, 1.);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().location(), target);
    a.act(Action::Jump(0));
    a.act(Action::History);
    a.open(t.0.join("reflow.epub"), String::new(), || {});
    wait(&mut a);
    a.act(Action::OpenBookmark(id));
    assert_eq!(a.book.as_ref().unwrap().location(), target);
    a.act(Action::ToggleBookmark);
    assert!(a.book.as_ref().unwrap().marks.items.is_empty());
}

#[test]
fn jump_trail_ignores_scrolling_coalesces_drags_and_branches() {
    let t = Temp::new();
    let mut a = bookmark_window(&t, "jumps.pdf", sample(18));
    a.act(Action::Next);
    a.change(|v| v.scroll(v.y + 37, v.pan));
    let start = a.book.as_ref().unwrap().location();
    a.act(Action::Jump(6));
    a.act(Action::Jump(6));
    a.act(Action::Select(0));
    assert_eq!(a.book.as_ref().unwrap().view.current(), 1);
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 6);
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().location(), start);
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().location(), start);
    a.act(Action::Forward);
    let mid = a.book.as_ref().unwrap().location();
    a.book.as_mut().unwrap().begin_seek();
    for step in 50..85 {
        a.change(|v| v.seek(step as f64 / 100.));
    }
    a.book.as_mut().unwrap().finish_seek();
    let dest = a.book.as_ref().unwrap().location();
    a.act(Action::Forward);
    assert_eq!(a.book.as_ref().unwrap().location(), dest);
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().location(), mid);
    a.act(Action::End);
    a.act(Action::Forward);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 17);
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().location(), mid);
    a.act(Action::History);
    a.open(t.0.join("jumps.pdf"), String::new(), || {});
    wait(&mut a);
    let here = a.book.as_ref().unwrap().location();
    a.act(Action::Back);
    assert_eq!(a.book.as_ref().unwrap().location(), here);
}

#[test]
fn search_hit_adds_a_return_location_and_a_miss_does_not() {
    let t = Temp::new();
    let mut a = bookmark_window(&t, "search.pdf", sample(11));
    a.act(Action::Find);
    a.search("Paper 00008".into(), false);
    wait(&mut a);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 7);
    a.search("no such text".into(), false);
    wait(&mut a);
    a.act(Action::Back);
    assert_eq!(a.panel, Panel::None);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 0);
    a.act(Action::Forward);
    assert_eq!(a.book.as_ref().unwrap().view.current(), 7);
}

#[test]
fn bookmark_changes_merge_across_windows_and_never_revive_removed_ids() {
    let t = Temp::new();
    let mut a = bookmark_window(&t, "same.pdf", sample(8));
    let mut b = bookmark_window(&t, "same.pdf", vec![]);
    let mut c = bookmark_window(&t, "another.pdf", sample(5));
    a.act(Action::Jump(4));
    a.act(Action::ToggleBookmark);
    let id = a.book.as_ref().unwrap().marks.items[0].id;
    b.act(Action::Jump(2));
    b.act(Action::ToggleBookmark);
    c.act(Action::Jump(2));
    c.act(Action::ToggleBookmark);
    assert_eq!(b.book.as_ref().unwrap().marks.items.len(), 2);
    a.book
        .as_mut()
        .unwrap()
        .marks
        .rename(id, "一号窗口")
        .unwrap();
    b.book.as_mut().unwrap().marks.remove(id).unwrap();
    assert!(
        a.book
            .as_mut()
            .unwrap()
            .marks
            .rename(id, "过期修改")
            .is_err()
    );
    c.refresh_bookmarks();
    assert_eq!(c.book.as_ref().unwrap().marks.items.len(), 1);
    a.refresh_bookmarks();
    let book = a.book.as_ref().unwrap();
    assert_eq!(book.marks.items.len(), 1);
    assert_eq!(book.mark_page(&book.marks.items[0]), Some(2));
    assert!(book.marks.get(id).is_none());
    let id = book.marks.items[0].id;
    a.act(Action::DeleteBookmark(id));
    b.refresh_bookmarks();
    assert!(b.book.as_ref().unwrap().marks.items.is_empty());
    c.refresh_bookmarks();
    assert_eq!(c.book.as_ref().unwrap().marks.items.len(), 1);
}

#[test]
fn corrupt_bookmarks_never_overwritten_or_reported_as_saved() {
    let t = Temp::new();
    let path = t.0.join("bookmarks.json");
    fs::write(&path, b"{incomplete").unwrap();
    let mut a = bookmark_window(&t, "bad.pdf", sample(2));
    a.act(Action::ToggleBookmark);
    assert!(a.notice.contains("bookmarks.json"));
    assert_eq!(fs::read(&path).unwrap(), b"{incomplete");
    assert!(a.book.as_ref().unwrap().marks.items.is_empty());
}

#[test]
fn missing_chapter_uses_document_text_without_overwriting_manual_names() {
    let t = Temp::new();
    for (file, bytes, text) in [
        ("title.pdf", sample(4), "Paper 00001"),
        (
            "title.epub",
            typography_fixture("<p>海<ruby>辺<rt>べ</rt></ruby>の手紙</p>", "<p>End</p>"),
            "海辺の手紙",
        ),
    ] {
        let mut a = bookmark_window(&t, file, bytes);
        a.book.as_mut().unwrap().toc.clear();
        a.act(Action::ToggleBookmark);
        let start = Instant::now();
        loop {
            a.poll();
            if a.book.as_ref().unwrap().marks.items[0].title == text {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "title was {}",
                a.book.as_ref().unwrap().marks.items[0].title
            );
            std::thread::sleep(Duration::from_millis(4));
        }
        a.act(Action::Next);
        a.act(Action::ToggleBookmark);
        let marks = &mut a.book.as_mut().unwrap().marks;
        let id = marks.items.last().unwrap().id;
        marks.rename(id, "手动命名").unwrap();
        marks.fill_title(id, "延迟返回的标题").unwrap();
        wait(&mut a);
        assert_eq!(
            a.book.as_ref().unwrap().marks.get(id).unwrap().title,
            "手动命名"
        );
    }
}

#[test]
fn bookmark_sidebar_tabs_hit_targets_and_high_dpi_small_window() {
    let t = Temp::new();
    let mut a = bookmark_window(&t, "sidebar.pdf", sample(14));
    a.act(Action::Sidebar);
    let render = |a: &App| crate::ui::render(a, &mut vec![0; (a.w * a.h * 4) as usize]);
    let check = |layout: &crate::draw::Layout, action: Action| {
        let r = layout.rect(action);
        assert!(r.w > 0 && r.h > 0, "missing {action:?}");
        assert_eq!(layout.at(r.x + r.w / 2, r.y + r.h / 2), action);
    };
    let toc = render(&a);
    check(&toc, Action::SidebarTab(true));
    a.act(Action::SidebarTab(true));
    let empty = render(&a);
    assert!(empty.labels.iter().any(|l| l.text == "还没有书签"));
    check(&empty, Action::ToggleBookmark);
    for i in 1..13 {
        a.act(Action::Jump(i));
        a.act(Action::ToggleBookmark);
    }
    for scale in [1., 1.25, 1.5, 2.] {
        a.resize((524. * scale) as i32, (350. * scale) as i32, scale);
        let b = a.book.as_ref().unwrap();
        let id = b.marks.items.last().unwrap().id;
        assert!(a.toc_max() > 0);
        a.toc_y = a.toc_max();
        let layout = render(&a);
        for action in [
            Action::OpenBookmark(id),
            Action::RenameBookmark(id),
            Action::DeleteBookmark(id),
            Action::ToggleBookmark,
            Action::SidebarTab(false),
            Action::SidebarTab(true),
            Action::TocTrack,
        ] {
            check(&layout, action);
        }
        assert!(
            layout
                .labels
                .iter()
                .all(|l| l.rect.x >= 0 && l.rect.right() <= a.w && l.rect.bottom() <= a.h)
        );
        a.act(Action::RenameBookmark(id));
        let editing = render(&a);
        check(&editing, Action::Submit);
        check(&editing, Action::Cancel);
        assert!(editing.edit.w > 0 && editing.edit.right() < editing.rect(Action::Submit).x);
        assert!(editing.labels.iter().any(|l| l.text == "书签名称"));
        a.act(Action::Cancel);
        assert_eq!(a.panel, Panel::None);
    }
    a.act(Action::ToggleControls);
    assert!(
        render(&a)
            .zones
            .iter()
            .all(|(_, act)| !matches!(act, Action::OpenBookmark(_)))
    );
    a.act(Action::ToggleControls);
    assert!(a.show_marks);
    a.act(Action::SidebarTab(false));
    check(&render(&a), Action::Select(0));
}

#[test]
fn pdf_bookmark_follows_the_focused_page_across_pairing_and_direction() {
    let mut v = View::new(
        vec![(540., 980.), (540., 1100.), (540., 810.), (540., 980.)],
        bx(0, 0, 800, 600),
        1.,
        Position {
            zoom: Zoom::Percent(210.),
            ..Default::default()
        },
    );
    v.go(2);
    v.scroll(v.y + 873, 181);
    let pos = v.page_position();
    let relative = |v: &View| {
        let r = v.rect(2);
        (
            (v.area.x + v.area.w / 2 - r.x) as f64 / r.w as f64,
            (v.area.y + 14 - r.y) as f64 / r.h as f64,
        )
    };
    let reference = relative(&v);
    for rtl in [false, true] {
        v.set_layout(ReadingLayout {
            paired: true,
            rtl,
            ..Default::default()
        });
        v.go(0);
        v.resume(pos);
        assert_eq!(v.current(), 2);
        let now = relative(&v);
        assert!((now.0 - reference.0).abs() < 0.001 && (now.1 - reference.1).abs() < 0.001);
        let ret = v.page_position();
        v.set_layout(ReadingLayout::default());
        v.go(1);
        v.resume(ret);
        assert_eq!(relative(&v), reference);
    }
}

#[test]
fn closing_an_old_window_does_not_revive_removed_history() {
    let t = Temp::new();
    let file = t.0.join("history.json");
    let mut reader = bookmark_window(&t, "open.pdf", sample(9));
    reader.save();
    let mut stale = bookmark_window(&t, "open.pdf", vec![]);
    stale.act(Action::Jump(3));
    let mut home = App::new(file.clone(), false);
    home.act(Action::Remove(0));
    assert!(History::read(&file).unwrap().recent.is_empty());
    stale.act(Action::History);
    reader.act(Action::History);
    assert!(History::read(&file).unwrap().recent.is_empty());
    let mut fresh = bookmark_window(&t, "open.pdf", vec![]);
    fresh.save();
    assert_eq!(History::read(&file).unwrap().recent.len(), 1);
}

#[test]
fn exit_retries_only_failed_portable_files() {
    let t = Temp::new();
    let file = t.0.join("history.json");
    let config = t.0.join("config.json");
    let mut reader = bookmark_window(&t, "exit.pdf", sample(9));
    reader.act(Action::Jump(4));
    reader.act(Action::Theme);
    let mut cfg = Config::default();
    let mut saved = cfg.clone();
    fs::write(&config, b"unrelated").unwrap();
    fs::write(&file, b"{").unwrap();
    let error = reader.save_on_exit(&mut cfg, &mut saved, &config).unwrap();
    assert!(error.contains("config.json") && error.contains("history.json"));
    assert_eq!(fs::read(&config).unwrap(), b"unrelated");
    assert_eq!(fs::read(&file).unwrap(), b"{");
    fs::remove_file(&file).unwrap();
    let error = reader.save_on_exit(&mut cfg, &mut saved, &config).unwrap();
    assert!(error.contains("config.json") && !error.contains("history.json"));
    let stamp = stamp_for_write_check(&file);
    fs::remove_file(&config).unwrap();
    assert!(reader.save_on_exit(&mut cfg, &mut saved, &config).is_none());
    assert_eq!(History::read(&file).unwrap().recent[0].position.page, 5);
    assert!(Config::read(&config).dark);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), stamp);
    let stamp = stamp_for_write_check(&config);
    reader.act(Action::Next);
    let backup = t.0.join("backup");
    fs::rename(&file, &backup).unwrap();
    fs::write(&file, b"{").unwrap();
    let error = reader.save_on_exit(&mut cfg, &mut saved, &config).unwrap();
    assert!(error.contains("history.json") && !error.contains("config.json"));
    fs::remove_file(&file).unwrap();
    fs::rename(backup, &file).unwrap();
    assert!(reader.save_on_exit(&mut cfg, &mut saved, &config).is_none());
    assert_eq!(fs::metadata(&config).unwrap().modified().unwrap(), stamp);
    assert_eq!(History::read(&file).unwrap().recent[0].position.page, 6);
}

#[test]
fn full_hd_tiles_fit_two_strips_and_4k_has_room_for_an_initial_scroll() {
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let mut view = View::new(
            vec![(510., 720.); 12],
            bx(0, 36, w, h - 65),
            1.,
            Position::default(),
        );
        let tiles = view.tiles();
        let bytes: usize = tiles.iter().map(|k| k.bytes()).sum();
        if w == 1920 {
            assert_eq!(tiles.len(), 2);
            assert!(bytes <= 10 * 1024 * 1024);
        } else {
            assert!(bytes <= 38 * 1024 * 1024);
            view.scroll(440, 0);
            assert!(view.tiles().iter().all(|tile| tiles.contains(tile)));
        }
    }
}

mod settings {
    use super::*;
    use crate::app::Action::{Setting, Settings};
    use crate::settings::{Control as C, Fit, Level, Preferences, TABS, Tab};
    use crate::ui::render;
    fn click(a: &mut App, c: C) {
        a.act(Setting(c));
    }

    #[test]
    fn drawer_is_modal_and_every_option_fits_at_fractional_dpi() {
        let t = Temp::new();
        let mut a = App::new(t.0.join("history.json"), false);
        for (w, h, dpi) in [
            (524, 350, 1.),
            (524, 350, 1.25),
            (620, 416, 1.5),
            (720, 460, 1.75),
            (900, 640, 2.),
            (960, 750, 1.),
        ] {
            a.resize((w as f64 * dpi) as i32, (h as f64 * dpi) as i32, dpi);
            let mut buf = vec![0; (a.w * a.h * 4) as usize];
            assert!(render(&a, &mut buf).rect(Settings).w > 0);
            a.act(Settings);
            for (tab, _) in TABS {
                click(&mut a, C::Section(tab));
                let l = render(&a, &mut buf);
                assert_eq!(l.at(1, 1), Action::Cancel);
                assert!(l.rect(Setting(C::Apply)).w > 0);
                assert_eq!(l.rect(Action::Open).w, 0);
                for (r, action) in &l.zones {
                    assert!(matches!(action, Action::Cancel | Setting(_)));
                    assert!(
                        r.w > 0
                            && r.h > 0
                            && r.x >= 0
                            && r.y >= 0
                            && r.right() <= a.w
                            && r.bottom() <= a.h,
                        "{tab:?} {action:?} {r:?}"
                    );
                    assert_eq!(l.at(r.x + r.w / 2, r.y + r.h / 2), *action);
                    if matches!(action, Setting(_)) {
                        for (other, a2) in &l.zones {
                            if a2 != action {
                                let part = r.intersect(*other);
                                assert!(part.w == 0 || part.h == 0, "{action:?} and {a2:?}");
                            }
                        }
                    }
                }
                for label in &l.labels {
                    assert!(
                        label.rect.bottom() <= a.h && label.rect.right() <= a.w,
                        "{}",
                        label.text
                    );
                }
                let s = a.settings.as_mut().unwrap();
                s.move_focus(&l, true);
                assert_eq!(s.focus, Some(C::Apply));
                s.move_focus(&l, false);
                assert_eq!(s.focus, Some(C::Section(Tab::Appearance)));
                s.switch_tab(false);
                s.switch_tab(true);
                assert_eq!(s.tab, tab);
            }
            a.act(Action::Cancel);
            assert!(a.settings.is_none());
        }
    }
    #[test]
    fn preview_cancel_close_and_apply_have_distinct_lifetimes() {
        let t = Temp::new();
        let cfg = t.0.join("config.json");
        let hist = t.0.join("history.json");
        let mut a = bookmark_window(&t, "reader.pdf", sample(8));
        a.act(Action::Jump(2));
        let before = a.book.as_ref().unwrap().record();
        let mut current = Config::default();
        let mut saved = current.clone();
        let mut pixels = vec![0; (a.w * a.h * 4) as usize];
        let page = render(&a, &mut pixels);
        assert!(page.rect(Settings).w > 0);
        a.act(Settings);
        for c in [
            C::Theme(Some(true)),
            C::Paper(Some(0xe1e0cb)),
            C::Size(5),
            C::Speed(Level::High),
            C::Minutes(0),
        ] {
            click(&mut a, c);
        }
        assert!(a.dark && a.epub_font.points == 20);
        assert_eq!(a.wheel_pixels(3.), 198);
        a.act(Action::Next);
        a.wheel(400, 260, 3., false, true);
        a.save();
        assert!(!hist.exists() && !cfg.exists());
        assert!(a.book.as_ref().unwrap().record().same_reading(&before));
        a.act(Action::Cancel);
        assert!(!a.dark);
        assert_eq!(a.prefs, Preferences::default());
        assert_eq!(a.epub_font.points, 15);
        a.act(Settings);
        click(&mut a, C::Paper(Some(0x103450)));
        click(&mut a, C::Minutes(15));
        click(&mut a, C::SmoothScroll);
        click(&mut a, C::SmoothZoom);
        click(&mut a, C::Apply);
        assert_eq!(a.prefs.checkpoint_ms(), 900_000);
        assert!(!cfg.exists() && !hist.exists());
        let prefs = a.prefs;
        a.act(Settings);
        click(&mut a, C::Reset);
        assert_eq!(a.prefs, Preferences::default());
        assert_eq!(a.save_on_exit(&mut current, &mut saved, &cfg), None);
        let disk = Config::read(&cfg);
        assert_eq!(disk.preferences, prefs);
        assert!(!disk.preferences.smooth_scroll && !disk.preferences.smooth_zoom);
        assert!(History::read(&hist).unwrap().recent[0].same_reading(&before));
    }
    #[test]
    fn system_theme_and_independent_window_changes_merge_per_option() {
        let t = Temp::new();
        let path = t.0.join("config.json");
        let base = Config::default();
        let mut first = base.clone();
        first.preferences.paper = Some(0xfff9ed);
        first.preferences.follow_system = true;
        first.preferences.spacing.line = Level::Low;
        first.save_on_exit(&path, &base).unwrap();
        let mut second = base.clone();
        second.preferences.spacing.margin = Level::High;
        second.preferences.speed = Level::High;
        second.save_on_exit(&path, &base).unwrap();
        let disk = Config::read(&path);
        let mut a = App::new(t.0.join("history.json"), false);
        a.load_settings(&disk, true);
        assert!(a.dark);
        assert_eq!(a.prefs.paper, first.preferences.paper);
        assert_eq!(a.prefs.spacing.line, Level::Low);
        assert_eq!(a.prefs.spacing.margin, Level::High);
        assert_eq!(a.prefs.speed, Level::High);
        a.act(Settings);
        click(&mut a, C::Theme(Some(true)));
        a.system_theme(false);
        assert!(a.dark);
        a.act(Action::Cancel);
        assert!(!a.dark && a.prefs.follow_system);
        a.act(Action::Theme);
        assert!(a.dark && !a.prefs.follow_system);
        a.system_theme(false);
        assert!(a.dark);
    }
    #[test]
    fn first_open_defaults_leave_pdf_resume_and_epub_alone() {
        let t = Temp::new();
        let mut a = bookmark_window(&t, "first.pdf", sample(7));
        a.act(Action::Jump(3));
        let first = a.book.as_ref().unwrap().record();
        a.act(Settings);
        click(&mut a, C::Paired(true));
        click(&mut a, C::Zoom(Fit::Page));
        click(&mut a, C::Wide);
        click(&mut a, C::Apply);
        assert!(a.book.as_ref().unwrap().record().same_reading(&first));
        let path = t.0.join("other.pdf");
        fs::write(&path, sample(6)).unwrap();
        a.open(path, String::new(), || {});
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(b.layout.paired && !b.layout.wide_alone);
        assert_eq!(b.view.zoom, Zoom::Page);
        let epub = t.0.join("original.epub");
        fs::write(&epub, epub_fixture(true)).unwrap();
        a.open(epub, String::new(), || {});
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(!b.layout.paired && b.epub.as_ref().unwrap().spec.original);
        a.open(first.path.clone(), String::new(), || {});
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert_eq!(b.view.current(), 3);
        assert_eq!(b.layout, first.layout);
        assert_eq!(b.view.zoom, first.position.zoom);
    }

    #[test]
    fn epub_paper_preserves_anchor_and_spacing_is_simple_only() {
        let t = Temp::new();
        let mut a = bookmark_window(&t, "paper.epub", epub_fixture(true));
        a.act(Action::Jump(2));
        wait(&mut a);
        let before = a.book.as_ref().unwrap().record();
        a.act(Settings);
        click(&mut a, C::Line(Level::High));
        assert!(a.book.as_ref().unwrap().requested.is_none());
        for color in [0xfff9ed, 0, 0x191615, 0x000000] {
            click(&mut a, C::Paper(Some(color)));
            assert!(a.book.as_ref().unwrap().requested.is_none());
        }
        wait(&mut a);
        let b = a.book.as_ref().unwrap();
        assert!(b.record().same_reading(&before));
        let page = b.cache.iter().find_map(|(_, pic)| pic.as_ref()).unwrap();
        assert_eq!(&page.pixels()[0..4], &[0, 0, 0, 255]);
        assert!(
            page.pixels()
                .chunks_exact(4)
                .any(|v| v[0] > 180 && v[1] > 180 && v[2] > 180)
        );
        a.act(Action::Cancel);
        wait(&mut a);
        assert!(a.book.as_ref().unwrap().record().same_reading(&before));
        a.act(Action::Original(false));
        wait(&mut a);
        let start = a.book.as_ref().unwrap().record();
        a.act(Settings);
        for c in [
            C::Line(Level::High),
            C::Paragraph(Level::High),
            C::Margin(Level::High),
            C::Size(5),
        ] {
            click(&mut a, c);
        }
        wait(&mut a);
        let changed = a.book.as_ref().unwrap().record();
        assert_eq!(start.epub_offset, changed.epub_offset);
        assert!(changed.pages > start.pages);
        a.act(Action::Cancel);
        wait(&mut a);
        assert!(a.book.as_ref().unwrap().record().same_reading(&start));
    }

    #[test]
    fn pdf_preview_recolors_visible_paper_without_changing_the_cache() {
        let t = Temp::new();
        let mut a = bookmark_window(&t, "original.pdf", sample(1));
        let mut pixels = vec![0; (a.w * a.h * 4) as usize];
        render(&a, &mut pixels);
        let original = pixels.clone();
        let rect = a.book.as_ref().unwrap().view.rect(0);
        let corner = ((rect.y + 4) * a.w + rect.x + 4) as usize * 4;
        assert_eq!(&pixels[corner..corner + 4], &[255; 4]);
        a.act(Settings);
        click(&mut a, C::Paper(Some(0xcce8cf)));
        render(&a, &mut pixels);
        assert_eq!(&pixels[corner..corner + 4], &[0xcf, 0xe8, 0xcc, 255]);
        click(&mut a, C::OriginalPdf);
        render(&a, &mut pixels);
        assert_eq!(&pixels[corner..corner + 4], &[255; 4]);
        a.act(Action::Cancel);
        render(&a, &mut pixels);
        assert_eq!(pixels, original);
        let mut row = [
            254, 254, 254, 255, 10, 16, 22, 255, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
        ];
        crate::settings::PaperMap::new(0).recolor(&mut row);
        assert_eq!(
            &row,
            &[
                1, 1, 1, 255, 239, 239, 239, 255, 0, 0, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255
            ]
        );
    }
    #[test]
    fn recent_limit_never_forgets_progress_or_hides_search_results() {
        let t = Temp::new();
        let mut a = App::new(t.0.join("history.json"), false);
        for i in 0..120 {
            a.lib.data.recent.push(Entry {
                path: format!("book{i}.pdf").into(),
                ..Default::default()
            });
        }
        let all = a.scroll_max();
        a.act(Settings);
        click(&mut a, C::Recent(50));
        click(&mut a, C::Minutes(0));
        click(&mut a, C::Apply);
        assert_eq!(a.recent_indices().len(), 50);
        assert!(a.scroll_max() < all && a.scroll_max() > 0);
        assert_eq!(a.prefs.checkpoint_ms(), 0);
        a.set_query("book119".into());
        assert_eq!(a.recent_indices(), vec![119]);
        assert_eq!(a.lib.data.recent.len(), 120);
        a.act(Settings);
        click(&mut a, C::Reset);
        click(&mut a, C::Apply);
        assert_eq!(a.prefs.checkpoint_ms(), CHECKPOINT_MS);
        a.set_query("".into());
        assert_eq!(a.recent_indices().len(), 120);
    }

    #[test]
    fn committed_pdf_colors_are_cached_once_and_restored_on_new_tiles() {
        let t = Temp::new();
        let mut a = bookmark_window(&t, "cache.pdf", sample(12));
        let mut pixels = vec![0; (a.w * a.h * 4) as usize];
        let check = |a: &App, pixels: &mut [u8], expected: [u8; 4]| {
            let b = a.book.as_ref().unwrap();
            let top = b
                .tiles
                .iter()
                .find(|tile| tile.page == b.view.current() && tile.x == 0 && tile.y == 0)
                .unwrap();
            let bmp = b
                .cache
                .iter()
                .find(|(key, _)| key == top)
                .unwrap()
                .1
                .as_ref()
                .unwrap();
            assert_eq!(&bmp.pixels()[0..4], &expected);
            render(a, pixels);
            let rect = b.view.rect(top.page);
            let offset = ((rect.y + 5) * a.w + rect.x + 5) as usize * 4;
            assert_eq!(&pixels[offset..offset + 4], &expected);
            assert!(b.used <= CACHE);
        };
        a.act(Settings);
        click(&mut a, C::Paper(Some(0x292c30)));
        click(&mut a, C::Apply);
        wait(&mut a);
        let gray = [0x30, 0x2c, 0x29, 255];
        check(&a, &mut pixels, gray);
        a.act(Action::Jump(7));
        wait(&mut a);
        check(&a, &mut pixels, gray);
        a.act(Settings);
        click(&mut a, C::Paper(Some(0xcce8cf)));
        click(&mut a, C::Cancel);
        wait(&mut a);
        check(&a, &mut pixels, gray);
        a.act(Settings);
        click(&mut a, C::OriginalPdf);
        click(&mut a, C::Apply);
        wait(&mut a);
        check(&a, &mut pixels, [255; 4]);
    }
    #[test]
    fn closing_while_epub_reflow_is_pending_uses_the_committed_progress() {
        let t = Temp::new();
        let mut a = bookmark_window(&t, "close.epub", epub_fixture(true));
        a.act(Action::Jump(2));
        wait(&mut a);
        let before = a.book.as_ref().unwrap().record();
        a.act(Settings);
        click(&mut a, C::Size(14));
        wait(&mut a);
        assert_ne!(a.book.as_ref().unwrap().record().pages, before.pages);
        let mut cfg = Config::default();
        let mut saved = cfg.clone();
        let path = t.0.join("config.json");
        assert_eq!(a.save_on_exit(&mut cfg, &mut saved, &path), None);
        assert_eq!(Config::read(&path).epub_font.points, 15);
        assert!(History::read(&t.0.join("history.json")).unwrap().recent[0].same_reading(&before));
    }

    #[test]
    fn preferences_validate_manually_entered_numbers_and_ignore_absent_fields() {
        let partial:Config=serde_json::from_str(r#"{"dark":true,"preferences":{"paper":16777216,"minutes":255,"recent":42,"paired":true}}"#).unwrap();
        let mut a = App::new(PathBuf::new(), false);
        a.load_settings(&partial, false);
        assert!(a.dark);
        assert_eq!(
            a.prefs,
            Preferences {
                paired: true,
                ..Default::default()
            }
        );
    }
}
