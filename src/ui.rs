//! FLTK user interface: menu, toolbar, tree/extension tables and treemap.

use crate::bindings;
use crate::format;
use crate::model::{self, FileTree, NodeId, NodeKind, SortCol};
use crate::scan::{self, Msg};
use crate::settings::Settings;
use crate::shell;
use crate::treemap::{self, TreemapCache};
use fltk::app::{self, Sender};
use fltk::button::Button;
use fltk::dialog::{self, FileDialog, FileDialogType};
use fltk::draw;
use fltk::enums::{
    Align, Color, Event, Font, FrameType, Key, Shortcut,
};
use fltk::menu::{Choice, MenuBar, MenuFlag};
use fltk::misc::Progress;
use fltk::output::Output;
use fltk::prelude::*;
use fltk::table::{TableContext, TableRow};
use fltk::widget::Widget;
use fltk::window::Window;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const MENU_FREE: &str = "&Options/Show &Free Space";
const MENU_UNKNOWN: &str = "&Options/Show &Unknown Space";
const MENU_TOTAL: &str = "&Options/Show &Total Space";
const MENU_TYPES: &str = "&Options/Show File &Types";
const MENU_TREEMAP: &str = "&Options/Show &Treemap";
const MENU_TOOLBAR: &str = "&Options/Show &Toolbar";
const MENU_STATUSBAR: &str = "&Options/Show &Status Bar";

fn sel_bg() -> Color {
    Color::from_rgb(0, 120, 215)
}

fn header_bg() -> Color {
    Color::from_rgb(240, 240, 240)
}

fn grid_color() -> Color {
    Color::from_rgb(222, 222, 222)
}

fn row_bg() -> Color {
    Color::from_rgb(252, 252, 252)
}

fn pseudo_bg() -> Color {
    Color::from_rgb(246, 246, 230)
}

#[derive(Clone)]
struct Widgets {
    win: Window,
    menu: MenuBar,
    open_btn: Button,
    reload_btn: Button,
    drive_choice: Choice,
    tree_table: TableRow,
    ext_table: TableRow,
    treemap: Widget,
    status: Output,
    progress: Progress,
    sender: Sender<Msg>,
}

struct App {
    tree: FileTree,
    settings: Settings,
    drives: Vec<PathBuf>,
    selected: Option<NodeId>,
    selected_ext: Option<usize>,
    scanning: bool,
    status: String,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    treemap: TreemapCache,
    marquee: f64,
    /// Path currently being scanned (for the title / progress display).
    scan_path: Option<PathBuf>,
    /// Approximate number of bytes the scan is expected to cover. Zero when
    /// unknown (folder scans), which switches the progress bar to a marquee.
    scan_total: u64,
    /// Bytes reported by the most recent progress message.
    scan_bytes: u64,
    /// Node to select once the next scan finishes (from the CLI argument).
    pending_select: Option<PathBuf>,
}

impl App {
    /// Save settings, logging (rather than propagating) a write failure.
    fn persist_settings(&self) {
        if let Err(err) = self.settings.save() {
            eprintln!("warning: {err:#}");
        }
    }
}

pub fn run(initial_path: Option<PathBuf>) {
    let fltk_app = app::App::default().with_scheme(app::Scheme::Gtk);

    let settings = Settings::load();
    let drives = list_drives();

    let mut arg_error = None;
    let (start_path, pending_select) = match initial_path {
        Some(raw) => {
            if raw.is_dir() {
                (raw.clone(), Some(raw))
            } else if raw.is_file() {
                let parent = raw
                    .parent()
                    .map(|path| path.to_path_buf())
                    .unwrap_or_else(|| settings.start_path());
                (parent, Some(raw))
            } else {
                arg_error = Some(format!(
                    "Path not found:\n{}",
                    raw.display()
                ));
                (settings.start_path(), None)
            }
        }
        None => (settings.start_path(), None),
    };

    let (sender, receiver) = app::channel::<Msg>();

    let state = Rc::new(RefCell::new(App {
        tree: FileTree::empty(),
        settings,
        drives,
        selected: None,
        selected_ext: None,
        scanning: false,
        status: "Ready. Open a folder or pick a drive.".to_string(),
        generation: 0,
        cancel: None,
        treemap: TreemapCache::default(),
        marquee: 0.0,
        scan_path: None,
        scan_total: 0,
        scan_bytes: 0,
        pending_select,
    }));

    let (win_w, win_h, win_x, win_y) = {
        let a = state.borrow();
        let (wx, wy, sw, sh) = app::screen_work_area(0);
        let max_w = (sw - 20).max(400);
        let max_h = (sh - 20).max(300);
        let w = a.settings.window_w.min(max_w).max(400);
        let h = a.settings.window_h.min(max_h).max(300);
        let x = wx + (sw - w) / 2;
        let y = wy + (sh - h) / 2;
        (w, h, x, y)
    };

    let mut win =
        Window::new(win_x, win_y, win_w, win_h, "WinDirStat Rust");
    win.set_color(Color::from_rgb(245, 245, 245));
    win.make_resizable(true);
    win.size_range(640, 400, 0, 0);

    let menu = MenuBar::new(0, 0, win_w, 24, "");
    let open_btn = Button::new(0, 0, 10, 10, "Open...");
    let reload_btn = Button::new(0, 0, 10, 10, "Reload");
    let mut drive_choice = Choice::new(0, 0, 10, 10, "");
    {
        let a = state.borrow();
        for drive in &a.drives {
            let label = drive
                .display()
                .to_string()
                .replace('\\', "\\\\");
            drive_choice.add_choice(&label);
        }
        let current = a
            .drives
            .iter()
            .position(|d| start_path.starts_with(d))
            .unwrap_or(0);
        drive_choice.set_value(current as i32);
    }

    let tree_table = TableRow::new(0, 0, 10, 10, "");
    let tree_group = tree_table.clone();
    tree_group.end();
    let ext_table = TableRow::new(0, 0, 10, 10, "");
    let ext_group = ext_table.clone();
    ext_group.end();
    let treemap_widget = Widget::new(0, 0, 10, 10, None);
    let status = Output::new(0, 0, 10, 10, "");
    let progress = Progress::new(0, 0, 10, 10, "");

    win.end();

    let widgets = Widgets {
        win: win.clone(),
        menu,
        open_btn,
        reload_btn,
        drive_choice,
        tree_table,
        ext_table,
        treemap: treemap_widget,
        status,
        progress,
        sender,
    };

    setup_widgets(&state, &widgets);
    wire(&state, &widgets);
    layout(&state, &widgets, win_w, win_h);

    win.show();
    win.maximize();

    if let Some(message) = arg_error {
        dialog::alert_default(&message);
    }

    start_timer(state.clone(), widgets.clone(), receiver);
    start_scan(&state, &widgets, start_path);

    while fltk_app.wait() {}
}

fn setup_widgets(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let mut tree = w.tree_table.clone();
    tree.set_cols(6);
    tree.set_col_header(true);
    tree.set_col_header_height(22);
    tree.set_row_height_all(20);
    tree.set_col_resize(false);
    tree.set_frame(FrameType::DownBox);
    tree.set_color(Color::White);
    tree.set_selection_color(sel_bg());

    let mut ext = w.ext_table.clone();
    ext.set_cols(5);
    ext.set_col_header(true);
    ext.set_col_header_height(22);
    ext.set_row_height_all(20);
    ext.set_col_resize(false);
    ext.set_frame(FrameType::DownBox);
    ext.set_color(Color::White);
    ext.set_selection_color(sel_bg());

    let mut status = w.status.clone();
    status.set_frame(FrameType::FlatBox);
    status.set_color(Color::from_rgb(240, 240, 240));
    status.set_text_color(Color::from_rgb(30, 30, 30));
    status.set_text_size(12);
    status.set_value("Ready.");

    let mut progress = w.progress.clone();
    progress.set_minimum(0.0);
    progress.set_maximum(100.0);
    progress.set_value(0.0);
    progress.set_label("");
    progress.hide();

    let mut tm = w.treemap.clone();
    tm.set_frame(FrameType::DownBox);
    tm.set_color(Color::from_rgb(160, 160, 160));

    let mut open = w.open_btn.clone();
    open.set_label_size(12);
    let mut reload = w.reload_btn.clone();
    reload.set_label_size(12);

    let _ = state;
}

fn wire(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    // ---- Tree table -----------------------------------------------------
    {
        let mut table = w.tree_table.clone();
        table.draw_cell({
            let state = state.clone();
            move |_t, ctx, row, col, x, y, cw, ch| {
                let a = state.borrow();
                draw_tree_cell(&a, ctx, row, col, x, y, cw, ch);
            }
        });
        table.set_callback({
            let state = state.clone();
            let widgets = w.clone();
            move |table| {
                let ctx = table.callback_context();
                match ctx {
                    TableContext::ColHeader => {
                        if app::event() == Event::Released {
                            sort_by(
                                &state,
                                &widgets,
                                table.callback_col(),
                            );
                        }
                    }
                    TableContext::Cell => {
                        let row = table.callback_row();
                        if row < 0 {
                            return;
                        }
                        match app::event() {
                            Event::Push => {
                                if app::event_clicks() {
                                    activate_row(
                                        &state, &widgets, row,
                                    );
                                }
                            }
                            Event::Released => {
                                select_row(&state, &widgets, row)
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    // ---- Extension table ------------------------------------------------
    {
        let mut table = w.ext_table.clone();
        table.draw_cell({
            let state = state.clone();
            move |_t, ctx, row, col, x, y, cw, ch| {
                let a = state.borrow();
                draw_ext_cell(&a, ctx, row, col, x, y, cw, ch);
            }
        });
        table.set_callback({
            let state = state.clone();
            let widgets = w.clone();
            move |table| {
                if table.callback_context() != TableContext::Cell {
                    return;
                }
                if app::event() != Event::Released {
                    return;
                }
                let row = table.callback_row();
                if row < 0 {
                    return;
                }
                let ext_idx = {
                    let a = state.borrow();
                    a.tree
                        .ext_order
                        .get(row as usize)
                        .copied()
                };
                if let Some(idx) = ext_idx {
                    {
                        let mut a = state.borrow_mut();
                        a.selected_ext = Some(idx);
                    }
                    refresh_status(&state, &widgets);
                    widgets.ext_table.clone().redraw();
                    widgets.tree_table.clone().redraw();
                }
            }
        });
    }

    // ---- Treemap --------------------------------------------------------
    {
        let mut tm = w.treemap.clone();
        tm.draw({
            let state = state.clone();
            move |widget| {
                let (x, y, ww, hh) =
                    (widget.x(), widget.y(), widget.w(), widget.h());
                draw::draw_rect_fill(
                    x,
                    y,
                    ww,
                    hh,
                    Color::from_rgb(160, 160, 160),
                );
                if ww <= 2 || hh <= 2 {
                    return;
                }
                let mut a = state.borrow_mut();
                if a.treemap.dirty
                    || a.treemap.width != ww
                    || a.treemap.height != hh
                {
                    let show_free = a.settings.show_free;
                    let show_unknown = a.settings.show_unknown;
                    let rects = treemap::build_sized(
                        &a.tree,
                        ww,
                        hh,
                        show_free,
                        show_unknown,
                    );
                    a.treemap.rects = rects;
                    a.treemap.width = ww;
                    a.treemap.height = hh;
                    a.treemap.dirty = false;
                }
                for r in &a.treemap.rects {
                    if r.w > 0 && r.h > 0 {
                        draw::draw_rect_fill(
                            x + r.x,
                            y + r.y,
                            r.w,
                            r.h,
                            Color::from_rgb(
                                r.color.0, r.color.1, r.color.2,
                            ),
                        );
                    }
                }
                draw::set_draw_color(Color::from_rgb(120, 120, 120));
                draw::draw_rect(x, y, ww, hh);
            }
        });
        tm.handle({
            let state = state.clone();
            let widgets = w.clone();
            move |widget, event| {
                if event != Event::Push {
                    return false;
                }
                let mx = app::event_x() - widget.x();
                let my = app::event_y() - widget.y();
                let hit = {
                    let a = state.borrow();
                    a.treemap
                        .rects
                        .iter()
                        .rev()
                        .find(|r| {
                            mx >= r.x
                                && mx < r.x + r.w
                                && my >= r.y
                                && my < r.y + r.h
                        })
                        .map(|r| r.node)
                };
                let Some(id) = hit else {
                    return false;
                };
                {
                    let mut a = state.borrow_mut();
                    a.selected = Some(id);
                    let show_free = a.settings.show_free;
                    let show_unknown = a.settings.show_unknown;
                    a.tree
                        .expand_to(id, show_free, show_unknown);
                }
                sync_tables(&state, &widgets);
                scroll_to_selected(&state, &widgets);
                true
            }
        });
    }

    // ---- Toolbar --------------------------------------------------------
    {
        let mut open = w.open_btn.clone();
        open.set_callback({
            let state = state.clone();
            let widgets = w.clone();
            move |_| open_folder(&state, &widgets)
        });
        let mut reload_btn = w.reload_btn.clone();
        reload_btn.set_callback({
            let state = state.clone();
            let widgets = w.clone();
            move |_| reload(&state, &widgets)
        });
        let mut choice = w.drive_choice.clone();
        choice.set_callback({
            let state = state.clone();
            let widgets = w.clone();
            move |choice| {
                let index = choice.value();
                if index < 0 {
                    return;
                }
                let path = {
                    let a = state.borrow();
                    a.drives.get(index as usize).cloned()
                };
                if let Some(path) = path {
                    start_scan(&state, &widgets, path);
                }
            }
        });
    }

    // ---- Menus ----------------------------------------------------------
    {
        let mut menu = w.menu.clone();

        menu.add(
            "&File/&Open Folder...",
            Shortcut::Ctrl | Shortcut::from_char('o'),
            MenuFlag::Normal,
            {
                let state = state.clone();
                let widgets = w.clone();
                move |_| open_folder(&state, &widgets)
            },
        );
        menu.add(
            "&File/&Reload",
            Shortcut::from_key(Key::F5),
            MenuFlag::Normal,
            {
                let state = state.clone();
                let widgets = w.clone();
                move |_| reload(&state, &widgets)
            },
        );
        menu.add(
            "&File/&Close",
            Shortcut::None,
            MenuFlag::Normal,
            {
                let state = state.clone();
                let widgets = w.clone();
                move |_| close_tree(&state, &widgets)
            },
        );
        menu.add(
            "&File/&Exit",
            Shortcut::Ctrl | Shortcut::from_char('q'),
            MenuFlag::Normal,
            {
                let state = state.clone();
                move |_| {
                    {
                        let mut a = state.borrow_mut();
                        a.persist_settings();
                        if let Some(c) = a.cancel.take() {
                            c.store(true, Ordering::Relaxed);
                        }
                    }
                    app::quit();
                }
            },
        );

        menu.add(
            "&Edit/&Copy Path",
            Shortcut::Ctrl | Shortcut::from_char('c'),
            MenuFlag::Normal,
            {
                let state = state.clone();
                move |_| copy_path(&state)
            },
        );
        menu.add(
            "&Edit/&Explore Containing Folder",
            Shortcut::None,
            MenuFlag::Normal,
            {
                let state = state.clone();
                move |_| reveal_selected(&state)
            },
        );
        menu.add(
            "&Edit/Delete to &Recycle Bin",
            Shortcut::from_key(Key::Delete),
            MenuFlag::Normal,
            {
                let state = state.clone();
                let widgets = w.clone();
                move |_| delete_selected(&state, &widgets, true)
            },
        );
        menu.add(
            "&Edit/Delete &Permanently",
            Shortcut::None,
            MenuFlag::Normal,
            {
                let state = state.clone();
                let widgets = w.clone();
                move |_| delete_selected(&state, &widgets, false)
            },
        );
        menu.add(
            "&Edit/&Properties",
            Shortcut::None,
            MenuFlag::Normal,
            {
                let state = state.clone();
                move |_| properties_selected(&state)
            },
        );

        menu.add(MENU_FREE, Shortcut::None, MenuFlag::Toggle, {
            let state = state.clone();
            let widgets = w.clone();
            move |_| {
                toggle_option(&state, &widgets, OptionKind::Free)
            }
        });
        menu.add(MENU_UNKNOWN, Shortcut::None, MenuFlag::Toggle, {
            let state = state.clone();
            let widgets = w.clone();
            move |_| {
                toggle_option(&state, &widgets, OptionKind::Unknown)
            }
        });
        menu.add(MENU_TOTAL, Shortcut::None, MenuFlag::Toggle, {
            let state = state.clone();
            let widgets = w.clone();
            move |_| {
                toggle_option(&state, &widgets, OptionKind::Total)
            }
        });
        menu.add(MENU_TYPES, Shortcut::None, MenuFlag::Toggle, {
            let state = state.clone();
            let widgets = w.clone();
            move |_| {
                toggle_option(
                    &state,
                    &widgets,
                    OptionKind::FileTypes,
                )
            }
        });
        menu.add(MENU_TREEMAP, Shortcut::None, MenuFlag::Toggle, {
            let state = state.clone();
            let widgets = w.clone();
            move |_| {
                toggle_option(&state, &widgets, OptionKind::Treemap)
            }
        });
        menu.add(MENU_TOOLBAR, Shortcut::None, MenuFlag::Toggle, {
            let state = state.clone();
            let widgets = w.clone();
            move |_| {
                toggle_option(&state, &widgets, OptionKind::Toolbar)
            }
        });
        menu.add(
            MENU_STATUSBAR,
            Shortcut::None,
            MenuFlag::Toggle,
            {
                let state = state.clone();
                let widgets = w.clone();
                move |_| {
                    toggle_option(
                        &state,
                        &widgets,
                        OptionKind::StatusBar,
                    )
                }
            },
        );

        menu.add("&Help/&About", Shortcut::None, MenuFlag::Normal, {
            move |_| {
                dialog::message_default(
                    "WinDirStat Rust\n\nA Rust + FLTK port of WinDirStat.Net.\n\nTreemap layout is based on the KDirStat algorithm.",
                );
            }
        });
    }

    // ---- Window ---------------------------------------------------------
    {
        let state = state.clone();
        let widgets = w.clone();
        w.win.clone().resize_callback(
            move |_win, _x, _y, ww, hh| {
                layout(&state, &widgets, ww, hh);
            },
        );
    }
    {
        let state = state.clone();
        w.win.clone().set_callback(move |win| {
            {
                let mut a = state.borrow_mut();
                a.settings.window_w = win.w();
                a.settings.window_h = win.h();
                a.persist_settings();
                if let Some(c) = a.cancel.take() {
                    c.store(true, Ordering::Relaxed);
                }
            }
            app::quit();
        });
    }

    refresh_menus(state, w);
}

fn list_drives() -> Vec<PathBuf> {
    let mut drives: Vec<PathBuf> = Vec::new();
    let mask = bindings::logical_drives().unwrap_or(0);
    for bit in 0..26u32 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root = format!("{}:\\", letter);
        let path = PathBuf::from(&root);
        // `GetDriveTypeW` returns 1 for a letter with no mounted volume.
        if bindings::drive_type(&path) == bindings::DRIVE_NO_ROOT_DIR
        {
            continue;
        }
        drives.push(path);
    }
    drives.sort();
    drives.dedup();
    if drives.is_empty() {
        drives.push(PathBuf::from("C:\\"));
    }
    drives
}

fn layout(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    ww: i32,
    hh: i32,
) {
    let (show_toolbar, show_statusbar, show_ext, show_tm, scanning) = {
        let a = state.borrow();
        (
            a.settings.show_toolbar,
            a.settings.show_statusbar,
            a.settings.show_file_types,
            a.settings.show_treemap,
            a.scanning,
        )
    };
    // Keep the progress bar visible during a scan even when the user has
    // hidden the status bar, then restore their preference once it finishes.
    let show_status = show_statusbar || scanning;

    let menu_h = 24;
    let mut menu = w.menu.clone();
    menu.resize(0, 0, ww, menu_h);

    let toolbar_h = if show_toolbar { 34 } else { 0 };
    let ty = menu_h + 4;
    let mut open = w.open_btn.clone();
    let mut reload = w.reload_btn.clone();
    let mut choice = w.drive_choice.clone();
    open.resize(6, ty, 96, 26);
    reload.resize(108, ty, 96, 26);
    choice.resize(220, ty, 160, 26);
    if show_toolbar {
        open.show();
        reload.show();
        choice.show();
    } else {
        open.hide();
        reload.hide();
        choice.hide();
    }

    let status_h = if show_status { 22 } else { 0 };
    let top = menu_h + toolbar_h;
    let bottom = hh - status_h;
    let content_h = (bottom - top).max(1);
    let tm_h = if show_tm { content_h * 2 / 5 } else { 0 };
    let split_y = if show_tm { 4 } else { 0 };
    let upper_h = (content_h - tm_h - split_y).max(1);
    let ext_w = if show_ext {
        (ww * 2 / 7).clamp(180, (ww / 2).max(180))
    } else {
        0
    };
    let split_x = if show_ext { 4 } else { 0 };
    let tree_w = (ww - ext_w - split_x).max(1);

    let mut tree = w.tree_table.clone();
    tree.resize(0, top, tree_w, upper_h);

    let mut ext = w.ext_table.clone();
    if show_ext {
        ext.resize(tree_w + split_x, top, ext_w, upper_h);
        ext.show();
    } else {
        ext.hide();
    }

    let mut tm = w.treemap.clone();
    if show_tm {
        tm.resize(0, top + upper_h + split_y, ww, tm_h);
        tm.show();
    } else {
        tm.hide();
    }

    let mut status = w.status.clone();
    let mut progress = w.progress.clone();
    status.resize(0, bottom, ww, status_h);
    progress.resize((ww - 220).max(0), bottom + 3, 216, 16);
    if show_status {
        status.show();
        if scanning {
            progress.show();
        } else {
            progress.hide();
        }
    } else {
        status.hide();
        progress.hide();
    }

    set_tree_widths(&mut tree, tree_w);
    if show_ext {
        set_ext_widths(&mut ext, ext_w);
    }
}

fn set_tree_widths(
    table: &mut TableRow,
    total: i32,
) {
    let name = (total - 444 - 18).max(120);
    table.set_col_width(0, name);
    table.set_col_width(1, 90);
    table.set_col_width(2, 64);
    table.set_col_width(3, 74);
    table.set_col_width(4, 76);
    table.set_col_width(5, 140);
}

fn set_ext_widths(
    table: &mut TableRow,
    total: i32,
) {
    let ext = (total - 248 - 18).max(60);
    table.set_col_width(0, ext);
    table.set_col_width(1, 44);
    table.set_col_width(2, 84);
    table.set_col_width(3, 56);
    table.set_col_width(4, 64);
}

#[allow(clippy::too_many_arguments)]
fn draw_tree_cell(
    app: &App,
    ctx: TableContext,
    row: i32,
    col: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    if ctx == TableContext::ColHeader {
        draw::draw_rect_fill(x, y, w, h, header_bg());
        draw::set_draw_color(grid_color());
        draw::draw_line(x, y + h - 1, x + w, y + h - 1);
        if (0..6).contains(&col) {
            let labels = [
                "Name", "Size", "%", "Files", "Subdirs", "Modified",
            ];
            let mut text = labels[col as usize].to_string();
            if app.tree.sort_col == SortCol::from_index(col) {
                text.push_str(if app.tree.sort_asc {
                    " ^"
                } else {
                    " v"
                });
            }
            draw::set_draw_color(Color::from_rgb(40, 40, 40));
            draw::set_font(Font::HelveticaBold, 12);
            draw::draw_text2(
                &text,
                x + 6,
                y,
                (w - 10).max(0),
                h,
                Align::Left,
            );
        }
        return;
    }
    if ctx != TableContext::Cell {
        return;
    }
    let id = match app.tree.visible.get(row as usize) {
        Some(&id) => id,
        None => return,
    };
    let node = app.tree.node(id);
    let selected = app.selected == Some(id);
    let bg = if selected {
        sel_bg()
    } else if node.is_pseudo() {
        pseudo_bg()
    } else {
        row_bg()
    };
    draw::draw_rect_fill(x, y, w, h, bg);
    draw::set_draw_color(grid_color());
    draw::draw_line(x, y + h - 1, x + w, y + h - 1);

    draw::set_draw_color(if selected {
        Color::White
    } else {
        Color::Black
    });
    draw::set_font(
        if node.is_dir() {
            Font::HelveticaBold
        } else {
            Font::Helvetica
        },
        12,
    );
    draw::push_clip(x, y, w, h);
    match col {
        0 => {
            let indent = (node.depth as i32 - 1).max(0) * 14;
            let mut tx = x + 4 + indent;
            if node.is_dir() {
                let glyph = if node.children.is_empty() {
                    " "
                } else if node.expanded {
                    "v"
                } else {
                    ">"
                };
                draw::draw_text(glyph, tx, y + h / 2 + 4);
            }
            tx += 14;
            let tw = (x + w - tx - 4).max(0);
            draw::draw_text2(
                node.name.as_ref(),
                tx,
                y,
                tw,
                h,
                Align::Left,
            );
        }
        1 => draw::draw_text2(
            &format::bytes(node.size),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        2 => draw::draw_text2(
            &format::percent(app.tree.percent(id)),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        3 => draw::draw_text2(
            &format::count(node.file_count),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        4 => draw::draw_text2(
            &format::count(node.dir_count),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        5 => draw::draw_text2(
            &format::time(node.modified),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Left,
        ),
        _ => {}
    }
    draw::pop_clip();
}

#[allow(clippy::too_many_arguments)]
fn draw_ext_cell(
    app: &App,
    ctx: TableContext,
    row: i32,
    col: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    if ctx == TableContext::ColHeader {
        draw::draw_rect_fill(x, y, w, h, header_bg());
        draw::set_draw_color(grid_color());
        draw::draw_line(x, y + h - 1, x + w, y + h - 1);
        if (0..5).contains(&col) {
            let labels =
                ["Extension", "Color", "Bytes", "%", "Files"];
            draw::set_draw_color(Color::from_rgb(40, 40, 40));
            draw::set_font(Font::HelveticaBold, 12);
            draw::draw_text2(
                labels[col as usize],
                x + 6,
                y,
                (w - 10).max(0),
                h,
                Align::Left,
            );
        }
        return;
    }
    if ctx != TableContext::Cell {
        return;
    }
    let ext_idx = match app.tree.ext_order.get(row as usize) {
        Some(&idx) => idx,
        None => return,
    };
    let ext = &app.tree.extensions[ext_idx];
    let selected = app.selected_ext == Some(ext_idx);
    let bg = if selected { sel_bg() } else { row_bg() };
    draw::draw_rect_fill(x, y, w, h, bg);
    draw::set_draw_color(grid_color());
    draw::draw_line(x, y + h - 1, x + w, y + h - 1);
    draw::set_draw_color(if selected {
        Color::White
    } else {
        Color::Black
    });
    draw::set_font(Font::Helvetica, 12);
    draw::push_clip(x, y, w, h);
    match col {
        0 => draw::draw_text2(
            &ext.name,
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Left,
        ),
        1 => {
            if w > 12 && h > 8 {
                let color = Color::from_rgb(
                    ext.color.0,
                    ext.color.1,
                    ext.color.2,
                );
                draw::draw_rect_fill(
                    x + 6,
                    y + 4,
                    w - 12,
                    h - 8,
                    color,
                );
                draw::draw_rect_with_color(
                    x + 6,
                    y + 4,
                    w - 12,
                    h - 8,
                    Color::Black,
                );
            }
        }
        2 => draw::draw_text2(
            &format::bytes(ext.size),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        3 => draw::draw_text2(
            &format::percent(app.tree.ext_percent(ext_idx)),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        4 => draw::draw_text2(
            &format::count(ext.files),
            x + 4,
            y,
            (w - 8).max(0),
            h,
            Align::Right,
        ),
        _ => {}
    }
    draw::pop_clip();
}

fn sync_tables(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let (tree_rows, ext_rows) = {
        let a = state.borrow();
        (a.tree.visible.len() as i32, a.tree.ext_order.len() as i32)
    };
    let mut tree = w.tree_table.clone();
    tree.set_rows(tree_rows);
    tree.redraw();
    let mut ext = w.ext_table.clone();
    ext.set_rows(ext_rows);
    ext.redraw();
    let mut tm = w.treemap.clone();
    tm.redraw();
    refresh_status(state, w);
}

fn refresh_status(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let (text, title) = {
        let a = state.borrow();
        let root = a.tree.root_path.display().to_string();
        let text = if a.scanning {
            a.status.clone()
        } else if a.tree.loaded {
            let root_node = a.tree.node(a.tree.root);
            let mut text = format!(
                "{}: {} files, {} folders, {}",
                root,
                format::count(root_node.file_count),
                format::count(root_node.dir_count),
                format::bytes(a.tree.used_size)
            );
            if a.tree.is_drive_root && a.tree.free_size > 0 {
                text.push_str(&format!(
                    "    |    Free: {}",
                    format::bytes(a.tree.free_size)
                ));
            }
            if let Some(id) = a.selected {
                if id != a.tree.root {
                    let node = a.tree.node(id);
                    text.push_str(&format!(
                        "    |    {}  ({})",
                        node.name,
                        format::bytes(node.size)
                    ));
                }
            }
            text
        } else {
            a.status.clone()
        };
        let title = if a.scanning {
            match &a.scan_path {
                Some(path) => format!(
                    "WinDirStat Rust - Scanning {}",
                    path.display()
                ),
                None => "WinDirStat Rust - Scanning".to_string(),
            }
        } else if root.is_empty() {
            "WinDirStat Rust".to_string()
        } else {
            format!("WinDirStat Rust - {}", root)
        };
        (text, title)
    };
    let mut status = w.status.clone();
    status.set_value(&text);
    let mut win = w.win.clone();
    win.set_label(&title);
}

fn refresh_menus(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let (free, unknown, total, types, treemap, toolbar, statusbar) = {
        let a = state.borrow();
        (
            a.settings.show_free,
            a.settings.show_unknown,
            a.settings.show_total,
            a.settings.show_file_types,
            a.settings.show_treemap,
            a.settings.show_toolbar,
            a.settings.show_statusbar,
        )
    };
    let mut menu = w.menu.clone();
    set_toggle(&mut menu, MENU_FREE, free);
    set_toggle(&mut menu, MENU_UNKNOWN, unknown);
    set_toggle(&mut menu, MENU_TOTAL, total);
    set_toggle(&mut menu, MENU_TYPES, types);
    set_toggle(&mut menu, MENU_TREEMAP, treemap);
    set_toggle(&mut menu, MENU_TOOLBAR, toolbar);
    set_toggle(&mut menu, MENU_STATUSBAR, statusbar);
}

fn set_toggle(
    menu: &mut MenuBar,
    name: &str,
    on: bool,
) {
    if let Some(mut item) = menu.find_item(name) {
        if on {
            item.set();
        } else {
            item.clear();
        }
    }
}

fn start_timer(
    state: Rc<RefCell<App>>,
    w: Widgets,
    receiver: app::Receiver<Msg>,
) {
    app::add_timeout3(0.05, move |handle| {
        let mut any = false;
        while let Some(msg) = receiver.recv() {
            handle_msg(&state, &w, msg);
            any = true;
        }
        {
            let mut a = state.borrow_mut();
            if a.scanning {
                let mut progress = w.progress.clone();
                if a.scan_total > 0 {
                    let pct = (a.scan_bytes as f64
                        / a.scan_total as f64
                        * 100.0)
                        .clamp(0.0, 100.0);
                    progress.set_value(pct);
                    progress.set_label(&format!("{:.0}%", pct));
                } else {
                    a.marquee += 8.0;
                    if a.marquee > 100.0 {
                        a.marquee = 0.0;
                    }
                    progress.set_value(a.marquee);
                    progress.set_label("Scanning");
                }
            }
        }
        if any {
            sync_tables(&state, &w);
        }
        app::repeat_timeout3(0.05, handle);
    });
}

fn handle_msg(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    msg: Msg,
) {
    match msg {
        Msg::Progress {
            generation,
            files,
            dirs,
            bytes,
            total,
            path,
        } => {
            let mut a = state.borrow_mut();
            if generation != a.generation || !a.scanning {
                return;
            }
            a.scan_total = total;
            a.scan_bytes = bytes;
            let percent = if a.scan_total > 0 {
                format!(
                    " ({:.0}%)",
                    (bytes as f64 / a.scan_total as f64 * 100.0)
                        .clamp(0.0, 100.0)
                )
            } else {
                String::new()
            };
            a.status = format!(
                "Scanning... {} files, {} folders, {}{}    {}",
                format::count(files),
                format::count(dirs),
                format::bytes(bytes),
                percent,
                path
            );
        }
        Msg::Done { generation, result } => {
            let current = {
                let a = state.borrow();
                a.generation == generation
            };
            if !current {
                return;
            }
            match *result {
                Ok(tree) => install_tree(state, w, tree),
                Err(err) => {
                    let message = format!("{err:#}");
                    {
                        let mut a = state.borrow_mut();
                        a.scanning = false;
                        a.cancel = None;
                        a.scan_path = None;
                        a.scan_total = 0;
                        a.scan_bytes = 0;
                        a.status = message.clone();
                    }
                    w.progress.clone().hide();
                    if message != "Scan cancelled" {
                        dialog::alert_default(&message);
                    }
                    sync_tables(state, w);
                }
            }
        }
    }
}

fn install_tree(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    mut tree: FileTree,
) {
    {
        let mut a = state.borrow_mut();
        // The scan thread sorted with the settings captured when the scan
        // started, and sorting is disabled while the tree is empty, so the
        // result is already in the requested order.
        let show_free = a.settings.show_free;
        let show_unknown = a.settings.show_unknown;
        tree.rebuild_visible(show_free, show_unknown);
        let pending = a.pending_select.take();
        let mut selected = tree.root;
        if let Some(path) = pending {
            if let Some(id) = tree.find_by_path(&path) {
                tree.expand_to(id, show_free, show_unknown);
                selected = id;
            }
        }
        a.tree = tree;
        a.selected = Some(selected);
        a.selected_ext = None;
        {
            let node = a.tree.node(selected);
            if node.kind == NodeKind::File
                && node.ext_idx < a.tree.extensions.len()
            {
                a.selected_ext = Some(node.ext_idx);
            }
        }
        a.scanning = false;
        a.cancel = None;
        a.scan_path = None;
        a.scan_total = 0;
        a.scan_bytes = 0;
        a.treemap.dirty = true;
        a.status = String::new();
    }
    w.progress.clone().hide();
    sync_tables(state, w);
    scroll_to_selected(state, w);
    layout(state, w, w.win.w(), w.win.h());
}

fn start_scan(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    path: PathBuf,
) {
    let (generation, cancel) = {
        let mut a = state.borrow_mut();
        if let Some(old) = a.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        a.generation += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        a.cancel = Some(cancel.clone());
        a.scanning = true;
        a.marquee = 0.0;
        a.scan_bytes = 0;
        a.scan_path = Some(path.clone());
        a.status = format!("Scanning {}...", path.display());
        let is_drive = model::is_drive_root(&path);
        a.scan_total = 0;
        if is_drive {
            a.settings.selected_drive =
                Some(path.display().to_string());
            a.settings.selected_folder = None;
        } else {
            a.settings.selected_folder =
                Some(path.display().to_string());
        }
        a.persist_settings();
        (a.generation, cancel)
    };

    let index = {
        let a = state.borrow();
        a.drives
            .iter()
            .position(|drive| path.starts_with(drive))
    };
    if let Some(index) = index {
        w.drive_choice
            .clone()
            .set_value(index as i32);
    }

    w.progress.clone().set_value(0.0);
    w.progress.clone().set_label("");
    refresh_status(state, w);
    layout(state, w, w.win.w(), w.win.h());
    let options = {
        let a = state.borrow();
        scan::ScanOptions {
            sort_col: SortCol::from_key(&a.settings.sort_col),
            sort_asc: a.settings.sort_asc,
            show_free: a.settings.show_free,
            show_unknown: a.settings.show_unknown,
        }
    };
    scan::spawn_scan(path, generation, w.sender, cancel, options);
}

fn open_folder(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let start = {
        let a = state.borrow();
        a.tree.root_path.clone()
    };
    let start_dir = if start.is_dir() {
        start
    } else {
        PathBuf::from("C:\\")
    };
    let mut dialog = FileDialog::new(FileDialogType::BrowseDir);
    let _ = dialog.set_directory(&start_dir.display().to_string());
    dialog.show();
    let path = dialog.filename();
    if path.is_dir() {
        start_scan(state, w, path);
    }
}

fn reload(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let path = {
        let a = state.borrow();
        a.tree.root_path.clone()
    };
    if !path.as_os_str().is_empty() {
        start_scan(state, w, path);
    }
}

fn close_tree(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    {
        let mut a = state.borrow_mut();
        if let Some(c) = a.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        a.generation += 1;
        a.tree = FileTree::empty();
        a.selected = None;
        a.selected_ext = None;
        a.scanning = false;
        a.scan_path = None;
        a.scan_total = 0;
        a.scan_bytes = 0;
        a.treemap = TreemapCache::default();
        a.status = "No folder selected.".to_string();
    }
    w.progress.clone().hide();
    sync_tables(state, w);
    w.treemap.clone().redraw();
    layout(state, w, w.win.w(), w.win.h());
}

fn select_row(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    row: i32,
) {
    {
        let mut a = state.borrow_mut();
        let Some(&id) = a.tree.visible.get(row as usize) else {
            return;
        };
        a.selected = Some(id);
        let node = a.tree.node(id);
        if node.kind == NodeKind::File
            && node.ext_idx < a.tree.extensions.len()
        {
            a.selected_ext = Some(node.ext_idx);
        } else {
            a.selected_ext = None;
        }
    }
    refresh_status(state, w);
    w.tree_table.clone().redraw();
    w.ext_table.clone().redraw();
}

fn activate_row(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    row: i32,
) {
    let action = {
        let mut a = state.borrow_mut();
        let Some(&id) = a.tree.visible.get(row as usize) else {
            return;
        };
        a.selected = Some(id);
        let node = a.tree.node_mut(id);
        if node.kind == NodeKind::Dir {
            node.expanded = !node.expanded;
            let show_free = a.settings.show_free;
            let show_unknown = a.settings.show_unknown;
            a.tree
                .rebuild_visible(show_free, show_unknown);
            None
        } else if node.kind == NodeKind::File {
            Some(a.tree.path_of(id))
        } else {
            None
        }
    };
    if let Some(path) = action {
        shell::open(&path);
    }
    sync_tables(state, w);
}

fn sort_by(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    column: i32,
) {
    {
        let mut a = state.borrow_mut();
        if !a.tree.loaded {
            return;
        }
        let column = SortCol::from_index(column);
        if a.tree.sort_col == column {
            a.tree.sort_asc = !a.tree.sort_asc;
        } else {
            a.tree.sort_col = column;
            a.tree.sort_asc = column.default_ascending();
        }
        let (column, ascending) = (a.tree.sort_col, a.tree.sort_asc);
        a.tree.sort_children(column, ascending);
        let show_free = a.settings.show_free;
        let show_unknown = a.settings.show_unknown;
        a.tree
            .rebuild_visible(show_free, show_unknown);
        a.settings.sort_col = column.key().to_string();
        a.settings.sort_asc = ascending;
        a.persist_settings();
    }
    sync_tables(state, w);
    scroll_to_selected(state, w);
}

fn scroll_to_selected(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
) {
    let row = {
        let a = state.borrow();
        a.selected
            .and_then(|id| a.tree.find_row(id))
    };
    if let Some(row) = row {
        w.tree_table
            .clone()
            .set_row_position((row as i32).saturating_sub(3));
    }
}

fn selected_path(state: &Rc<RefCell<App>>) -> Option<PathBuf> {
    let a = state.borrow();
    let id = a.selected?;
    if !a.tree.loaded {
        return None;
    }
    Some(a.tree.path_of(id))
}

fn copy_path(state: &Rc<RefCell<App>>) {
    if let Some(path) = selected_path(state) {
        app::copy(&path.display().to_string());
    }
}

fn reveal_selected(state: &Rc<RefCell<App>>) {
    if let Some(path) = selected_path(state) {
        shell::reveal(&path);
    }
}

fn properties_selected(state: &Rc<RefCell<App>>) {
    if let Some(path) = selected_path(state) {
        shell::properties(&path);
    }
}

fn delete_selected(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    recycle: bool,
) {
    let (path, name, root, pseudo) = {
        let a = state.borrow();
        let Some(id) = a.selected else {
            return;
        };
        if !a.tree.loaded {
            return;
        }
        let node = a.tree.node(id);
        (
            a.tree.path_of(id),
            node.name.to_string(),
            id == a.tree.root,
            node.is_pseudo(),
        )
    };
    if root || pseudo {
        dialog::alert_default("This item cannot be deleted.");
        return;
    }

    let message = if recycle {
        format!(
            "Move \"{}\" to the Recycle Bin?\n\nThis can be undone from the Recycle Bin.",
            name
        )
    } else {
        format!(
            "Permanently delete \"{}\"?\n\nThis cannot be undone.",
            name
        )
    };
    let choice = if recycle {
        dialog::choice2_default(&message, "Cancel", "Recycle", "")
    } else {
        dialog::choice2_default(&message, "Cancel", "Delete", "")
    };
    if choice != Some(1) {
        return;
    }

    let result = if recycle {
        shell::recycle(&path)
    } else {
        shell::delete_permanent(&path)
    };

    match result {
        Ok(()) => {
            let root_path = {
                let a = state.borrow();
                a.tree.root_path.clone()
            };
            if !root_path.as_os_str().is_empty() {
                start_scan(state, w, root_path);
            }
        }
        Err(err) => {
            dialog::alert_default(&format!(
                "Delete failed:\n{err:#}"
            ));
        }
    }
}

#[derive(Clone, Copy)]
enum OptionKind {
    Free,
    Unknown,
    Total,
    FileTypes,
    Treemap,
    Toolbar,
    StatusBar,
}

fn toggle_option(
    state: &Rc<RefCell<App>>,
    w: &Widgets,
    kind: OptionKind,
) {
    {
        let mut a = state.borrow_mut();
        match kind {
            OptionKind::Free => {
                a.settings.show_free = !a.settings.show_free
            }
            OptionKind::Unknown => {
                a.settings.show_unknown = !a.settings.show_unknown
            }
            OptionKind::Total => {
                let value = !(a.settings.show_free
                    && a.settings.show_unknown);
                a.settings.show_free = value;
                a.settings.show_unknown = value;
                a.settings.show_total = value;
            }
            OptionKind::FileTypes => {
                a.settings.show_file_types =
                    !a.settings.show_file_types
            }
            OptionKind::Treemap => {
                a.settings.show_treemap = !a.settings.show_treemap
            }
            OptionKind::Toolbar => {
                a.settings.show_toolbar = !a.settings.show_toolbar
            }
            OptionKind::StatusBar => {
                a.settings.show_statusbar =
                    !a.settings.show_statusbar
            }
        }
        if !matches!(kind, OptionKind::Total) {
            a.settings.show_total =
                a.settings.show_free && a.settings.show_unknown;
        }
        let show_free = a.settings.show_free;
        let show_unknown = a.settings.show_unknown;
        a.tree
            .rebuild_visible(show_free, show_unknown);
        a.treemap.dirty = true;
        a.persist_settings();
    }
    refresh_menus(state, w);
    layout(state, w, w.win.w(), w.win.h());
    sync_tables(state, w);
}
