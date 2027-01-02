use crate::{
    app::{Action, App, Book as Document, Filter, Panel, TITLE},
    draw::{Align::*, Layout, PaintUi},
    history::{self, Zoom},
    view::{Box2, bx},
};
use Action::*;
pub fn render(app: &App, buf: &mut [u8]) -> Layout {
    if let Some(pic) = app.picture() {
        return crate::picture::render(app, pic, buf);
    }
    let mut p = PaintUi::new(app, buf);
    let c = p.palette;
    let d = |n| app.d(n);
    let opening = app.opening.is_some() || app.panel == Panel::Password;
    let frame = bx(0, 0, app.w, app.h);
    let covered = app
        .book
        .as_ref()
        .filter(|_| !matches!(app.panel, Panel::Clear | Panel::Help))
        .map(|b| {
            b.view
                .rect(b.view.current())
                .intersect(b.view.area)
                .intersect(frame)
        })
        .unwrap_or_default();
    if covered.w > 0 && covered.h > 0 {
        // Page pixels are opaque. Clear only the area around the current paper.
        p.rect(bx(0, 0, app.w, covered.y), c.paper);
        p.rect(
            bx(0, covered.bottom(), app.w, app.h - covered.bottom()),
            c.paper,
        );
        p.rect(bx(0, covered.y, covered.x, covered.h), c.paper);
        p.rect(
            bx(
                covered.right(),
                covered.y,
                app.w - covered.right(),
                covered.h,
            ),
            c.paper,
        );
    } else {
        p.rect(
            frame,
            if app.book.is_some() || opening {
                c.paper
            } else {
                c.bg
            },
        );
    }
    if matches!(app.panel, Panel::Clear | Panel::Help) {
        modal(&mut p);
        return p.layout;
    }
    if let Some(book) = &app.book {
        reader(&mut p, book)
    } else if !opening {
        home(&mut p)
    }
    if app.panel.edit() && app.panel != Panel::Filter {
        edit(&mut p)
    }
    let status = app.status();
    let message = if app.write_error {
        "历史记录未保存，请检查程序目录的写入权限及 history.json。".to_string()
    } else if let Some(op) = &app.opening {
        format!("正在打开  {} …", history::name(&op.path))
    } else if !app.notice.is_empty() {
        app.notice.clone()
    } else if app.book.as_ref().is_some_and(|b| b.finding) {
        "正在查找…".into()
    } else {
        String::new()
    };
    if status > 0 || !message.is_empty() {
        let h = status.max(d(29));
        let y = app.h - h;
        let band = bx(0, y, app.w, h);
        p.layout.clear_band(band);
        p.rect(band, c.surface);
        p.rect(bx(0, y, app.w, 1), c.line);
        let hint = crate::tooltip::hint(app, app.hover).map(|h| h.status());
        let r = bx(d(16), y, app.w - d(32), h);
        if !message.is_empty() {
            p.text(
                r,
                message.as_str(),
                12,
                false,
                if matches!(
                    message.as_str(),
                    crate::app::COPIED
                        | crate::bookmarks::ADDED
                        | crate::bookmarks::REMOVED
                        | crate::bookmarks::RENAMED
                ) {
                    c.accent
                } else if app.write_error || !app.notice.is_empty() {
                    c.warn
                } else {
                    c.sub
                },
                Left,
            )
        } else if let Some(b) = &app.book {
            let v = &b.view;
            let label = if let Some(hint) = hint {
                hint
            } else if let Some(s) = &b.selection {
                s.hint(v.current()).to_string()
            } else if b.epub.is_some() {
                format!(
                    "{}{}   ·   {}   {} pt",
                    if b.layout.original_epub() {
                        "原书排版"
                    } else {
                        "EPUB"
                    },
                    if v.layout.paired {
                        " 双栏"
                    } else if b.layout.paired {
                        " 临时单栏"
                    } else {
                        ""
                    },
                    if b.layout.original_epub() {
                        "基准字号"
                    } else {
                        &app.epub_font.family
                    },
                    app.epub_font.points
                )
            } else {
                format!(
                    "{}   ·   第 {} / {} 页",
                    match v.zoom {
                        Zoom::Width => "适合宽度",
                        Zoom::Page => "适合整页",
                        _ => "自定义缩放",
                    },
                    v.page_label(),
                    v.pages.len()
                )
            };
            p.text(
                bx(r.x, y, (app.w / 2).min(d(340)), h),
                label,
                12,
                false,
                c.sub,
                Left,
            );
            let tw = d(196).min(app.w / 3);
            let x = app.w - tw - d(75);
            let f = v.progress();
            p.rounded(bx(x, y + h / 2 - d(2), tw, d(4)), 2, c.line);
            p.rounded(
                bx(x, y + h / 2 - d(2), (tw as f64 * f / 100.) as i32, d(4)),
                2,
                c.accent,
            );
            p.zone(bx(x, y, tw, h), Progress);
            p.text(
                bx(app.w - d(74), y, d(58), h),
                percent(f),
                12,
                true,
                c.accent,
                Right,
            );
        } else {
            p.text(
                r,
                hint.as_deref()
                    .unwrap_or("Ctrl + O  打开文件       Ctrl + /  快捷键帮助"),
                12,
                false,
                c.sub,
                Left,
            );
        }
    }
    if let Some(session) = &app.settings {
        crate::settings_ui::render(&mut p, session);
    }
    p.layout
}
fn percent(f: f64) -> String {
    if f >= 100. {
        "100%".into()
    } else {
        format!("{:.1}%", f.clamp(0., 99.9))
    }
}
fn time_label(t: u64) -> String {
    let secs = history::now().saturating_sub(t);
    if secs < 60 {
        "刚刚".into()
    } else if secs < 3600 {
        format!("{} 分钟前", secs / 60)
    } else if secs < 86400 {
        format!("{} 小时前", secs / 3600)
    } else {
        format!("{} 天前", secs / 86400)
    }
}
fn home(p: &mut PaintUi) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    let w = a.w;
    let top = a.area().y;
    let h = a.h - a.status() - top;
    let recent = a.recent_indices();
    if recent.is_empty() && a.show_filters() {
        let y = top + h / 2;
        p.text(
            bx(0, y - d(50), w, d(35)),
            if a.lib.data.recent.is_empty() {
                "还没有阅读记录"
            } else {
                "没有匹配的记录"
            },
            18,
            true,
            c.fg,
            Center,
        );
        p.solid(
            bx(w / 2 - d(57), y + d(6), d(114), d(36)),
            ResetFilter,
            "重置筛选",
        );
    } else if recent.is_empty() {
        let cx = w / 2;
        let cy = top + h / 2;
        let art = (h - d(150)).clamp(d(55), d(155));
        let y = cy - (art + d(136)) / 2;
        p.landscape(bx(cx - art / 2 + d(4), y, art, art));
        p.text(
            bx(0, y + art + d(12), w, d(38)),
            "打开 PDF 或 EPUB 开始阅读",
            24,
            true,
            c.fg,
            Center,
        );
        p.text(
            bx(0, y + art + d(51), w, d(26)),
            "将文件拖到这里，阅读进度会自动保存",
            14,
            false,
            c.sub,
            Center,
        );
        p.solid(
            bx(cx - d(72), y + art + d(95), d(144), d(42)),
            Open,
            "选择文件",
        );
    } else {
        let width = d(834).min(w - d(64));
        let x = (w - width) / 2;
        let metrics = a.history_metrics();
        let viewport = bx(0, top, w, h);
        let origin = top - a.home_y;
        let y = origin + metrics.card_top;
        let r = bx(x, y, width, metrics.card_height);
        let first = recent[0];
        let e = &a.lib.data.recent[first];
        let prog = e.progress.clamp(0., 100.);
        if r.bottom() > top {
            p.rounded(
                r,
                12,
                if a.hover == Book(first) {
                    c.soft
                } else {
                    c.hero
                },
            );
            p.zone(r.intersect(viewport), Book(first));
            let narrow = width < d(590);
            let art = if narrow { d(62) } else { d(82) };
            p.landscape(bx(x + d(12), r.y + (r.h - art) / 2, art, art));
            let sx = x + art + d(24);
            let tw = width - art - if narrow { d(66) } else { d(178) };
            p.text(
                bx(sx, y + d(9), tw, d(20)),
                if a.filtering() {
                    "最近阅读"
                } else {
                    "上次阅读"
                },
                12,
                true,
                c.accent,
                Left,
            );
            p.text(
                bx(sx, y + d(29), tw, d(26)),
                history::name(&e.path),
                if narrow { 16 } else { 18 },
                true,
                c.fg,
                Left,
            );
            let track = bx(sx, y + d(62), tw.min(d(420)), d(4));
            p.rounded(track, 3, if a.dark { 0x405579 } else { 0xc9d9f5 });
            p.rounded(
                bx(
                    track.x,
                    track.y,
                    (track.w as f64 * prog / 100.) as i32,
                    track.h,
                ),
                3,
                c.accent,
            );
            p.text(
                bx(sx, y + d(73), tw, d(22)),
                format!(
                    "第 {} / {} 页     ·     {}     ·     {}",
                    e.position.page,
                    e.pages,
                    percent(prog),
                    time_label(e.updated)
                ),
                12,
                false,
                c.sub,
                Left,
            );
            if !narrow {
                let b = bx(r.right() - d(130), y + (r.h - d(32)) / 2, d(104), d(32));
                p.rounded(b, 7, crate::draw::PRIMARY);
                p.text(
                    bx(b.x + d(6), b.y, d(64), b.h),
                    "继续阅读",
                    13,
                    true,
                    0xffffff,
                    Center,
                );
                p.icon(bx(b.right() - d(32), b.y, d(22), b.h), Submit, 0xffffff, 16);
            }
            let close = bx(r.right() - d(30), r.y + d(3), d(26), d(26));
            p.icon(
                close,
                Cancel,
                if a.hover == Remove(first) {
                    c.warn
                } else {
                    c.sub
                },
                17,
            );
            p.zone(close.intersect(viewport), Remove(first));
        }
        let header = origin + metrics.heading_top;
        p.text(
            bx(x + d(1), header, width - d(120), d(32)),
            if !a.filtering() && recent.len() < a.lib.data.recent.len() {
                format!(
                    "阅读历史   最近 {} 条，共 {} 条",
                    recent.len(),
                    a.lib.data.recent.len()
                )
            } else {
                format!("阅读历史   {}", recent.len())
            },
            15,
            true,
            c.fg,
            Left,
        );
        let clear = bx(x + width - d(90), header, d(88), d(32));
        p.text(
            clear,
            if a.filtering() {
                "重置筛选"
            } else {
                "清空记录"
            },
            13,
            false,
            if a.hover == Clear { c.warn } else { c.sub },
            Right,
        );
        p.zone(
            clear.intersect(viewport),
            if a.filtering() { ResetFilter } else { Clear },
        );
        if recent.len() == 1 {
            p.rect(bx(x, header + d(34), width, 1), c.line);
            p.text(
                bx(x, header + d(39), width, d(28)),
                "最近打开的文档显示在上方。",
                13,
                false,
                c.sub,
                Left,
            );
        }
        for (rank, &i) in recent.iter().enumerate().skip(1) {
            let e = &a.lib.data.recent[i];
            let yy = origin + metrics.list_top + (rank as i32 - 1) * metrics.stride;
            if yy + metrics.row_height <= top {
                continue;
            }
            if yy >= top + h {
                break;
            }
            let r = bx(x, yy, width, metrics.row_height);
            let hot = a.hover == Book(i) || a.hover == Remove(i);
            p.rounded(r, 8, if hot { c.hover } else { c.surface });
            p.zone(r.intersect(viewport), Book(i));
            let ir = bx(x + d(13), yy + (r.h - d(32)) / 2, d(26), d(32));
            p.vector("M14 3 H62 L87 27 V95 H14 Z", ir, 100., c.soft, 0.);
            p.vector(
                "M62 3 V27 H87 M32 49 H68 M32 63 H59",
                ir,
                100.,
                c.accent,
                5.,
            );
            let time = width > d(670);
            let px = x + width - if time { d(285) } else { d(174) };
            let tx = x + d(50);
            let tw = px - tx - d(18);
            p.text(
                bx(tx, yy + d(4), tw, d(23)),
                history::name(&e.path),
                14,
                true,
                c.fg,
                Left,
            );
            p.text(
                bx(tx, yy + d(27), tw, d(20)),
                e.path.parent().map(history::display).unwrap_or_default(),
                12,
                false,
                c.sub,
                Left,
            );
            p.text(
                bx(px, yy + d(6), d(81), d(22)),
                format!("{} / {}", e.position.page, e.pages),
                12,
                false,
                c.sub,
                Left,
            );
            p.text(
                bx(px + d(83), yy + d(6), d(43), d(22)),
                percent(e.progress),
                12,
                true,
                c.accent,
                Right,
            );
            p.rounded(bx(px, yy + d(34), d(126), d(4)), 2, c.line);
            p.rounded(
                bx(
                    px,
                    yy + d(34),
                    (d(126) as f64 * e.progress.clamp(0., 100.) / 100.) as i32,
                    d(4),
                ),
                2,
                c.accent,
            );
            if time {
                p.text(
                    bx(px + d(135), yy, d(90), r.h),
                    time_label(e.updated),
                    12,
                    false,
                    c.sub,
                    Right,
                )
            }
            let rm = bx(r.right() - d(37), yy + (r.h - d(28)) / 2, d(28), d(28));
            p.icon(
                rm,
                Cancel,
                if a.hover == Remove(i) { c.warn } else { c.sub },
                16,
            );
            p.zone(rm.intersect(viewport), Remove(i));
        }
        if a.scroll_max() > 0 {
            rail(
                p,
                bx(w - d(11), top, d(11), h),
                a.home_y as i64,
                a.scroll_max() as i64,
                HomeTrack,
            )
        }
    }
    let hh = a.home_header();
    p.layout.clear_band(bx(0, 0, w, top));
    p.rect(bx(0, 0, w, hh), c.surface);
    p.rect(bx(0, hh - 1, w, 1), c.line);
    p.logo(bx(d(16), (hh - d(26)) / 2, d(26), d(26)));
    p.text(bx(d(51), 0, w - d(280), hh), TITLE, 16, true, c.fg, Left);
    let button = d(28);
    let by = (hh - button) / 2;
    p.button(bx(w - d(108), by, button, button), Theme, false);
    p.button(bx(w - d(76), by, button, button), Settings, false);
    p.button(bx(w - d(44), by, button, button), Help, false);
    if a.show_filters() {
        filters(p);
        p.solid(bx(w - d(220), by, d(100), button), Open, "打开文件")
    }
}
fn query_rect(a: &App) -> Box2 {
    let d = |n| a.d(n);
    let width = d(834).min(a.w - d(64));
    let right = (a.w + width) / 2;
    let field = (width - d(218)).min(d(332));
    bx(right - field, a.home_header() + d(6), field, d(30))
}
fn filters(p: &mut PaintUi) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    p.rect(bx(0, a.home_header(), a.w, a.bar() - a.home_header()), c.bg);
    let x = (a.w - d(834).min(a.w - d(64))) / 2;
    let field = query_rect(a);
    let group = bx(x, field.y, d(200), field.h);
    p.rounded(group, 9, c.line);
    p.rounded(group.grow(-1), 8, c.surface);
    for (i, (kind, title)) in [
        (Filter::All, "全部"),
        (Filter::Pdf, "PDF"),
        (Filter::Epub, "EPUB"),
    ]
    .into_iter()
    .enumerate()
    {
        let tile = bx(
            x + d(1 + i as i32 * 66),
            field.y + d(2),
            d(66),
            field.h - d(4),
        );
        let selected = a.filter == kind;
        if selected || a.hover == Format(kind) {
            p.rounded(tile, 7, if selected { c.soft } else { c.hover });
        }
        p.text(
            tile,
            title,
            13,
            selected,
            if selected { c.accent } else { c.sub },
            Center,
        );
        p.zone(tile, Format(kind));
    }
    let editing = a.panel == Panel::Filter;
    p.rounded(
        field,
        9,
        if editing || a.hover == Find {
            c.accent
        } else {
            c.line
        },
    );
    p.rounded(
        field.grow(-1),
        8,
        if editing { 0xffffff } else { c.surface },
    );
    p.icon(
        bx(field.x + d(3), field.y, d(31), field.h),
        Find,
        if editing { 0x536784 } else { c.sub },
        17,
    );
    p.zone(field, Find);
    let input = query_input(a);
    if editing {
        p.layout.edit = input;
    } else if a.query.is_empty() {
        p.text(input, "搜索文件名或路径", 13, false, c.sub, Left);
        if field.w > d(210) {
            p.text(
                bx(field.right() - d(72), field.y, d(58), field.h),
                "Ctrl + F",
                12,
                false,
                c.sub,
                Right,
            );
        }
    } else {
        p.text(input, a.query.clone(), 13, false, c.fg, Left);
    }
    if !a.query.is_empty() || editing {
        let clear = bx(field.right() - d(33), field.y, d(31), field.h);
        p.icon(clear, Cancel, if editing { 0x536784 } else { c.sub }, 16);
        p.zone(clear, ClearQuery);
    }
}
fn rail(p: &mut PaintUi, r: Box2, value: i64, max: i64, act: Action) {
    if max <= 0 || r.h < 10 {
        return;
    }
    let h =
        ((r.h as f64 * r.h as f64 / (max as f64 + r.h as f64)) as i32).clamp(p.d(32).min(r.h), r.h);
    let y = r.y + ((r.h - h) as f64 * (value as f64 / max as f64)).round() as i32;
    let on = p.a.hover == act || (act == Track && p.a.hover == Thumb);
    let w = p.d(if on { 8 } else { 5 });
    p.rounded(
        bx(r.x + (r.w - w) / 2, y, w, h),
        5,
        if on { p.palette.sub } else { p.palette.rail },
    );
    p.zone(r, act);
    if act == Track {
        p.zone(bx(r.x, y, r.w, h), Thumb)
    }
}
fn preview(p: &mut PaintUi, b: &Document, i: usize, r: Box2, area: Box2) {
    let candidates = b.cache.iter().filter_map(|(t, img)| {
        if t.page != i
            || t.rot != b.view.rot
            || (b.requested.is_none() && (t.pw, t.ph) == (r.w, r.h))
        {
            return Option::None;
        }
        Some(((t.pw, t.ph), t.projected(r), img.as_ref()?))
    });
    // A partly rendered intermediate scale must not displace a more complete one.
    let mut levels = Vec::<((i32, i32), i64)>::new();
    for (level, dest, _) in candidates.clone() {
        let clip = dest.intersect(area);
        let coverage = i64::from(clip.w) * i64::from(clip.h);
        if coverage == 0 {
            continue;
        }
        if let Some((_, total)) = levels.iter_mut().find(|(size, _)| *size == level) {
            *total += coverage;
        } else {
            levels.push((level, coverage));
        }
    }
    let best = levels.into_iter().rev().max_by_key(|&(_, n)| n);
    let visible = r.intersect(area);
    if best.is_none_or(|(_, n)| n < i64::from(visible.w) * i64::from(visible.h)) {
        p.rect(
            visible,
            if let Some(paper) = b.paper {
                paper
            } else if b.epub.is_some() && p.a.dark {
                0x202427
            } else {
                0xffffff
            },
        );
    }
    let Some((best, _)) = best else {
        return;
    };
    for (level, dest, img) in candidates {
        if level == best {
            p.preview(dest, area, img);
        }
    }
}
fn pages(p: &mut PaintUi, b: &Document) {
    let v = &b.view;
    let a = v.area;
    p.zone(a, Canvas);
    for i in v.visible() {
        let r = v.rect(i);
        if let Some(map) = &b.epub
            && b.requested.is_none()
            && b.selection.is_none()
            && p.a.panel == Panel::None
        {
            for (key, rect) in map.illustrations(i, r) {
                let visible = rect.intersect(a);
                if visible.w > 0 && visible.h > 0 {
                    p.zone(visible, Illustration(key));
                }
            }
        }
        p.shadow(r, a, 2, 8);
        p.shadow(r, a, 1, 19);
        let missing = b.requested.is_some()
            || b.tiles
                .iter()
                .filter(|k| k.page == i)
                .any(|k| !b.cache.iter().any(|(key, img)| key == k && img.is_some()));
        if missing {
            preview(p, b, i, r, a);
        }
    }
    for k in &b.tiles {
        if b.requested.is_some() && k.pw == k.w && k.ph == k.h {
            continue;
        }
        let r = v.rect(k.page);
        let dest = bx(r.x + k.x, r.y + k.y, k.w, k.h);
        let clip = dest.intersect(a);
        if clip.w <= 0 || clip.h <= 0 {
            continue;
        }
        if let Some((_, cached)) = b.cache.iter().find(|e| e.0 == *k) {
            if let Some(img) = cached {
                let src = img.pixels();
                let buf = p.pix.data_mut();
                let len = clip.w as usize * 4;
                let mut si = ((clip.y - dest.y) * k.w + clip.x - dest.x) as usize * 4;
                let mut di = (clip.y * p.a.w + clip.x) as usize * 4;
                for _ in 0..clip.h {
                    buf[di..di + len].copy_from_slice(&src[si..si + len]);
                    si += k.w as usize * 4;
                    di += p.a.w as usize * 4;
                }
            } else {
                p.text(clip, "此区域无法渲染", 14, false, 0xa3483e, Center)
            }
        }
    }
    // The original cached pixels let the user try several backgrounds
    // instantly. Committed colors are already applied to the cached tiles.
    if p.a.settings.is_some()
        && b.epub.is_none()
        && b.paper.is_none()
        && let Some(rgb) = p.a.prefs.background(false)
    {
        let table = crate::settings::PaperMap::new(rgb);
        let stride = p.a.w as usize * 4;
        let buf = p.pix.data_mut();
        for i in v.visible() {
            let clip = v.rect(i).intersect(a).intersect(bx(0, 0, p.a.w, p.a.h));
            if clip.w <= 0 {
                continue;
            }
            for y in clip.y..clip.bottom() {
                let start = y as usize * stride + clip.x as usize * 4;
                table.recolor(&mut buf[start..start + clip.w as usize * 4]);
            }
        }
    }
    for r in b.hit_rects() {
        p.wash(r.grow(1).intersect(a), 0xffbc22, 118)
    }
    if let Some(s) = &b.selection {
        for r in s.rects(v) {
            p.wash(r, 0x449af6, 100);
        }
    }
    if !p.a.controls_hidden {
        rail(
            p,
            bx(a.right() - p.d(13), a.y, p.d(13), a.h),
            v.y,
            v.max_y,
            Track,
        );
    }
    if p.a.side() > 0 {
        sidebar(p, b);
    }
}
fn sidebar(p: &mut PaintUi, b: &Document) {
    let app = p.a;
    let v = &b.view;
    let a = v.area;
    let d = |n| app.d(n);
    let c = p.palette;
    let sw = app.side();
    p.rect(bx(0, a.y, sw, a.h), c.surface);
    p.rect(bx(sw - 1, a.y, 1, a.h), c.line);
    let header = d(46);
    let tab = d(68).min((sw - d(48)) / 2);
    for (i, label) in [if b.toc.is_empty() { "页面" } else { "目录" }, "书签"]
        .iter()
        .enumerate()
    {
        let selected = app.show_marks == (i == 1);
        let rect = bx(d(7) + i as i32 * tab, a.y + d(6), tab, d(33));
        let action = SidebarTab(i == 1);
        if app.hover == action {
            p.rounded(rect.grow(-1), 6, c.hover);
        }
        p.text(
            rect,
            *label,
            14,
            selected,
            if selected { c.accent } else { c.sub },
            Center,
        );
        if selected {
            p.rounded(
                bx(rect.x + (rect.w - d(26)) / 2, rect.bottom(), d(26), d(3)),
                2,
                c.accent,
            );
        }
        p.zone(rect, action);
    }
    let x = bx(sw - d(40), a.y + d(9), d(28), d(28));
    if app.hover == Sidebar {
        p.rounded(x, 6, c.hover);
    }
    p.icon(x, Cancel, c.sub, 16);
    p.zone(x, Sidebar);
    p.rect(bx(0, a.y + header - 1, sw - 1, 1), c.line);
    let top = if app.show_marks { d(88) } else { header };
    let side = bx(0, a.y + top, sw - 1, (a.h - top).max(0));
    if app.show_marks {
        bookmarks(p, b, side);
    } else {
        let h = d(36);
        let index = b.current_chapter();
        let total = if b.toc.is_empty() {
            v.pages.len()
        } else {
            b.toc.len()
        };
        for i in (p.a.toc_y / h) as usize..total {
            let y = side.y + i as i32 * h - p.a.toc_y;
            if y >= a.bottom() {
                break;
            }
            let row = bx(d(7), y, sw - d(17), h).intersect(side);
            let (level, page, name) = if let Some(mark) = b.toc.get(i) {
                (mark.level.min(4) as i32, mark.page, mark.title.clone())
            } else {
                (0, i, format!("第 {} 页", i + 1))
            };
            let hit = index == Some(i);
            if hit || p.a.hover == Select(i) {
                p.rounded(row.grow(-1), 6, if hit { c.soft } else { c.hover })
            }
            p.zone(row, Select(i));
            if row.h < d(21) {
                continue;
            }
            let x = d(16 + level * 11);
            p.text(
                bx(x, row.y, sw - x - d(54), row.h),
                name,
                13,
                hit,
                if hit { c.accent } else { c.fg },
                Left,
            );
            if !b.toc.is_empty() {
                p.text(
                    bx(sw - d(56), row.y, d(36), row.h),
                    (page + 1).to_string(),
                    12,
                    false,
                    c.sub,
                    Right,
                )
            }
        }
    }
    rail(
        p,
        bx(sw - d(10), side.y, d(10), side.h),
        app.toc_y as i64,
        app.toc_max() as i64,
        TocTrack,
    );
}

fn bookmarks(p: &mut PaintUi, b: &Document, side: Box2) {
    let app = p.a;
    let d = |n| app.d(n);
    let c = p.palette;
    let current = b.marks.at(b.location());
    let toggle = bx(d(10), side.y - d(35), side.w - d(20), d(29));
    let editing = matches!(app.panel, Panel::Rename(_));
    p.rounded(
        toggle,
        6,
        if app.hover == ToggleBookmark {
            c.hover
        } else {
            c.soft
        },
    );
    let offset = if side.w >= d(213) { d(14) } else { d(6) };
    let icon = bx(toggle.x + offset, toggle.y, d(20), toggle.h);
    p.icon(
        icon,
        if current.is_some() { Minus } else { Plus },
        c.accent,
        15,
    );
    p.text(
        bx(
            icon.right() + d(3),
            toggle.y,
            toggle.w - d(48) - offset,
            toggle.h,
        ),
        if current.is_some() {
            "移除当前书签"
        } else {
            "添加当前位置"
        },
        12,
        true,
        c.accent,
        Left,
    );
    p.text(
        bx(toggle.right() - offset - d(17), toggle.y, d(17), toggle.h),
        "B",
        12,
        true,
        c.accent,
        Center,
    );
    if !editing {
        p.zone(toggle, ToggleBookmark);
    }
    if b.marks.items.is_empty() {
        let y = side.y + (side.h / 3).min(d(120));
        let icon = bx((side.w - d(30)) / 2, y, d(30), d(30));
        p.icon(icon, ToggleBookmark, c.sub, 24);
        p.text(
            bx(0, icon.bottom() + d(6), side.w, d(24)),
            "还没有书签",
            14,
            true,
            c.fg,
            Center,
        );
        p.text(
            bx(0, icon.bottom() + d(32), side.w, d(20)),
            "按 B 保存当前位置",
            12,
            false,
            c.sub,
            Center,
        );
        return;
    }
    let stride = d(52);
    for (i, mark) in b
        .marks
        .items
        .iter()
        .enumerate()
        .skip((app.toc_y / stride) as usize)
    {
        let y = side.y + i as i32 * stride - app.toc_y;
        if y >= side.bottom() {
            break;
        }
        let row = bx(d(7), y, side.w - d(17), stride - d(2)).intersect(side);
        let open = OpenBookmark(mark.id);
        let active = current == Some(i);
        let hover = [open, RenameBookmark(mark.id), DeleteBookmark(mark.id)].contains(&app.hover);
        if active || hover || app.panel == Panel::Rename(mark.id) {
            p.rounded(row, 6, if active { c.soft } else { c.hover });
        }
        if !editing {
            p.zone(row, open);
        }
        let fg = if active { c.accent } else { c.fg };
        let x = row.x + d(28);
        if y >= side.y && y + d(24) <= side.bottom() {
            p.icon(
                bx(row.x + d(6), y + d(4), d(20), d(20)),
                ToggleBookmark,
                if active { c.accent } else { c.sub },
                15,
            );
            p.text(
                bx(x, y + d(3), row.right() - x - d(8), d(21)),
                &mark.title,
                13,
                active,
                fg,
                Left,
            );
        }
        if y + d(23) >= side.y && y + d(49) <= side.bottom() {
            let page = b.mark_page(mark).map_or_else(
                || "页码无效".into(),
                |i| {
                    if let crate::bookmarks::Location::Pdf(pos) = mark.location
                        && pos.in_page > 0.001
                        && side.w >= d(215)
                    {
                        format!("第 {} 页  ·  {:.0}%", i + 1, pos.in_page.min(1.) * 100.)
                    } else {
                        format!("第 {} 页", i + 1)
                    }
                },
            );
            p.text(
                bx(x, y + d(24), row.right() - x - d(59), d(21)),
                page,
                12,
                false,
                c.sub,
                Left,
            );
            for (n, action) in [RenameBookmark(mark.id), DeleteBookmark(mark.id)]
                .into_iter()
                .enumerate()
            {
                let r = bx(
                    row.right() - d(54) + n as i32 * d(25),
                    y + d(23),
                    d(24),
                    d(24),
                );
                let on = app.hover == action;
                if on {
                    p.rounded(r, 5, c.surface);
                }
                let color = if on && n == 1 {
                    c.warn
                } else if on {
                    c.accent
                } else {
                    c.sub
                };
                p.icon(r, action, color, 15);
                if !editing {
                    p.zone(r, action);
                }
            }
        }
    }
}
fn reader(p: &mut PaintUi, b: &Document) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    let w = a.w;
    let h = a.bar();
    let v = &b.view;
    pages(p, b);
    if a.controls_hidden || a.inline_editor() {
        return;
    }
    p.rect(bx(0, 0, w, h), c.surface);
    p.rect(bx(0, h - 1, w, 1), c.line);
    let compact = w < d(720);
    let small = w < d(620);
    let field = d(if compact {
        84
    } else if v.layout.paired {
        110
    } else {
        94
    });
    let epub = b.epub.is_some();
    let zoom = d(if epub {
        if compact { 68 } else { 82 }
    } else {
        54
    });
    let pad = d(if compact { 4 } else { 9 });
    let leading = [History, Open, Sidebar, PageLayout];
    let trailing = [Full, Settings, Help, Theme, Find, TextMode, Rotate]
        .into_iter()
        .filter(|&act| match act {
            Rotate => !epub && !small,
            Theme => !small,
            Help => !compact,
            _ => true,
        });
    let center_buttons = if epub { 4 } else { 6 };
    let buttons = (leading.len() + trailing.clone().count()) as i32 + center_buttons;
    let margin = d(8);
    let step =
        d(if small { 26 } else { 28 }).min((w - field - zoom - 2 * pad - 2 * margin) / buttons);
    let sy = (h - step) / 2;
    let mut left = margin;
    let mut right = w - margin;
    for act in leading {
        p.button(
            bx(left, sy, step, step),
            act,
            act == Sidebar && a.sidebar
                || act == PageLayout && (b.layout.paired || a.panel == Panel::Layout),
        );
        left += step;
    }
    for act in trailing {
        right -= step;
        p.button(
            bx(right, sy, step, step),
            act,
            (act == Find && a.panel == Panel::Search) || (act == TextMode && b.selection.is_some()),
        )
    }
    let span = center_buttons * step + field + zoom + 2 * pad;
    let mut x = ((w - span) / 2).min(right - span).max(left);
    p.button(bx(x, sy, step, step), Prev, false);
    x += step;
    let page = bx(x, sy, field, step);
    p.rounded(
        page.grow(-d(1)),
        6,
        if a.hover == Go { c.hover } else { c.bg },
    );
    p.zone(page, Go);
    p.text(
        page,
        if v.layout.paired {
            let label = format!("{} / {}", v.page_label(), v.pages.len());
            if label.chars().count() > if compact { 12 } else { 16 } {
                v.page_label()
            } else {
                label
            }
        } else {
            format!("{}  /  {}", v.current() + 1, v.pages.len())
        },
        12,
        true,
        c.fg,
        Center,
    );
    x += field;
    p.button(bx(x, sy, step, step), Next, false);
    x += step + pad;
    p.rect(bx(x, h / 2 - d(7), 1, d(14)), c.line);
    x += pad;
    p.button(bx(x, sy, step, step), Minus, false);
    x += step;
    let z = bx(x, sy, zoom, step);
    if epub {
        p.rounded(
            z.grow(-d(1)),
            6,
            if a.hover == Font { c.soft } else { c.bg },
        );
        p.text(
            z,
            format!("Aa   {} pt", a.epub_font.points),
            12,
            true,
            c.accent,
            Center,
        );
        p.zone(z, Font);
        p.button(bx(x + zoom, sy, step, step), Plus, false);
        return;
    }
    p.text(
        z,
        format!("{:.0}%", v.percent()),
        12,
        true,
        if a.hover == Actual { c.accent } else { c.fg },
        Center,
    );
    p.zone(z, Actual);
    x += zoom;
    p.button(bx(x, sy, step, step), Plus, false);
    x += step;
    p.button(bx(x, sy, step, step), FitWidth, v.zoom == Zoom::Width);
    x += step;
    p.button(bx(x, sy, step, step), FitPage, v.zoom == Zoom::Page);
}
fn query_input(a: &App) -> Box2 {
    let d = |n| a.d(n);
    let r = query_rect(a);
    bx(r.x + d(36), r.y + (r.h - d(22)) / 2, r.w - d(69), d(22))
}
fn editor_top(a: &App) -> i32 {
    if a.inline_editor() { 0 } else { a.bar() }
}
fn editor_field(a: &App) -> Box2 {
    let d = |n| a.d(n);
    let tw = if a.panel == Panel::Page {
        d(98)
    } else {
        d(312).min(a.w - d(216))
    };
    let width = d(68) + tw + d(102);
    let height = d(28);
    bx(
        (a.w - width) / 2 + d(68),
        editor_top(a) + (a.toolbar_height() - height) / 2,
        tw,
        height,
    )
}
pub fn edit_box(a: &App) -> Box2 {
    if a.panel == Panel::Filter {
        return query_input(a);
    }
    let field = editor_field(a);
    bx(
        field.x + a.d(7),
        field.y + (field.h - a.d(22)) / 2,
        field.w - 2 * a.d(7),
        a.d(22),
    )
}
fn edit(p: &mut PaintUi) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    let y = editor_top(a);
    let h = a.toolbar_height();
    p.rect(bx(0, y, a.w, h), c.surface);
    p.rect(bx(0, y + h - 1, a.w, 1), c.line);
    let field = editor_field(a);
    p.text(
        bx(field.x - d(68), y, d(64), h),
        match a.panel {
            Panel::Password => "文档密码",
            Panel::Search => "查找文字",
            Panel::Rename(_) => "书签名称",
            _ => "跳转页码",
        },
        13,
        true,
        c.fg,
        Left,
    );
    p.rounded(field, 6, c.accent);
    p.rounded(field.grow(-1), 5, 0xffffff);
    p.layout.edit = edit_box(a);
    let x = field.right() + d(6);
    let side = field.h;
    if a.panel == Panel::Search {
        p.button(bx(x, field.y, side, side), Backward, false);
        p.button(bx(x + d(32), field.y, side, side), Submit, false);
    } else {
        p.solid(
            bx(x, field.y, d(60), side),
            Submit,
            if a.panel == Panel::Page {
                "跳转"
            } else if matches!(a.panel, Panel::Rename(_)) {
                "保存"
            } else {
                "打开"
            },
        )
    }
    p.button(bx(x + d(66), field.y, side, side), Cancel, false)
}
const SHORTCUTS: &[(&str, &str)] = &[
    ("打开文件 / 返回历史", "Ctrl + O / Ctrl + H"),
    ("目录与书签 / 跳页", "Ctrl + B / Ctrl + G"),
    ("查找文字", "Ctrl + F"),
    ("下一个 / 上一个结果", "F3 / Shift + F3"),
    ("切换文本选择 / 复制选区", "V / Ctrl + C"),
    ("滚动 / 拖动纸面", "滚轮 / 按住鼠标左键"),
    ("上一页 / 下一页", "← / →"),
    ("向上 / 向下翻屏", "Page Up / Page Down"),
    ("以鼠标为中心缩放", "Ctrl + 滚轮"),
    ("适合整页", "Ctrl + 0"),
    ("实际大小（100%）", "Ctrl + 1"),
    ("适合宽度", "Ctrl + 2"),
    ("旋转 / 切换主题", "R / Ctrl + D"),
    ("隐藏或显示阅读控件", "Tab"),
    ("进入或退出全屏", "F11 或 Alt + Enter"),
    ("打开或关闭快捷键帮助", "Ctrl + /"),
    ("切换布局 / 布局菜单", "L / Ctrl + L"),
    ("添加或移除当前位置的书签", "B"),
    ("返回 / 前进", "Alt + ← / Alt + →"),
    ("打开设置", "Ctrl + ,"),
    ("关闭面板或退出全屏", "Esc"),
];

fn modal(p: &mut PaintUi) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    let cx = a.w / 2;
    let cy = a.h / 2;
    let clear = a.panel == Panel::Clear;
    let compact = !clear && a.h < d(416);
    let header = d(if compact { 34 } else { 58 });
    let footer = d(if compact { 4 } else { 14 });
    let count = SHORTCUTS.len() as i32;
    let w = d(if clear { 400 } else { 492 }).min(a.w - d(24));
    let h = if clear {
        d(190).min(a.h - d(20))
    } else {
        (header + d(27 * count) + footer).min(a.h - d(if compact { 8 } else { 20 }))
    };
    let r = bx(cx - w / 2, cy - h / 2, w, h);
    let x = r.x + d(24);
    p.rounded(r.grow(1), 16, c.line);
    p.rounded(r, 16, c.surface);
    p.text(
        bx(x, r.y, w - d(84), header),
        if clear {
            "清空阅读历史？"
        } else {
            "快捷键"
        },
        19,
        true,
        c.fg,
        Left,
    );
    p.button(
        bx(r.right() - d(48), r.y + (header - d(32)) / 2, d(32), d(32)),
        Cancel,
        false,
    );
    if clear {
        p.text(
            bx(x, r.y + d(59), w - d(48), d(26)),
            "将移除全部阅读记录及已保存的进度。",
            14,
            false,
            c.fg,
            Left,
        );
        p.text(
            bx(x, r.y + d(85), w - d(48), d(26)),
            "书签和原始文件会保留。",
            14,
            false,
            c.sub,
            Left,
        );
        let rr = bx(r.right() - d(122), r.bottom() - d(60), d(98), d(36));
        p.solid(rr, Confirm, "清空记录");
        let cancel = bx(rr.x - d(94), rr.y, d(80), rr.h);
        p.rounded(cancel, 8, if a.hover == Cancel { c.hover } else { c.bg });
        p.text(cancel, "取消", 14, false, c.fg, Center);
        p.zone(cancel, Cancel)
    } else {
        let space = h - header - footer;
        let font = (10..=13)
            .rev()
            .find(|&size| space / count >= d(size) + d(4))
            .unwrap_or(10);
        let right = r.right() - d(24);
        let keys = cx + d(6);
        // Round the row boundaries independently to avoid accumulating
        // fractional DPI rounding errors down the list.
        let top = |i: i32| r.y + header + space * i / count;
        for (i, &(label, key)) in SHORTCUTS.iter().enumerate() {
            let (label, key) = match (a.is_epub(), i) {
                (_, 6) if a.book.as_ref().is_some_and(|b| b.view.rtl()) => {
                    ("上一组 / 下一组", "→ / ←")
                }
                (_, 6) if a.book.as_ref().is_some_and(|b| b.view.layout.paired) => {
                    ("上一组 / 下一组", "← / →")
                }
                (true, 5) => ("滚轮翻页 / 拖动纸面", "滚轮 / 按住鼠标左键"),
                (true, 8) => ("选择阅读字体与字号", "F"),
                (true, 9) => ("调节字号", "Ctrl + 滚轮"),
                (true, 10) => ("恢复默认字号", "Ctrl + 1"),
                (true, 11) => ("增大 / 减小字号", "Ctrl + 加号 / 减号"),
                (true, 12) => ("切换主题", "Ctrl + D"),
                (_, 2) if a.book.is_none() => ("筛选历史 / 查找文字", "Ctrl + F"),
                _ => (label, key),
            };
            let y = top(i as i32);
            let rh = top(i as i32 + 1) - y;
            p.rect(bx(x, y, right - x, 1), c.line);
            p.text(bx(x, y, cx - d(6) - x, rh), label, font, false, c.fg, Left);
            p.text(
                bx(keys, y, right - keys, rh),
                key,
                font,
                true,
                c.accent,
                Right,
            );
        }
    }
}
