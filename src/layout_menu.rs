//! The menu is composited after text. While open it owns its hit zones,
//! including clicks outside the popup, without changing the reading viewport.
use crate::{
    app::{
        Action::{self, *},
        App, Book as Document,
    },
    draw::{Align::*, Layout, PaintUi},
    view::{Box2, bx},
};
pub fn options(b: &Document) -> &'static [Action] {
    if b.epub.is_none() {
        &[
            Pair(false),
            Pair(true),
            Cover,
            WideAlone,
            Direction(false),
            Direction(true),
        ]
    } else if b.epub.as_ref().is_some_and(|map| !map.has_cover) {
        &[
            Pair(false),
            Pair(true),
            Original(false),
            Original(true),
            Direction(false),
            Direction(true),
        ]
    } else {
        &[
            Pair(false),
            Pair(true),
            Cover,
            Original(false),
            Original(true),
            Direction(false),
            Direction(true),
        ]
    }
}

pub fn render(a: &App, buf: &mut [u8], anchor: Box2) -> Layout {
    let Some(b) = &a.book else {
        return Layout::default();
    };
    let mut p = PaintUi::new(a, buf);
    let c = p.palette;
    let d = |n| a.d(n);
    let items = options(b);
    let width = d(212).min(a.w - d(16));
    let ep = b.epub.is_some();
    let header = d(39);
    let fixed = header + d(9) + d(11) * if ep { 2 } else { 1 };
    let row_height = d(36)
        .min((a.h - anchor.bottom() - d(12) - fixed) / items.len() as i32)
        .max(d(24));
    let height = fixed + items.len() as i32 * row_height;
    let x = (anchor.x - d(5)).min(a.w - width - d(8)).max(d(8));
    let y = (anchor.bottom() + d(6)).min(a.h - height - d(6)).max(0);
    let panel = bx(x, y, width, height);
    let dual = b.layout.paired;
    // Consume the first outside click. Never turn a page or start a selection.
    p.zone(bx(0, 0, a.w, a.h), Cancel);
    p.zone(anchor, PageLayout);
    p.zone(panel, Action::None);
    p.rounded(
        bx(x, y + d(2), width, height),
        12,
        if a.dark { 0x10161e } else { 0xcad4e4 },
    );
    p.rounded(panel, 12, c.line);
    p.rounded(panel.grow(-d(1)), 11, c.surface);
    p.text(
        bx(x + d(17), y + d(3), width - d(90), d(36)),
        "阅读布局",
        13,
        true,
        c.fg,
        Left,
    );
    p.text(
        bx(x + width - d(92), y + d(3), d(76), d(36)),
        "L  快速切换",
        11,
        false,
        c.sub,
        Right,
    );
    let mut top = y + header;
    for (idx, &action) in items.iter().enumerate() {
        if matches!(action, Original(false) | Direction(false)) {
            p.rect(bx(x + d(14), top + d(5), width - d(28), 1), c.line);
            top += d(11);
        }
        let row = bx(x + d(6), top, width - d(12), row_height);
        let (text, checked) = match action {
            Pair(false) => (if ep { "单栏" } else { "单页" }, !dual),
            Pair(true) => (if ep { "双栏" } else { "双页" }, dual),
            Cover => ("封面单独显示", b.layout.cover),
            WideAlone => ("宽页单独显示", b.layout.wide_alone),
            Original(false) => ("简洁排版", !b.layout.original_epub()),
            Original(true) => ("原书排版", b.layout.original_epub()),
            Direction(false) => ("从左向右", !b.layout.rtl),
            Direction(true) => ("从右向左", b.layout.rtl),
            _ => unreachable!(),
        };
        let active = if items.contains(&a.hover) {
            a.hover == action
        } else {
            a.layout_cursor == idx
        };
        if active {
            p.rounded(row, 7, c.hover);
        }
        let ink = if checked { c.accent } else { c.fg };
        p.icon(bx(row.x + d(5), top, d(30), row.h), action, ink, 18);
        p.text(
            bx(row.x + d(42), top, row.w - d(76), row.h),
            text,
            14,
            checked,
            ink,
            Left,
        );
        if checked {
            p.vector(
                "M4 12 L10 18 L21 6",
                bx(row.right() - d(29), top + (row.h - d(16)) / 2, d(16), d(16)),
                24.,
                c.accent,
                2.4,
            );
        }
        p.zone(row, action);
        top += row.h;
    }
    p.layout
}
