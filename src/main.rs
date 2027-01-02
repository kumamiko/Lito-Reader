#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]
mod app;
mod bookmarks;
mod css;
mod draw;
mod epub;
mod find;
#[cfg(any(windows, test))]
mod font_dialog;
mod history;
mod layout_menu;
#[cfg(any(windows, test))]
mod motion;
mod pdf;
mod picture;
mod preview;
mod publication;
mod raster;
mod selection;
mod settings;
mod settings_ui;
#[cfg(any(windows, test))]
mod shortcuts;
mod tooltip;
mod typeface;
mod ui;
mod view;
#[cfg(windows)]
mod win;
#[cfg(windows)]
fn main() {
    win::run()
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Lito Reader targets Windows. Use cargo test to run portable checks.");
}
#[cfg(test)]
mod tests;
