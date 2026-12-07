//! WinDirStat Rust: a Rust + FLTK port of WinDirStat.Net (core parity).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bindings;

mod format;

mod model;

mod scan;

mod settings;

mod shell;

mod treemap;

mod ui;

fn main() {
    let initial_path = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from);
    ui::run(initial_path);
}
