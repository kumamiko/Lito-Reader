//! Per-document bookmarks live outside the recent list. Each edit is merged
//! under the same short, path-specific lock used for portable history.
use crate::{
    app::Book,
    history::{self, Position},
    pdf::{Destination, Task},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    Pdf(Position),
    Epub(usize),
}
impl Location {
    // Resizing, changing DPI or opening the sidebar can round a PDF
    // coordinate by a pixel. Ignore that error when toggling a bookmark.
    fn matches(self, other: Self) -> bool {
        match (self, other) {
            (Self::Pdf(a), Self::Pdf(b)) => {
                a.page == b.page
                    && a.rotation == b.rotation
                    && ((a.in_page - b.in_page).abs() < 0.002 || a.at_end && b.at_end)
                    && (a.center_x - b.center_x).abs() < 0.002
            }
            _ => self == other,
        }
    }
    fn order(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Pdf(a), Self::Pdf(b)) => a
                .page
                .cmp(&b.page)
                .then_with(|| a.in_page.total_cmp(&b.in_page))
                .then_with(|| a.center_x.total_cmp(&b.center_x)),
            (Self::Epub(a), Self::Epub(b)) => a.cmp(b),
            (Self::Pdf(_), _) => std::cmp::Ordering::Less,
            _ => std::cmp::Ordering::Greater,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub id: u64,
    pub title: String,
    pub location: Location,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    automatic: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    path: PathBuf,
    items: Vec<Bookmark>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    last_id: u64,
    books: Vec<Document>,
}
impl File {
    fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
    fn index(&self, path: &Path) -> Option<usize> {
        self.books.iter().position(|b| history::same(&b.path, path))
    }
}

pub const WRITE_ERROR: &str = "书签未保存，请检查程序目录的写入权限及 bookmarks.json。";
pub const READ_ERROR: &str = "无法读取 bookmarks.json，原文件已保留。";
pub const ADDED: &str = "已添加书签";
pub const REMOVED: &str = "已移除书签";
pub const RENAMED: &str = "已重命名书签";
const CHANGED: &str = "书签已在其他窗口更改，列表已刷新。";
fn title(text: &str) -> String {
    text.split_whitespace()
        .take(40)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(40)
        .collect()
}

pub struct Bookmarks {
    file: PathBuf,
    document: PathBuf,
    pub items: Vec<Bookmark>,
}
enum Edit {
    Add(Location, String, bool),
    Remove(u64),
    Rename(u64, String, bool),
}
impl Bookmarks {
    pub fn new(history: &Path, path: &Path) -> Self {
        Self {
            file: history.with_file_name("bookmarks.json"),
            document: path.to_owned(),
            items: vec![],
        }
    }
    pub fn reload(&mut self) -> Result<(), &'static str> {
        let mut file = File::load(&self.file).map_err(|_| READ_ERROR)?;
        self.items = file
            .index(&self.document)
            .map(|i| file.books.swap_remove(i).items)
            .unwrap_or_default();
        Ok(())
    }
    pub fn get(&self, id: u64) -> Option<&Bookmark> {
        self.items.iter().find(|m| m.id == id)
    }
    pub fn at(&self, location: Location) -> Option<usize> {
        self.items.iter().position(|m| m.location.matches(location))
    }
    // IDs are allocated inside the lock, never based on a stale list index.
    // Keep the old in-memory list if the durable write fails.
    fn edit(&mut self, op: Edit) -> Result<u64, &'static str> {
        #[cfg(windows)]
        let _guard = history::Guard::get(&self.file).map_err(|_| WRITE_ERROR)?;
        let mut file = File::load(&self.file).map_err(|_| READ_ERROR)?;
        let idx = file.index(&self.document).unwrap_or_else(|| {
            file.books.push(Document {
                path: self.document.clone(),
                items: vec![],
            });
            file.books.len() - 1
        });
        let items = &mut file.books[idx].items;
        let changed = match op {
            Edit::Add(location, name, automatic) => {
                if items.iter().any(|m| m.location.matches(location)) {
                    None
                } else {
                    let id = file.last_id.checked_add(1).ok_or(WRITE_ERROR)?;
                    file.last_id = id;
                    let i = items.partition_point(|m| m.location.order(&location).is_le());
                    items.insert(
                        i,
                        Bookmark {
                            id,
                            title: name,
                            location,
                            automatic,
                        },
                    );
                    Some(id)
                }
            }
            Edit::Remove(id) => items.iter().position(|m| m.id == id).map(|i| {
                items.remove(i);
                id
            }),
            Edit::Rename(id, name, auto) => items
                .iter_mut()
                .find(|m| m.id == id && (!auto || m.automatic))
                .map(|m| {
                    m.title = name;
                    m.automatic = false;
                    id
                }),
        };
        let Some(id) = changed else {
            self.items = std::mem::take(items);
            return Err(CHANGED);
        };
        let empty = items.is_empty();
        if empty {
            file.books.swap_remove(idx);
        }
        history::atomic(&self.file, &file).map_err(|_| WRITE_ERROR)?;
        self.items = if empty {
            vec![]
        } else {
            file.books.swap_remove(idx).items
        };
        Ok(id)
    }
    pub fn remove(&mut self, id: u64) -> Result<(), &'static str> {
        self.edit(Edit::Remove(id)).map(|_| ())
    }
    pub fn rename(&mut self, id: u64, input: &str) -> Result<(), &'static str> {
        let name = input.trim();
        if name.is_empty() {
            return Err("请输入书签名称。");
        }
        if name.encode_utf16().count() > 80 {
            return Err("书签名称过长，请缩短后再保存。");
        }
        self.edit(Edit::Rename(id, name.to_owned(), false))
            .map(|_| ())
    }
    pub fn fill_title(&mut self, id: u64, text: &str) -> Result<(), &'static str> {
        let name = title(text);
        if !name.is_empty() && self.get(id).is_some_and(|m| m.automatic) {
            match self.edit(Edit::Rename(id, name, true)) {
                Ok(_) | Err(CHANGED) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Navigation {
    past: VecDeque<Location>,
    future: VecDeque<Location>,
    drag: Option<Location>,
}
impl Navigation {
    fn push(stack: &mut VecDeque<Location>, value: Location) {
        if stack.back().is_some_and(|p| p.matches(value)) {
            return;
        }
        if stack.len() == 100 {
            stack.pop_front();
        }
        stack.push_back(value);
    }
}

impl Book {
    pub fn location(&self) -> Location {
        match &self.epub {
            Some(map) => Location::Epub(map.offset(self.view.current())),
            None => Location::Pdf(self.view.page_position()),
        }
    }
    pub fn mark_page(&self, mark: &Bookmark) -> Option<usize> {
        match (&self.epub, mark.location) {
            (Some(map), Location::Epub(offset)) => Some(map.page(offset)),
            (None, Location::Pdf(p)) => {
                p.page.checked_sub(1).filter(|&i| i < self.view.pages.len())
            }
            _ => None,
        }
    }
    pub fn toggle_bookmark(&mut self) -> Result<&'static str, &'static str> {
        let spot = self.location();
        if let Some(i) = self.marks.at(spot) {
            self.marks.remove(self.marks.items[i].id)?;
            return Ok(REMOVED);
        }
        let page = self.view.current();
        let chapter = match spot {
            Location::Epub(offset) => self
                .toc
                .iter()
                .rfind(|c| matches!(c.destination,Destination::Epub(at) if at<=offset)),
            Location::Pdf(_) => self.current_chapter().and_then(|i| self.toc.get(i)),
        };
        let name = chapter.map(|c| title(&c.title)).unwrap_or_default();
        let auto = name.is_empty();
        let name = if auto {
            format!("第 {} 页", page + 1)
        } else {
            name
        };
        let id = self.marks.edit(Edit::Add(spot, name, auto))?;
        // A usable fallback is already saved if the book closes before the
        // background worker has found a line of text on this page.
        if auto {
            let _ = self.worker.tx.send(Task::BookmarkTitle(id, page));
        }
        Ok(ADDED)
    }
    pub fn remember(&mut self, before: Location) {
        let after = self.location();
        if before != after {
            self.touch_progress();
        }
        if !before.matches(after) {
            Navigation::push(&mut self.navigation.past, before);
            self.navigation.future.clear();
        }
    }
    pub fn begin_seek(&mut self) {
        self.navigation.drag = Some(self.location());
    }
    pub fn finish_seek(&mut self) {
        if let Some(origin) = self.navigation.drag.take() {
            self.remember(origin);
        }
    }
    pub fn restore_location(&mut self, location: Location) {
        match (&mut self.epub, location) {
            (Some(map), Location::Epub(offset)) => {
                let pos = map.restore(offset);
                self.view.go(pos.page - 1);
            }
            (None, Location::Pdf(pos)) => self.view.resume(pos),
            _ => return,
        }
        self.selected_chapter = None;
        self.refresh();
    }
    pub fn navigate(&mut self, forward: bool) -> bool {
        let current = self.location();
        let nav = &mut self.navigation;
        let (source, dest) = if forward {
            (&mut nav.future, &mut nav.past)
        } else {
            (&mut nav.past, &mut nav.future)
        };
        while let Some(location) = source.pop_back() {
            if !current.matches(location) {
                Navigation::push(dest, current);
                self.restore_location(location);
                self.touch_progress();
                return true;
            }
        }
        false
    }
}
