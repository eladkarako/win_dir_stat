//! File tree model: arena of nodes, extension statistics, visible-row
//! computation and sorting.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::time::SystemTime;

pub type NodeId = usize;

/// Default file extension palette (same as WinDirStat.Net defaults).
pub const FILE_PALETTE: [(u8, u8, u8); 13] = [
    (0, 0, 255),
    (255, 0, 0),
    (0, 255, 0),
    (0, 255, 255),
    (255, 0, 255),
    (255, 255, 0),
    (150, 150, 255),
    (255, 150, 150),
    (150, 255, 150),
    (150, 255, 255),
    (255, 150, 255),
    (255, 255, 150),
    (255, 255, 255),
];

/// Default directory palette.
pub const SUBTREE_PALETTE: [(u8, u8, u8); 4] =
    [(64, 64, 140), (140, 64, 64), (64, 140, 64), (140, 140, 64)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeKind {
    Dir,
    File,
    /// Pseudo item representing free space on the scanned drive.
    Free,
    /// Pseudo item representing space used by other things on the drive.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortCol {
    Name,
    Size,
    Percent,
    Files,
    Dirs,
    Modified,
}

impl SortCol {
    pub fn from_index(index: i32) -> SortCol {
        match index {
            0 => SortCol::Name,
            1 => SortCol::Size,
            2 => SortCol::Percent,
            3 => SortCol::Files,
            4 => SortCol::Dirs,
            _ => SortCol::Modified,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SortCol::Name => "name",
            SortCol::Size => "size",
            SortCol::Percent => "percent",
            SortCol::Files => "files",
            SortCol::Dirs => "dirs",
            SortCol::Modified => "modified",
        }
    }

    pub fn from_key(key: &str) -> SortCol {
        match key {
            "name" => SortCol::Name,
            "percent" => SortCol::Percent,
            "files" => SortCol::Files,
            "dirs" => SortCol::Dirs,
            "modified" => SortCol::Modified,
            _ => SortCol::Size,
        }
    }

    pub fn default_ascending(self) -> bool {
        matches!(self, SortCol::Name | SortCol::Modified)
    }
}

/// Returns whether a path is a drive root such as `C:\`.
pub fn is_drive_root(path: &std::path::Path) -> bool {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    (bytes.len() == 2 && bytes[1] == b':')
        || (bytes.len() == 3
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
}

/// Case-insensitive name comparison without allocating.
pub fn cmp_name(
    a: &str,
    b: &str,
) -> Ordering {
    a.chars()
        .flat_map(|c| c.to_lowercase())
        .cmp(b.chars().flat_map(|c| c.to_lowercase()))
}

#[derive(Debug)]
pub struct Node {
    pub name: Box<str>,
    pub kind: NodeKind,
    pub size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub modified: Option<SystemTime>,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    /// Index into [`FileTree::extensions`] for files, `usize::MAX` otherwise.
    pub ext_idx: usize,
    pub depth: u16,
    pub expanded: bool,
}

impl Node {
    pub fn new(
        name: Box<str>,
        kind: NodeKind,
        size: u64,
        parent: Option<NodeId>,
        depth: u16,
    ) -> Node {
        Node {
            name,
            kind,
            size,
            file_count: 0,
            dir_count: 0,
            modified: None,
            parent,
            children: Vec::new(),
            ext_idx: usize::MAX,
            depth,
            expanded: false,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.kind == NodeKind::Dir
    }

    pub fn is_pseudo(&self) -> bool {
        matches!(self.kind, NodeKind::Free | NodeKind::Unknown)
    }
}

#[derive(Debug)]
pub struct Extension {
    pub name: String,
    pub size: u64,
    pub files: u64,
    pub color: (u8, u8, u8),
}

#[derive(Debug)]
pub struct FileTree {
    pub nodes: Vec<Node>,
    pub root: NodeId,
    pub extensions: Vec<Extension>,
    /// Extension indices ordered by size descending (display order).
    pub ext_order: Vec<usize>,
    /// Node ids of the currently visible rows, in display order.
    pub visible: Vec<NodeId>,
    pub used_size: u64,
    pub free_size: u64,
    pub unknown_size: u64,
    pub root_path: PathBuf,
    pub is_drive_root: bool,
    pub loaded: bool,
    pub sort_col: SortCol,
    pub sort_asc: bool,
}

impl FileTree {
    pub fn empty() -> FileTree {
        let root = Node::new("".into(), NodeKind::Dir, 0, None, 0);
        FileTree {
            nodes: vec![root],
            root: 0,
            extensions: Vec::new(),
            ext_order: Vec::new(),
            visible: Vec::new(),
            used_size: 0,
            free_size: 0,
            unknown_size: 0,
            root_path: PathBuf::new(),
            is_drive_root: false,
            loaded: false,
            sort_col: SortCol::Size,
            sort_asc: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        nodes: Vec<Node>,
        extensions: Vec<Extension>,
        ext_order: Vec<usize>,
        used_size: u64,
        free_size: u64,
        unknown_size: u64,
        root_path: PathBuf,
        is_drive_root: bool,
    ) -> FileTree {
        FileTree {
            nodes,
            root: 0,
            extensions,
            ext_order,
            visible: vec![0],
            used_size,
            free_size,
            unknown_size,
            root_path,
            is_drive_root,
            loaded: true,
            sort_col: SortCol::Size,
            sort_asc: false,
        }
    }

    pub fn node(
        &self,
        id: NodeId,
    ) -> &Node {
        &self.nodes[id]
    }

    pub fn node_mut(
        &mut self,
        id: NodeId,
    ) -> &mut Node {
        &mut self.nodes[id]
    }

    /// Reconstruct the absolute path of a node by walking parent links.
    pub fn path_of(
        &self,
        id: NodeId,
    ) -> PathBuf {
        let mut path =
            PathBuf::from(self.nodes[self.root].name.as_ref());
        if id == self.root || self.nodes[id].is_pseudo() {
            return path;
        }
        let mut parts: Vec<&str> = Vec::new();
        let mut cur = id;
        while cur != self.root {
            let node = &self.nodes[cur];
            parts.push(node.name.as_ref());
            match node.parent {
                Some(parent) => cur = parent,
                None => break,
            }
        }
        for part in parts.iter().rev() {
            path.push(part);
        }
        path
    }

    /// Find a node by absolute path, comparing components case-insensitively.
    pub fn find_by_path(
        &self,
        path: &std::path::Path,
    ) -> Option<NodeId> {
        if !self.loaded {
            return None;
        }
        let root_components: Vec<_> =
            self.root_path.components().collect();
        let path_components: Vec<_> = path.components().collect();
        if path_components.len() < root_components.len() {
            return None;
        }
        for (root, part) in root_components
            .iter()
            .zip(path_components.iter())
        {
            let root = root.as_os_str().to_string_lossy();
            let part = part.as_os_str().to_string_lossy();
            if cmp_name(&root, &part) != Ordering::Equal {
                return None;
            }
        }

        let mut current = self.root;
        for component in &path_components[root_components.len()..] {
            let name = component.as_os_str().to_string_lossy();
            let next = self.nodes[current]
                .children
                .iter()
                .copied()
                .find(|&child| {
                    cmp_name(&self.nodes[child].name, &name)
                        == Ordering::Equal
                })?;
            current = next;
        }
        Some(current)
    }

    /// Fraction of the parent's size (root = 1.0).
    pub fn percent(
        &self,
        id: NodeId,
    ) -> f64 {
        let node = &self.nodes[id];
        match node.parent {
            Some(parent) => {
                let parent_node = &self.nodes[parent];
                let denom = if parent_node.parent.is_none()
                    && node.is_pseudo()
                {
                    (self.used_size
                        + self.free_size
                        + self.unknown_size)
                        as f64
                } else {
                    parent_node.size as f64
                };
                if denom > 0.0 {
                    node.size as f64 / denom
                } else {
                    0.0
                }
            }
            None => 1.0,
        }
    }

    pub fn ext_percent(
        &self,
        ext_idx: usize,
    ) -> f64 {
        if self.used_size == 0 {
            return 0.0;
        }
        self.extensions[ext_idx].size as f64 / self.used_size as f64
    }

    /// Rebuild the flat list of visible rows from expansion state.
    pub fn rebuild_visible(
        &mut self,
        show_free: bool,
        show_unknown: bool,
    ) {
        self.visible.clear();
        if !self.loaded {
            return;
        }
        let mut stack: Vec<NodeId> = vec![self.root];
        while let Some(id) = stack.pop() {
            self.visible.push(id);
            if !self.nodes[id].expanded {
                continue;
            }
            for &child in self.nodes[id].children.iter().rev() {
                match self.nodes[child].kind {
                    NodeKind::Free if !show_free => continue,
                    NodeKind::Unknown if !show_unknown => continue,
                    _ => {}
                }
                stack.push(child);
            }
        }
    }

    /// Sort every directory's children by the given column.
    pub fn sort_children(
        &mut self,
        col: SortCol,
        asc: bool,
    ) {
        for index in 0..self.nodes.len() {
            if self.nodes[index].children.len() < 2 {
                continue;
            }
            let mut children =
                std::mem::take(&mut self.nodes[index].children);
            children.sort_by(|&a, &b| {
                let ordering =
                    cmp_nodes(&self.nodes[a], &self.nodes[b], col);
                if asc { ordering } else { ordering.reverse() }
            });
            self.nodes[index].children = children;
        }
    }

    pub fn find_row(
        &self,
        id: NodeId,
    ) -> Option<usize> {
        self.visible
            .iter()
            .position(|&node| node == id)
    }

    /// Expand all ancestors of `id` (and the node itself if it is a
    /// directory), then rebuild the visible rows.
    pub fn expand_to(
        &mut self,
        id: NodeId,
        show_free: bool,
        show_unknown: bool,
    ) {
        if self.nodes[id].is_dir() {
            self.nodes[id].expanded = true;
        }
        let mut cur = self.nodes[id].parent;
        while let Some(parent) = cur {
            self.nodes[parent].expanded = true;
            cur = self.nodes[parent].parent;
        }
        self.rebuild_visible(show_free, show_unknown);
    }
}

fn cmp_nodes(
    a: &Node,
    b: &Node,
    col: SortCol,
) -> Ordering {
    let ordering = match col {
        SortCol::Name => cmp_name(&a.name, &b.name),
        SortCol::Size | SortCol::Percent => a.size.cmp(&b.size),
        SortCol::Files => a.file_count.cmp(&b.file_count),
        SortCol::Dirs => a.dir_count.cmp(&b.dir_count),
        SortCol::Modified => a.modified.cmp(&b.modified),
    };
    ordering.then_with(|| cmp_name(&a.name, &b.name))
}
