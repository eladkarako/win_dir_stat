//! Parallel directory scanner built directly on the Win32 directory
//! enumeration API (`FindFirstFileExW`). Directory listings already carry
//! size and timestamp data, so the scanner avoids a metadata syscall per
//! entry. Traversal runs on a pool of background threads; the UI thread only
//! receives progress and completion messages.
//!
//! All Win32 calls live in [`crate::bindings`]; this module is safe Rust.

use crate::bindings;
use crate::model::{
    Extension, FILE_PALETTE, FileTree, Node, NodeKind, SortCol,
    cmp_name, is_drive_root,
};
use anyhow::{Context, bail};
use fltk::app::Sender;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

/// Options that affect how the finished tree is prepared.
pub struct ScanOptions {
    pub sort_col: SortCol,
    pub sort_asc: bool,
    pub show_free: bool,
    pub show_unknown: bool,
}

/// Messages sent from the scan thread to the UI thread.
pub enum Msg {
    Progress {
        generation: u64,
        files: u64,
        dirs: u64,
        bytes: u64,
        /// Bytes in use on the volume, or 0 when unknown (folder scans).
        total: u64,
        path: String,
    },
    Done {
        generation: u64,
        result: Box<anyhow::Result<FileTree>>,
    },
}

pub fn spawn_scan(
    path: PathBuf,
    generation: u64,
    sender: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    options: ScanOptions,
) {
    std::thread::spawn(move || {
        let result =
            scan_tree(&path, generation, &sender, &cancel, &options);
        sender.send(Msg::Done {
            generation,
            result: Box::new(result),
        });
    });
}

struct EntryData {
    name: OsString,
    size: u64,
    modified: Option<SystemTime>,
    is_dir: bool,
}

struct DirTask {
    path: PathBuf,
    node: usize,
    depth: u16,
}

struct ScanState {
    nodes: Vec<Node>,
    queue: VecDeque<DirTask>,
    /// Directory tasks queued or currently being processed.
    pending: usize,
    files: u64,
    dirs: u64,
    bytes: u64,
    current: String,
    cancelled: bool,
}

fn scan_tree(
    path: &Path,
    generation: u64,
    sender: &Sender<Msg>,
    cancel: &Arc<AtomicBool>,
    options: &ScanOptions,
) -> anyhow::Result<FileTree> {
    let root_path = normalize_root(path);
    let metadata = std::fs::symlink_metadata(&root_path)
        .with_context(|| {
            format!("Cannot access {}", root_path.display())
        })?;
    if !metadata.is_dir() {
        bail!("{} is not a folder", root_path.display());
    }

    // `FindFirstFileExW` needs an absolute path; `\\?\` prefixes are added
    // when building the wide search path.
    let scan_root = std::path::absolute(&root_path)
        .unwrap_or_else(|_| root_path.clone());
    let drive_root = is_drive_root(&root_path);
    let total = if drive_root {
        used_space(&root_path).unwrap_or(0)
    } else {
        0
    };

    let root_name: Box<str> = root_path.display().to_string().into();
    let mut root_node =
        Node::new(root_name, NodeKind::Dir, 0, None, 0);
    root_node.modified = metadata.modified().ok();
    root_node.expanded = true;

    let state = Arc::new((
        Mutex::new(ScanState {
            nodes: vec![root_node],
            queue: VecDeque::from([DirTask {
                path: scan_root,
                node: 0,
                depth: 1,
            }]),
            pending: 1,
            files: 0,
            dirs: 0,
            bytes: 0,
            current: root_path.display().to_string(),
            cancelled: false,
        }),
        Condvar::new(),
    ));

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 64);

    let mut last_report = Instant::now();

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let state = Arc::clone(&state);
            let cancel = Arc::clone(cancel);
            scope.spawn(move || worker(&state, &cancel));
        }

        // Report progress from the coordinator while the workers traverse.
        loop {
            let (done, cancelled, files, dirs, bytes, current) = {
                let (lock, cv) = &*state;
                let mut s = lock.lock().unwrap();
                if s.pending == 0 {
                    (true, s.cancelled, 0, 0, 0, String::new())
                } else {
                    let (guard, _) = cv
                        .wait_timeout(s, Duration::from_millis(100))
                        .unwrap();
                    s = guard;
                    (
                        s.pending == 0,
                        s.cancelled,
                        s.files,
                        s.dirs,
                        s.bytes,
                        s.current.clone(),
                    )
                }
            };

            if done {
                break;
            }
            if cancelled || cancel.load(Ordering::Relaxed) {
                let (lock, cv) = &*state;
                let mut s = lock.lock().unwrap();
                s.cancelled = true;
                s.pending = 0;
                cv.notify_all();
                break;
            }
            if last_report.elapsed().as_millis() >= 100 {
                last_report = Instant::now();
                sender.send(Msg::Progress {
                    generation,
                    files,
                    dirs,
                    bytes,
                    total,
                    path: current,
                });
            }
        }
    });

    let (mut nodes, cancelled, files, dirs, bytes) = {
        let (lock, _) = &*state;
        let mut s = lock.lock().unwrap();
        (
            std::mem::take(&mut s.nodes),
            s.cancelled || cancel.load(Ordering::Relaxed),
            s.files,
            s.dirs,
            s.bytes,
        )
    };
    if cancelled {
        bail!("Scan cancelled");
    }

    // A node's parent is always allocated before the node, so a reverse index
    // walk aggregates every subtree before it reaches the parent.
    for index in (1..nodes.len()).rev() {
        let (parent, size, file_count, dir_count, is_dir) = {
            let node = &nodes[index];
            (
                match node.parent {
                    Some(parent) => parent,
                    None => continue,
                },
                node.size,
                node.file_count,
                node.dir_count,
                node.kind == NodeKind::Dir,
            )
        };
        let parent_node = &mut nodes[parent];
        parent_node.size += size;
        parent_node.file_count +=
            file_count + if is_dir { 0 } else { 1 };
        parent_node.dir_count +=
            dir_count + if is_dir { 1 } else { 0 };
    }

    let used_size = nodes[0].size;

    let (free_size, unknown_size) = if drive_root {
        free_space(&root_path, used_size)
    } else {
        (0, 0)
    };

    if free_size > 0 {
        let id = nodes.len();
        nodes.push(Node::new(
            "Free Space".into(),
            NodeKind::Free,
            free_size,
            Some(0),
            1,
        ));
        nodes[0].children.push(id);
    }
    if unknown_size > 0 {
        let id = nodes.len();
        nodes.push(Node::new(
            "Unknown".into(),
            NodeKind::Unknown,
            unknown_size,
            Some(0),
            1,
        ));
        nodes[0].children.push(id);
    }

    let (extensions, ext_order) = build_extensions(&mut nodes);

    let mut tree = FileTree::new(
        nodes,
        extensions,
        ext_order,
        used_size,
        free_size,
        unknown_size,
        root_path,
        drive_root,
    );
    tree.sort_col = options.sort_col;
    tree.sort_asc = options.sort_asc;
    tree.sort_children(options.sort_col, options.sort_asc);
    tree.rebuild_visible(options.show_free, options.show_unknown);

    sender.send(Msg::Progress {
        generation,
        files,
        dirs,
        bytes,
        total,
        path: String::new(),
    });

    Ok(tree)
}

fn worker(
    state: &Arc<(Mutex<ScanState>, Condvar)>,
    cancel: &AtomicBool,
) {
    loop {
        let task = {
            let (lock, cv) = &**state;
            let mut s = lock.lock().unwrap();
            loop {
                if s.cancelled || cancel.load(Ordering::Relaxed) {
                    s.cancelled = true;
                    s.pending = 0;
                    cv.notify_all();
                    return;
                }
                if let Some(task) = s.queue.pop_front() {
                    s.current = task.path.display().to_string();
                    break task;
                }
                if s.pending == 0 {
                    return;
                }
                s = cv.wait(s).unwrap();
            }
        };

        // Enumerate outside the lock so directories are read in parallel.
        let entries =
            read_dir_win(&task.path, cancel).unwrap_or_default();

        let (lock, cv) = &**state;
        let mut s = lock.lock().unwrap();
        if s.cancelled || cancel.load(Ordering::Relaxed) {
            s.cancelled = true;
            s.pending = 0;
            cv.notify_all();
            return;
        }

        let mut children: Vec<(PathBuf, usize, u16)> = Vec::new();
        for entry in entries {
            let id = s.nodes.len();
            let kind = if entry.is_dir {
                NodeKind::Dir
            } else {
                NodeKind::File
            };
            let mut node = Node::new(
                entry
                    .name
                    .to_string_lossy()
                    .into_owned()
                    .into(),
                kind,
                entry.size,
                Some(task.node),
                task.depth,
            );
            node.modified = entry.modified;
            s.nodes.push(node);
            s.nodes[task.node].children.push(id);

            if entry.is_dir {
                s.dirs += 1;
                children.push((
                    task.path.join(&entry.name),
                    id,
                    task.depth.saturating_add(1),
                ));
            } else {
                s.files += 1;
                s.bytes += entry.size;
            }
        }

        s.pending = s.pending.saturating_sub(1) + children.len();
        for (path, node, depth) in children {
            s.queue
                .push_back(DirTask { path, node, depth });
        }
        cv.notify_all();
    }
}

fn read_dir_win(
    path: &Path,
    cancel: &AtomicBool,
) -> anyhow::Result<Vec<EntryData>> {
    let mut reader =
        bindings::DirReader::open(path).with_context(|| {
            format!("cannot open {}", path.display())
        })?;
    let mut entries = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let entry = match reader.next() {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("while reading {}", path.display())
                });
            }
        };

        // Never descend into junctions / symlinked directories.
        if entry.is_dir && entry.is_reparse {
            continue;
        }
        if !entry.is_dir
            && entry.is_reparse
            && is_name_surrogate(entry.reparse_tag)
        {
            continue;
        }

        entries.push(EntryData {
            name: entry.name,
            size: entry.size,
            modified: entry.modified,
            is_dir: entry.is_dir,
        });
    }
    Ok(entries)
}

fn is_name_surrogate(tag: u32) -> bool {
    tag == IO_REPARSE_TAG_SYMLINK
        || tag == IO_REPARSE_TAG_MOUNT_POINT
}

fn normalize_root(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' {
        PathBuf::from(format!("{}\\", text))
    } else {
        path.to_path_buf()
    }
}

fn free_space(
    path: &Path,
    used: u64,
) -> (u64, u64) {
    match bindings::volume_space(path) {
        Ok((total, free)) => {
            let unknown = total
                .saturating_sub(free)
                .saturating_sub(used);
            (free, unknown)
        }
        Err(_) => (0, 0),
    }
}

/// Rough number of bytes in use on the volume containing `path`, used as the
/// denominator for a determinate scan-progress bar.
pub fn used_space(path: &Path) -> Option<u64> {
    bindings::volume_space(path)
        .ok()
        .map(|(total, free)| total.saturating_sub(free))
}

fn build_extensions(
    nodes: &mut [Node]
) -> (Vec<Extension>, Vec<usize>) {
    let mut lookup: BTreeMap<String, usize> = BTreeMap::new();
    let mut extensions: Vec<Extension> = Vec::new();

    for node in nodes.iter_mut().skip(1) {
        if node.kind != NodeKind::File {
            continue;
        }
        let name = extension_of(&node.name);
        let ext_idx = match lookup.get(&name) {
            Some(&idx) => idx,
            None => {
                let idx = extensions.len();
                extensions.push(Extension {
                    name: name.clone(),
                    size: 0,
                    files: 0,
                    color: (200, 200, 200),
                });
                lookup.insert(name, idx);
                idx
            }
        };
        node.ext_idx = ext_idx;
        extensions[ext_idx].size += node.size;
        extensions[ext_idx].files += 1;
    }

    let mut order: Vec<usize> = (0..extensions.len()).collect();
    order.sort_by(|&a, &b| {
        extensions[b]
            .size
            .cmp(&extensions[a].size)
            .then_with(|| {
                cmp_name(&extensions[a].name, &extensions[b].name)
            })
    });
    for (rank, &idx) in order.iter().enumerate() {
        extensions[idx].color =
            FILE_PALETTE[rank.min(FILE_PALETTE.len() - 1)];
    }

    (extensions, order)
}

fn extension_of(name: &str) -> String {
    match Path::new(name).extension() {
        Some(ext) => {
            let ext = ext.to_string_lossy().to_lowercase();
            if ext.is_empty() {
                "*".to_string()
            } else {
                format!(".{}", ext)
            }
        }
        None => "*".to_string(),
    }
}
