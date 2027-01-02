//! One set of contextual labels for both the status bar and hover tips.
use crate::{
    app::{Action, App, Filter, Panel},
    draw::{Align, Layout, PaintUi},
    view::{Box2, bx},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hint {
    pub title: &'static str,
    pub key: &'static str,
}
impl Hint {
    pub fn status(self) -> String {
        if self.key.is_empty() {
            self.title.into()
        } else {
            format!("{}    {}", self.title, self.key)
        }
    }
}

pub fn hint(a: &App, action: Action) -> Option<Hint> {
    use Action::*;
    let (title, key) = match action {
        Open => ("打开 PDF 或 EPUB", "Ctrl + O"),
        History => ("返回阅读历史", "Ctrl + H"),
        Format(Filter::All) => ("显示全部阅读记录", ""),
        Format(Filter::Pdf) => ("只看 PDF", ""),
        Format(Filter::Epub) => ("只看 EPUB", ""),
        ResetFilter => ("重置筛选条件", ""),
        ClearQuery => ("清除搜索内容", ""),
        Remove(_) => ("移除这条记录，保留原文件", ""),
        Clear | Confirm => ("清空阅读记录，保留原文件", ""),
        Font if a.book.as_ref().is_some_and(|b| b.layout.original_epub()) => {
            ("选择备用字体和基准字号", "F")
        }
        Font => ("选择阅读字体、字形和字号", "F"),
        Theme if a.dark => ("切换到浅色主题", "Ctrl + D"),
        Theme => ("切换到深色主题", "Ctrl + D"),
        Settings => ("设置", "Ctrl + ,"),
        Help => ("快捷键帮助", "Ctrl + /"),
        Full if a.full => ("退出全屏", "F11 或 Alt + Enter"),
        Full => ("进入全屏", "F11 或 Alt + Enter"),
        TextMode if a.book.as_ref().is_some_and(|b| b.selection.is_some()) => ("切回拖动模式", "V"),
        TextMode => ("选择文本", "V"),
        Find if a.book.is_none() => ("搜索阅读历史", "Ctrl + F"),
        Find => ("查找文字", "Ctrl + F"),
        Sidebar if a.sidebar => ("收起目录与书签", "Ctrl + B"),
        Sidebar => ("打开目录与书签", "Ctrl + B"),
        SidebarTab(false) => ("查看目录与页面", ""),
        SidebarTab(true) => ("查看这本书的书签", ""),
        ToggleBookmark
            if a.book
                .as_ref()
                .is_some_and(|b| b.marks.at(b.location()).is_some()) =>
        {
            ("移除当前书签", "B")
        }
        ToggleBookmark => ("添加当前位置的书签", "B"),
        RenameBookmark(_) => ("重命名书签", ""),
        DeleteBookmark(_) => ("移除这条书签", ""),
        Submit if matches!(a.panel, Panel::Rename(_)) => ("保存书签名称", "Enter"),
        Go => ("跳转到指定页", "Ctrl + G"),
        PageLayout if a.is_epub() => ("阅读布局 · 栏数与排版", "Ctrl + L"),
        PageLayout => ("阅读布局 · 单页或双页", "Ctrl + L"),
        Prev if a.book.as_ref().is_some_and(|b| b.view.layout.paired) => {
            ("上一组", if a.arrow(true) == Prev { "→" } else { "←" })
        }
        Next if a.book.as_ref().is_some_and(|b| b.view.layout.paired) => {
            ("下一组", if a.arrow(true) == Next { "→" } else { "←" })
        }
        Prev => ("上一页", "←"),
        Next => ("下一页", "→"),
        Plus if a.picture().is_some() => ("放大插图", "+"),
        Minus if a.picture().is_some() => ("缩小插图", "−"),
        FitPage if a.picture().is_some() => ("适合窗口", "0"),
        Actual if a.picture().is_some() => ("原始大小", "1"),
        Plus if a.is_epub() => ("增大字号", "Ctrl + 加号"),
        Minus if a.is_epub() => ("减小字号", "Ctrl + 减号"),
        Plus => ("放大", "Ctrl + 加号"),
        Minus => ("缩小", "Ctrl + 减号"),
        Actual => ("实际大小（100%）", "Ctrl + 1"),
        FitWidth => ("适合宽度", "Ctrl + 2"),
        FitPage => ("适合整页", "Ctrl + 0"),
        Rotate => ("顺时针旋转", "R"),
        Progress => ("点击或拖动以跳转", ""),
        Backward => ("上一个结果", "Shift + F3"),
        Submit if a.panel == Panel::Search => ("下一个结果", "F3"),
        Submit if a.panel == Panel::Page => ("跳转", "Enter"),
        Submit => ("打开文档", "Enter"),
        Cancel => ("关闭", "Esc"),
        // Never obscure the document, chapter list or history rows while browsing.
        _ => return Option::None,
    };
    Some(Hint { title, key })
}

pub const FONT_SIZE: i32 = 13;

// The same action can have several hit zones, e.g. the two Cancel buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub action: Action,
    pub rect: Box2,
}

impl Target {
    pub fn at(app: &App, layout: &Layout, x: i32, y: i32) -> Option<Self> {
        if app.controls_hidden && app.picture().is_none()
            || app.opening.is_some()
            || matches!(app.panel, Panel::Layout | Panel::Settings)
        {
            return None;
        }
        let &(action_rect, action) = layout.zones.iter().rev().find(|(r, _)| r.contains(x, y))?;
        hint(app, action)?;
        Some(Self {
            action,
            rect: action_rect,
        })
    }

    pub fn current(self, app: &App, layout: &Layout) -> Option<Hint> {
        if app.hover != self.action
            || app.controls_hidden && app.picture().is_none()
            || app.opening.is_some()
            || !layout.zones.contains(&(self.rect, self.action))
        {
            return None;
        }
        hint(app, self.action)
    }
}

// Draw after the ordinary labels, so underneath text cannot bleed through.
// The overlay owns no hit zones. Measure with the same font used for painting.
pub fn overlay(
    app: &App,
    buf: &mut [u8],
    anchor: Box2,
    hint: Hint,
    measure: impl Fn(&str) -> i32,
) -> Layout {
    let mut p = PaintUi::new(app, buf);
    let c = p.palette;
    let d = |n| app.d(n);
    let edge = d(6);
    let pad = d(11);
    let h = d(34);
    let gap = if hint.key.is_empty() { 0 } else { d(15) };
    let key = if hint.key.is_empty() {
        0
    } else {
        measure(hint.key) + d(4)
    };
    let w = (measure(hint.title) + d(4) + pad * 2 + gap + key).min(app.w - edge * 2);
    if w <= pad * 2 + key + gap || app.h < h + 2 * edge {
        return p.layout;
    }
    let x = (anchor.x + (anchor.w - w) / 2).clamp(edge, app.w - w - edge);
    let below = anchor.bottom() + edge;
    let above = anchor.y - h - edge;
    let mut r = bx(x, below, w, h);
    let overlaps_input = app.panel.edit() && {
        let overlap = r.intersect(crate::ui::edit_box(app));
        overlap.w > 0 && overlap.h > 0
    };
    if below + h > app.h - edge || overlaps_input {
        r.y = above;
        if r.y < edge {
            r.y = app.area().y + edge;
        }
    }
    if r.y < edge || r.bottom() > app.h - edge {
        return p.layout;
    }
    p.rounded(
        bx(r.x, r.y + d(2), r.w, r.h),
        8,
        if app.dark { 0x141a23 } else { 0xcbd4e1 },
    );
    p.rounded(r, 8, if app.dark { 0x536176 } else { 0xc2cddd });
    p.rounded(r.grow(-d(1)), 7, if app.dark { 0x293442 } else { 0xffffff });
    let key_x = r.right() - pad - key;
    p.text(
        bx(x + pad, r.y, key_x - gap - x - pad, h),
        hint.title,
        FONT_SIZE,
        false,
        c.fg,
        Align::Center,
    );
    if key > 0 {
        p.rect(bx(key_x - gap / 2, r.y + d(10), d(1), h - d(20)), c.line);
        p.text(
            bx(key_x, r.y, key, h),
            hint.key,
            FONT_SIZE,
            false,
            c.sub,
            Align::Center,
        );
    }
    p.layout
}
