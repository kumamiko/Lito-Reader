//! Portable, atomic history. Each writer merges its own change into the latest
//! file under a short lock, so closing one window never drops another book.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Zoom {
    #[default]
    Width,
    Page,
    Percent(f64),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Position {
    pub page: usize, // one-based, to keep history.json human readable
    pub in_page: f64,
    // A whole spread fits on screen. Remember where to resume at larger sizes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub anchored: bool,
    pub center_x: f64,
    pub zoom: Zoom,
    pub rotation: u8,
    pub at_end: bool,
}
impl Default for Position {
    fn default() -> Self {
        Self {
            page: 1,
            in_page: 0.,
            anchored: false,
            center_x: 0.5,
            zoom: Zoom::Width,
            rotation: 0,
            at_end: false,
        }
    }
}
// Persist the requested layout even when a narrow viewport only fits one column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadingLayout {
    pub paired: bool,
    pub cover: bool,
    pub wide_alone: bool,
    // None follows the EPUB default. Keep an explicit simple-mode preference
    // even when every other layout option is still at its default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<bool>,
    pub rtl: bool,
}
impl Default for ReadingLayout {
    fn default() -> Self {
        Self {
            paired: false,
            cover: true,
            wide_alone: true,
            original: None,
            rtl: false,
        }
    }
}
impl ReadingLayout {
    pub fn original_epub(self) -> bool {
        self.original.unwrap_or(true)
    }
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub path: PathBuf,
    pub pages: usize,
    pub progress: f64,
    pub updated: u64,
    // Time of the reading action, not the later checkpoint or window close.
    // Existing history files default to zero until the reader moves.
    pub progress_us: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epub_offset: Option<usize>,
    #[serde(skip_serializing_if = "ReadingLayout::is_default")]
    pub layout: ReadingLayout,
    #[serde(flatten)]
    pub position: Position,
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct History {
    pub recent: Vec<Entry>,
}
#[derive(Clone, Debug)]
pub enum Change {
    Book(Entry),
    Remove(PathBuf),
    Clear,
}
pub const CHECKPOINT_MS: u32 = 5 * 60 * 1000;

impl Entry {
    pub fn same_reading(&self, other: &Self) -> bool {
        self.position == other.position
            && self.epub_offset == other.epub_offset
            && self.layout == other.layout
            && self.pages == other.pages
            && self.progress == other.progress
    }
}

pub fn progress_time(previous: u64) -> u64 {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64;
    micros.max(previous.saturating_add(1))
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn display(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    s.strip_prefix(r"\\?\").unwrap_or(&s).into()
}
pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
pub fn same(a: &Path, b: &Path) -> bool {
    a == b || (cfg!(windows) && display(a).eq_ignore_ascii_case(&display(b)))
}
impl History {
    pub fn find(&self, path: &Path) -> Option<&Entry> {
        self.recent.iter().find(|e| same(&e.path, path))
    }
    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Book(b) => {
                self.recent.retain(|e| !same(&e.path, &b.path));
                self.recent.insert(0, b);
                self.recent.truncate(500);
            }
            Change::Remove(path) => self.recent.retain(|e| !same(&e.path, &path)),
            Change::Clear => self.recent.clear(),
        }
    }
    pub fn read(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    // The staging name is tied to the exact file we merged. An interrupted
    // write must never replace a later edit, deletion or clear by a different
    // instance. No extra journal write or directory scan is needed.
    fn staging(path: &Path, previous: &[u8]) -> PathBuf {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        previous.hash(&mut h);
        path.with_extension(format!("json.lito-{:016x}.tmp", h.finish()))
    }
    fn resume(path: &Path) -> io::Result<(Self, PathBuf)> {
        let (current, tmp) = match fs::read(path) {
            Ok(bytes) => (
                serde_json::from_slice(&bytes).map_err(io::Error::other)?,
                Self::staging(path, &bytes),
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                (Self::default(), Self::staging(path, &[]))
            }
            Err(e) => return Err(e),
        };
        // Called under the history mutex. Only finish a complete write with
        // the terminating newline produced by atomic_at, never a symlink.
        if let Ok(meta) = fs::symlink_metadata(&tmp)
            && meta.is_file()
            && let Ok(next) = fs::read(&tmp)
            && next.starts_with(b"{\n  \"recent\": [")
            && next.ends_with(b"\n}\n")
            && let Ok(saved) = serde_json::from_slice::<Self>(&next)
            && saved.recent.len() <= 500
            && saved.recent.iter().all(|e| !e.path.as_os_str().is_empty())
        {
            fs::rename(&tmp, path)?;
            return Ok((saved, Self::staging(path, &next)));
        }
        Ok((current, tmp))
    }
    fn startup(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        let _guard = Guard::get(path)?;
        Self::resume(path).map(|(history, _)| history)
    }
}

struct Pending {
    change: Change,
    // Do not reinsert a book removed by another window while this window
    // was still reading it. A deliberate new open starts a new visit.
    replacing: bool,
}
pub struct Library {
    pub path: PathBuf,
    pub data: History,
    pending: Vec<Pending>,
}
impl Library {
    pub fn new(path: PathBuf) -> Self {
        Self {
            data: History::startup(&path)
                .or_else(|_| History::read(&path))
                .unwrap_or_default(),
            path,
            pending: Vec::new(),
        }
    }
    pub fn refresh(&mut self) {
        if self.pending.is_empty()
            && let Ok(latest) = History::read(&self.path)
        {
            self.data.recent = latest.recent;
        }
    }
    pub fn edit(&mut self, op: Change) {
        let mut replacing = matches!(&op, Change::Book(b) if self.data.find(&b.path).is_some());
        self.data.apply(op.clone());
        self.pending.retain(|p| match (&op, &p.change) {
            (Change::Clear, _) => false,
            (Change::Book(a), Change::Book(b)) if same(&a.path, &b.path) => {
                replacing = p.replacing;
                false
            }
            (_, _) => true,
        });
        self.pending.push(Pending {
            change: op,
            replacing,
        });
    }
    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }
    pub fn flush(&mut self) -> io::Result<()> {
        if !self.pending() {
            return Ok(());
        }
        #[cfg(windows)]
        let _guard = Guard::get(&self.path)?;
        let (mut merged, tmp) = History::resume(&self.path)?;
        let mut changed = false;
        for edit in &self.pending {
            let op = &edit.change;
            // Two windows may checkpoint in the opposite order to the
            // actual reading actions. Check under the lock, including retries.
            if let Change::Book(entry) = op
                && merged.find(&entry.path).map_or(edit.replacing, |saved| {
                    saved.progress_us > entry.progress_us
                })
            {
                continue;
            }
            merged.apply(op.clone());
            changed = true;
        }
        if changed {
            match atomic_at(&self.path, &tmp, &merged) {
                // Leave incomplete or unrecognised files untouched.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => atomic(&self.path, &merged)?,
                result => result?,
            }
        }
        self.data = merged;
        self.pending.clear();
        Ok(())
    }
}

#[cfg(windows)]
pub(crate) struct Guard(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl Guard {
    pub(crate) fn get(path: &Path) -> io::Result<Self> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        use windows_sys::Win32::{Foundation::*, System::Threading::*};
        let mut h = DefaultHasher::new();
        display(path).to_lowercase().hash(&mut h);
        // Keep the v0.2.x mutex namespace when both executables share one history file.
        let key: Vec<_> = format!(r"Local\rust-reader-{:016x}", h.finish())
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, key.as_ptr());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            match WaitForSingleObject(handle, 400) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
                _ => {
                    CloseHandle(handle);
                    Err(io::ErrorKind::WouldBlock.into())
                }
            }
        }
    }
}
#[cfg(windows)]
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

pub fn atomic(path: &Path, data: &impl Serialize) -> io::Result<()> {
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), now()));
    atomic_at(path, &tmp, data)
}
fn atomic_at(path: &Path, tmp: &Path, data: &impl Serialize) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(tmp)?;
    let write = (|| -> io::Result<()> {
        {
            let mut writer = io::BufWriter::new(&mut file);
            serde_json::to_writer_pretty(&mut writer, data)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, path)
    })();
    if let Err(e) = write {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }

    Ok(())
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub maximized: bool,
    pub dark: bool,
    pub epub_font: crate::epub::ReaderFont,
    #[serde(skip_serializing_if = "crate::settings::Preferences::is_default")]
    pub preferences: crate::settings::Preferences,
}
impl Config {
    pub fn read(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save_on_exit(&self, path: &Path, original: &Self) -> io::Result<()> {
        if self == original && path.try_exists()? {
            return Ok(());
        }
        #[cfg(windows)]
        let _guard = Guard::get(path)?;
        // Keep settings changed by another instance when this window only
        // moved. Reject unrelated or malformed portable files as before.
        let latest: Self = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return atomic(path, self),
            Err(e) => return Err(e),
        };
        let mut merged = self.clone();
        merged
            .preferences
            .merge(original.preferences, latest.preferences);
        if (self.dark, self.preferences.follow_system)
            == (original.dark, original.preferences.follow_system)
        {
            merged.dark = latest.dark;
            merged.preferences.follow_system = latest.preferences.follow_system;
        }
        if self.epub_font == original.epub_font {
            merged.epub_font = latest.epub_font.clone();
        }
        let geometry = |c: &Self| (c.x, c.y, c.width, c.height, c.dpi, c.maximized);
        if geometry(self) == geometry(original) {
            (
                merged.x,
                merged.y,
                merged.width,
                merged.height,
                merged.dpi,
                merged.maximized,
            ) = geometry(&latest);
        }
        if merged != latest {
            atomic(path, &merged)?;
        }
        Ok(())
    }
    pub fn place(&self, work: crate::view::Box2, dpi: u32) -> crate::view::Box2 {
        let saved = self.width >= 280 && self.height >= 200 && self.dpi >= 48;
        let s = dpi as f64 / 96.;
        let k = dpi as f64 / self.dpi.max(48) as f64;
        let w = (if saved {
            (self.width as f64 * k).round() as i32
        } else {
            (1024. * s) as i32
        })
        .max((540. * s) as i32)
        .min(work.w);
        let h = (if saved {
            (self.height as f64 * k).round() as i32
        } else {
            (860. * s) as i32
        })
        .max((390. * s) as i32)
        .min(work.h);
        let x = if saved {
            self.x
        } else {
            work.x + (work.w - w) / 2
        };
        let y = if saved {
            self.y
        } else {
            work.y + (work.h - h) / 2
        };
        // Allow the invisible resize border of a maximized-looking normal window.
        let edge = (8. * s) as i32;
        crate::view::bx(
            x.clamp(work.x - edge, work.right() - w + edge),
            y.clamp(work.y - edge, work.bottom() - h + edge),
            w,
            h,
        )
    }
}

#[cfg(test)]
mod interrupted_write_tests {
    use super::*;
    use crate::tests::Temp;
    fn example(page: usize) -> History {
        History {
            recent: vec![Entry {
                path: "book.pdf".into(),
                position: Position {
                    page,
                    ..Default::default()
                },
                ..Default::default()
            }],
        }
    }
    #[test]
    fn complete_history_write_survives_interruption_before_rename() {
        let t = Temp::new();
        let file = t.0.join("history.json");
        for page in [2, 5] {
            let previous = fs::read(&file).unwrap_or_default();
            let temp = History::staging(&file, &previous);
            atomic(&temp, &example(page)).unwrap();
            let lib = Library::new(file.clone());
            assert_eq!(lib.data.recent[0].position.page, page);
            assert!(!temp.exists());
            assert_eq!(History::read(&file).unwrap().recent[0].position.page, page);
        }
    }
    #[test]
    fn interrupted_write_cannot_rollback_a_clear_or_load_partial_json() {
        let t = Temp::new();
        let file = t.0.join("history.json");
        atomic(&file, &example(3)).unwrap();
        let stale = History::staging(&file, &fs::read(&file).unwrap());
        atomic(&stale, &example(4)).unwrap();
        atomic(&file, &History::default()).unwrap();
        let incomplete = History::staging(&file, &fs::read(&file).unwrap());
        fs::write(&incomplete, b"{\n  \"recent\": [{").unwrap();
        let mut lib = Library::new(file.clone());
        assert!(lib.data.recent.is_empty());
        lib.edit(Change::Book(example(6).recent.remove(0)));
        lib.flush().unwrap();
        assert_eq!(History::read(&file).unwrap().recent[0].position.page, 6);
        assert_eq!(fs::read(&incomplete).unwrap(), b"{\n  \"recent\": [{");
        assert!(stale.exists());
    }
}
