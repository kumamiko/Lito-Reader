//! A modal drawer on top of the current frame. The book keeps its viewport
//! and the part left visible is never dimmed, for a true paper preview.
use crate::{
    app::Action::{self, Setting},
    draw::{Align::*, PRIMARY, PaintUi},
    settings::{
        Control::{self, *},
        Fit, Level, Session, TABS, Tab, ink,
    },
    view::{Box2, bx},
};

pub const PAPERS: [(&str, Option<u32>); 7] = [
    ("默认", None),
    ("纯白", Some(0xffffff)),
    ("暖白", Some(0xfff9ed)),
    ("羊皮纸", Some(0xf1e1bf)),
    ("豆沙绿", Some(0xcce8cf)),
    ("深灰", Some(0x292c30)),
    ("纯黑", Some(0x000000)),
];

fn segment(p: &mut PaintUi, r: Box2, selected: Control, items: &[(&str, Control)]) {
    let c = p.palette;
    p.rounded(r, 8, c.bg);
    let edge = |i| r.x + r.w * i / items.len() as i32;
    for (i, &(name, item)) in items.iter().enumerate() {
        let x = edge(i as i32);
        let cell = bx(x, r.y, edge(i as i32 + 1) - x, r.h);
        let on = item == selected;
        let hover = p.a.hover == Setting(item);
        if on || hover {
            p.rounded(cell.grow(-p.d(2)), 6, if on { c.soft } else { c.hover });
        }
        p.text(cell, name, 13, on, if on { c.accent } else { c.fg }, Center);
        p.zone(cell, Setting(item));
    }
}
fn slider(p: &mut PaintUi, r: Box2, label: &str, action: Control, on: bool) {
    let c = p.palette;
    let d = |n| p.a.d(n);
    let track = bx(r.right() - d(38), r.y + (r.h - d(21)) / 2, d(38), d(21));
    let color = if on { PRIMARY } else { c.rail };
    if p.a.hover == Setting(action) {
        p.rounded(track.grow(d(3)), 14, c.hover)
    }
    p.rounded(track, 11, color);
    p.rounded(
        bx(
            if on {
                track.right() - d(18)
            } else {
                track.x + d(3)
            },
            track.y + d(3),
            d(15),
            d(15),
        ),
        8,
        0xffffff,
    );
    p.text(bx(r.x, r.y, r.w - d(50), r.h), label, 14, false, c.fg, Left);
    p.zone(r, Setting(action));
}
fn label(p: &mut PaintUi, r: Box2, s: &str) {
    p.text(r, s, 14, true, p.palette.fg, Left)
}
fn note(p: &mut PaintUi, r: Box2, s: &str) {
    p.text(r, s, 12, false, p.palette.sub, Left)
}
fn columns(p: &mut PaintUi, r: Box2, name: &str) -> Box2 {
    let gap = p.d(88);
    p.text(bx(r.x, r.y, gap, r.h), name, 14, false, p.palette.fg, Left);
    bx(r.x + gap, r.y, r.w - gap, r.h)
}

fn appearance(p: &mut PaintUi, area: Box2) {
    let a = p.a;
    let c = p.palette;
    let d = |n| a.d(n);
    let prefs = a.prefs;
    let tight = area.h < d(310);
    let mid = area.h < d(388);
    let row = |y, h| bx(area.x, area.y + d(y), area.w, d(h));
    let theme = Theme((!prefs.follow_system).then_some(a.dark));
    let r = if tight {
        columns(p, row(0, 30), "界面主题")
    } else {
        label(p, row(0, 24), "界面主题");
        row(32, 38)
    };
    segment(
        p,
        r,
        theme,
        &[
            ("浅色", Theme(Some(false))),
            ("深色", Theme(Some(true))),
            ("跟随系统", Theme(None)),
        ],
    );
    let title = if tight {
        39
    } else if mid {
        86
    } else {
        100
    };
    let heading = row(title, 24);
    label(p, heading, "阅读背景");
    let paper = prefs.paper;
    let active = paper.map_or_else(|| "默认".to_owned(), |v| format!("#{v:06X}"));
    p.text(heading, active, 12, false, c.sub, Right);
    let start = title + if tight { 28 } else { 34 };
    let line = if tight {
        44
    } else if mid {
        62
    } else {
        76
    };
    let gap = if tight { 6 } else { 10 };
    let step = |i| (area.w + d(gap)) * i / 4;
    let custom = !PAPERS.iter().any(|&(_, color)| color == paper);
    for i in 0..8 {
        let col = i % 4;
        let x = area.x + step(col);
        let w = step(col + 1) - step(col) - d(gap);
        let r = bx(x, area.y + d(start + line * (i / 4)), w, d(line - gap));
        let (name, color) = PAPERS
            .get(i as usize)
            .copied()
            .unwrap_or(("自定义", paper.filter(|_| custom)));
        let action = if i == 7 { Pick } else { Paper(color) };
        let on = if i == 7 { custom } else { color == paper };
        let bg = color.unwrap_or(c.bg);
        let fg = color.map(ink).unwrap_or(c.fg);
        let hover = a.hover == Setting(action);
        p.rounded(r, 9, if on || hover { c.accent } else { c.line });
        p.rounded(
            r.grow(-d(if on { 2 } else { 1 })),
            if on { 7 } else { 8 },
            bg,
        );
        if !tight {
            let head = bx(r.x, r.y + d(2), r.w, r.h - d(27));
            if i == 7 {
                let side = d(18);
                let icon = bx(
                    head.x + (head.w - side) / 2,
                    head.y + (head.h - side) / 2,
                    side,
                    side,
                );
                p.vector(
                    "M4 16 L16 4 Q17 3 18 4 L20 6 Q21 7 20 8 L8 20 L3 21 Z M14 6 L18 10",
                    icon,
                    24.,
                    fg,
                    1.7,
                );
            } else {
                p.text(head, "Aa", if mid { 16 } else { 19 }, true, fg, Center);
            }
        }
        let caption = if tight {
            r
        } else {
            bx(r.x, r.bottom() - d(27), r.w, d(22))
        };
        p.text(caption, name, if tight { 12 } else { 13 }, on, fg, Center);
        if on && !tight {
            let mark = bx(r.right() - d(18), r.y + d(4), d(14), d(14));
            p.rounded(mark, 8, PRIMARY);
            p.vector("M5 12 L10 17 L19 7", mark, 24., 0xffffff, 2.5);
        }
        p.zone(r, Setting(action));
    }
    let top = start + 2 * line + if tight { 0 } else { 6 };
    slider(
        p,
        row(top, if tight { 30 } else { 38 }),
        "PDF 始终保留原色",
        OriginalPdf,
        prefs.pdf_original,
    );
    let hint = row(top + 39, 21);
    if hint.bottom() <= area.bottom() {
        note(
            p,
            hint,
            if prefs.pdf_original {
                "所选背景仅用于 EPUB。"
            } else if paper.is_some() {
                "PDF 的灰度图像也会随纸色变化。"
            } else {
                "默认保留 PDF 原色和 EPUB 原书样式。"
            },
        );
    }
    let y = hint.bottom() + d(26);
    if area.bottom() - y >= d(94) {
        let panel = bx(area.x, y, area.w, d(104).min(area.bottom() - y));
        let bg = paper.unwrap_or(if a.dark { 0x202427 } else { 0xfffdfa });
        let fg = ink(bg);
        p.rounded(panel, 12, c.line);
        p.rounded(panel.grow(-d(1)), 11, bg);
        let tx = panel.x + d(20);
        let ty = panel.y + panel.h / 2;
        p.text(
            bx(tx, ty - d(30), panel.w - d(40), d(27)),
            "纸色预览",
            16,
            true,
            fg,
            Left,
        );
        p.text(
            bx(tx, ty + d(4), panel.w - d(40), d(26)),
            "穿过松林，远处的海面渐渐亮了起来。",
            14,
            false,
            fg,
            Left,
        );
    }
}

fn reading(p: &mut PaintUi, area: Box2) {
    let a = p.a;
    let d = |n| a.d(n);
    let q = a.prefs;
    let compact = area.h < d(290);
    let h = if compact { 42 } else { 58 };
    let row = |i| bx(area.x, area.y + d(h * i), area.w, d(h - 8));
    slider(p, row(0), "平滑滚动", SmoothScroll, q.smooth_scroll);
    slider(p, row(1), "平滑缩放", SmoothZoom, q.smooth_zoom);
    let r = columns(p, row(2), "滚动速度");
    segment(
        p,
        r,
        Speed(q.speed),
        &[
            ("慢", Speed(Level::Low)),
            ("标准", Speed(Level::Normal)),
            ("快", Speed(Level::High)),
        ],
    );
    let y = row(3).y + d(4);
    p.rect(bx(area.x, y, area.w, 1), p.palette.line);
    note(
        p,
        bx(area.x, y + d(12), area.w, d(21)),
        "平滑动画用于 PDF，并遵循系统动画设置。",
    );
    note(
        p,
        bx(area.x, y + d(34), area.w, d(21)),
        "滚动速度不影响 EPUB 翻页或触控板缩放。",
    );
}
fn pdf(p: &mut PaintUi, area: Box2) {
    let a = p.a;
    let d = |n| a.d(n);
    let q = a.prefs;
    let compact = area.h < d(300);
    let h = if compact { 46 } else { 58 };
    let row = |i| bx(area.x, area.y + d(h * i), area.w, d(h - 10));
    let r = columns(p, row(0), "默认缩放");
    segment(
        p,
        r,
        Zoom(q.pdf_zoom),
        &[
            ("适合宽度", Zoom(Fit::Width)),
            ("整页", Zoom(Fit::Page)),
            ("100%", Zoom(Fit::Actual)),
        ],
    );
    let r = columns(p, row(1), "页面布局");
    segment(
        p,
        r,
        Paired(q.paired),
        &[("单页", Paired(false)), ("双页", Paired(true))],
    );
    slider(p, row(2), "双页时宽页单独显示", Wide, q.wide_alone);
    let y = row(3).y;
    note(p, bx(area.x, y, area.w, d(21)), "仅用于首次打开的 PDF。");
    note(
        p,
        bx(area.x, y + d(22), area.w, d(21)),
        "已有记录的文件会恢复上次的缩放和布局。",
    );
}
fn epub(p: &mut PaintUi, area: Box2) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    let s = a.prefs.spacing;
    let compact = area.h < d(300);
    let h = if compact { 36 } else { 52 };
    let row = |i| {
        bx(
            area.x,
            area.y + d(h * i),
            area.w,
            d(if compact { 30 } else { 38 }),
        )
    };
    let font = columns(p, row(0), "阅读字体");
    p.rounded(
        font,
        8,
        if a.hover == Setting(Font) {
            c.hover
        } else {
            c.bg
        },
    );
    p.text(
        bx(font.x + d(10), font.y, font.w - d(44), font.h),
        a.epub_font.family.as_str(),
        13,
        false,
        c.fg,
        Left,
    );
    p.icon(
        bx(font.right() - d(30), font.y, d(26), font.h),
        Action::Next,
        c.accent,
        17,
    );
    p.zone(font, Setting(Font));
    let r = columns(p, row(1), "字号");
    p.rounded(r, 8, c.bg);
    p.text(
        r,
        format!("{} pt", a.epub_font.points),
        14,
        true,
        c.fg,
        Center,
    );
    for (x, n, icon) in [
        (r.x, -1, Action::Minus),
        (r.right() - d(50), 1, Action::Plus),
    ] {
        let btn = bx(x, r.y, d(50), r.h);
        if a.hover == Setting(Size(n)) {
            p.rounded(btn, 8, c.hover)
        }
        p.icon(btn, icon, c.accent, 16);
        p.zone(btn, Setting(Size(n)));
    }
    for (i, (name, control, level, labels)) in [
        (
            "行距",
            Line as fn(Level) -> Control,
            s.line,
            ["1.4 倍", "1.7 倍", "2.0 倍"],
        ),
        ("段间距", Paragraph, s.paragraph, ["无", "标准", "宽松"]),
        ("页边距", Margin, s.margin, ["窄", "标准", "宽"]),
    ]
    .into_iter()
    .enumerate()
    {
        let r = columns(p, row(2 + i as i32), name);
        segment(
            p,
            r,
            control(level),
            &[
                (labels[0], control(Level::Low)),
                (labels[1], control(Level::Normal)),
                (labels[2], control(Level::High)),
            ],
        );
    }
    note(
        p,
        bx(area.x, row(5).y, area.w, d(20)),
        "行距、段间距和页边距仅用于简洁排版。",
    );
    if area.h >= d(308) {
        note(
            p,
            bx(area.x, row(5).y + d(22), area.w, d(20)),
            "原书排版优先使用书内字体和样式。",
        );
    }
}
fn history(p: &mut PaintUi, area: Box2) {
    let a = p.a;
    let d = |n| a.d(n);
    let q = a.prefs;
    let compact = area.h < d(300);
    let row = |y, h| bx(area.x, area.y + d(y), area.w, d(h));
    let h = if compact { 30 } else { 39 };
    let g = if compact { 26 } else { 32 };
    let next = if compact { 104 } else { 142 };
    label(p, row(0, 22), "自动保存阅读进度");
    segment(
        p,
        row(g, h),
        Minutes(q.minutes),
        &[
            ("1 分钟", Minutes(1)),
            ("5 分钟", Minutes(5)),
            ("15 分钟", Minutes(15)),
            ("关闭", Minutes(0)),
        ],
    );
    note(
        p,
        row(g + h + 5, 21),
        "切换文件、返回历史或退出时仍会保存进度。",
    );
    label(p, row(next, 22), "历史页显示上限");
    segment(
        p,
        row(next + g, h),
        Recent(q.recent),
        &[
            ("50 条", Recent(50)),
            ("100 条", Recent(100)),
            ("200 条", Recent(200)),
            ("500 条", Recent(500)),
        ],
    );
    note(
        p,
        row(next + g + h + 5, 21),
        "筛选时可查全部记录，最多保留 500 条。",
    );
}

pub fn render(p: &mut PaintUi, s: &Session) {
    let a = p.a;
    let d = |n| a.d(n);
    let c = p.palette;
    let w = d(382).min(a.w);
    let x = a.w - (w as f64 * s.slide).round() as i32;
    let margin = d(22);
    let inner = w - 2 * margin;
    let small = a.h < d(460);
    let header = d(if small { 40 } else { 60 });
    let tabs = d(if small { 32 } else { 42 });
    let footer = d(if small { 48 } else { 72 });
    let gap = d(if small { 10 } else { 22 });
    let end = a.h - footer;
    let left = x + margin;
    let right = left + inner;
    // Native text is drawn after the bitmap. Clip old labels as the drawer
    // enters, and never pass clicks to a page, thumbnail or history row.
    p.layout.labels.retain_mut(|l| {
        l.rect.w = l.rect.w.min(x - l.rect.x);
        l.rect.w > 0
    });
    p.layout.zones.clear();
    p.zone(bx(0, 0, x, a.h), Action::Cancel);
    for i in 0..12 {
        p.wash(
            bx(x - d(12 - i), 0, d(12 - i) - d(11 - i), a.h),
            0x0f1e37,
            (i * i / 5 + 1) as u8,
        );
    }
    p.rect(bx(x, 0, w, a.h), c.surface);
    p.rect(bx(x, 0, 1, a.h), c.line);
    p.text(
        bx(left, 0, d(102), header),
        "设置",
        if small { 17 } else { 20 },
        true,
        c.fg,
        Left,
    );
    p.button(
        bx(x + w - d(48), (header - d(30)) / 2, d(30), d(30)),
        Action::Cancel,
        false,
    );
    let edge = |i| left + inner * i / TABS.len() as i32;
    p.rect(bx(x, header + tabs - 1, w, 1), c.line);
    for (i, &(tab, title)) in TABS.iter().enumerate() {
        let x1 = edge(i as i32);
        let r = bx(x1, header, edge(i as i32 + 1) - x1, tabs);
        let on = tab == s.tab;
        let item = Setting(Section(tab));
        if a.hover == item {
            p.rounded(r.grow(-d(3)), 7, c.hover)
        }
        p.text(r, title, 14, on, if on { c.accent } else { c.sub }, Center);
        if on {
            p.rounded(
                bx(r.x + (r.w - d(32)) / 2, r.bottom() - d(3), d(32), d(3)),
                2,
                c.accent,
            );
        }
        p.zone(r, item);
    }
    let top = header + tabs + gap;
    let area = bx(left, top, inner, end - top - d(6));
    match s.tab {
        Tab::Appearance => appearance(p, area),
        Tab::Reading => reading(p, area),
        Tab::Pdf => pdf(p, area),
        Tab::Epub => epub(p, area),
        Tab::History => history(p, area),
    }
    p.rect(bx(x, end, w, 1), c.line);
    let bh = d(if small { 30 } else { 35 });
    let y = end + (footer - bh) / 2;
    let reset = bx(left, y, d(88), bh);
    if a.hover == Setting(Reset) {
        p.rounded(reset, 7, c.hover);
    }
    p.text(reset, "恢复默认", 13, false, c.accent, Center);
    p.zone(reset, Setting(Reset));
    let cancel = bx(right - d(176), y, d(82), bh);
    p.rounded(
        cancel,
        8,
        if a.hover == Setting(Cancel) {
            c.hover
        } else {
            c.bg
        },
    );
    p.text(cancel, "取消", 14, false, c.fg, Center);
    p.zone(cancel, Setting(Cancel));
    p.solid(bx(right - d(84), y, d(84), bh), Setting(Apply), "应用");
    if let Some(focused) = s.focus {
        let r = p.layout.rect(Setting(focused));
        if r.w > 0 {
            let r = r.grow(d(1));
            let t = d(2);
            p.rect(bx(r.x, r.y, r.w, t), c.accent);
            p.rect(bx(r.x, r.bottom() - t, r.w, t), c.accent);
            p.rect(bx(r.x, r.y, t, r.h), c.accent);
            p.rect(bx(r.right() - t, r.y, t, r.h), c.accent);
        }
    }
}
