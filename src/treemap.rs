//! KDirStat-style treemap layout.
//!
//! The layout is a faithful port of WinDirStat.Net's `KDirStat_*` functions,
//! but rectangles are painted as flat fills instead of per-pixel cushion
//! shading (much cheaper with FLTK drawing calls).

use crate::model::{FileTree, NodeId, NodeKind, SUBTREE_PALETTE};

#[derive(Clone, Copy, Debug)]
pub struct RectItem {
    pub node: NodeId,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub color: (u8, u8, u8),
}

#[derive(Default)]
pub struct TreemapCache {
    pub rects: Vec<RectItem>,
    pub dirty: bool,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy)]
struct RectF {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

const MIN_PROPORTION: f64 = 0.4;
const MAX_RECTS: usize = 250_000;

/// Compute all leaf rectangles for a widget of the given size.
pub fn build_sized(
    tree: &FileTree,
    width: i32,
    height: i32,
    show_free: bool,
    show_unknown: bool,
) -> Vec<RectItem> {
    let mut out = Vec::new();
    if !tree.loaded || width <= 2 || height <= 2 {
        return out;
    }
    let root = RectF {
        x: 0.0,
        y: 0.0,
        w: (width - 1) as f64,
        h: (height - 1) as f64,
    };
    let mut budget = MAX_RECTS;
    recurse(
        tree,
        tree.root,
        root,
        0,
        show_free,
        show_unknown,
        &mut out,
        &mut budget,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn recurse(
    tree: &FileTree,
    id: NodeId,
    rect: RectF,
    depth: u16,
    show_free: bool,
    show_unknown: bool,
    out: &mut Vec<RectItem>,
    budget: &mut usize,
) {
    if *budget == 0 || rect.w < 1.0 || rect.h < 1.0 {
        return;
    }

    let node = tree.node(id);
    let mut kids: Vec<NodeId> = node
        .children
        .iter()
        .copied()
        .filter(|&child| {
            let kind = tree.node(child).kind;
            match kind {
                NodeKind::Free => show_free,
                NodeKind::Unknown => show_unknown,
                _ => true,
            }
        })
        .filter(|&child| tree.node(child).size > 0)
        .collect();

    if kids.is_empty() {
        *budget -= 1;
        out.push(RectItem {
            node: id,
            x: rect.x as i32,
            y: rect.y as i32,
            w: rect.w as i32,
            h: rect.h as i32,
            color: leaf_color(tree, id, depth),
        });
        return;
    }

    // KDirStat expects children sorted by size, descending.
    kids.sort_by_key(|&a| std::cmp::Reverse(tree.node(a).size));
    let total: u64 = kids
        .iter()
        .map(|&child| tree.node(child).size)
        .sum();
    if total == 0 {
        return;
    }

    let horizontal = rect.w >= rect.h;
    let aspect = if horizontal {
        if rect.h > 0.0 { rect.w / rect.h } else { 1.0 }
    } else if rect.w > 0.0 {
        rect.h / rect.w
    } else {
        1.0
    };
    let aspect = aspect.max(1.0);

    let mut child_w = vec![0.0f64; kids.len()];
    let mut rows: Vec<f64> = Vec::new();
    let mut counts: Vec<usize> = Vec::new();

    let mut next = 0usize;
    while next < kids.len() {
        let (row_height, used) = calculate_next_row(
            tree,
            &kids,
            next,
            aspect,
            total,
            &mut child_w,
        );
        let used = used.max(1);
        rows.push(row_height);
        counts.push(used);
        next += used;
    }

    let width = if horizontal { rect.w } else { rect.h };
    let height = if horizontal { rect.h } else { rect.w };

    let mut c = 0usize;
    let mut top = if horizontal { rect.y } else { rect.x };
    for row in 0..rows.len() {
        let f_bottom = top + rows[row] * height;
        let bottom = if row == rows.len() - 1 {
            if horizontal {
                rect.y + rect.h
            } else {
                rect.x + rect.w
            }
        } else {
            f_bottom
        };
        let mut left = if horizontal { rect.x } else { rect.y };
        let count = counts[row].min(kids.len() - c);
        for i in 0..count {
            let child = kids[c];
            let f_right = left + child_w[c] * width;
            let last_child = i == count - 1
                || (c + 1 < child_w.len() && child_w[c + 1] == 0.0);
            let right = if last_child {
                if horizontal {
                    rect.x + rect.w
                } else {
                    rect.y + rect.h
                }
            } else {
                f_right
            };

            let child_rect = if horizontal {
                RectF {
                    x: left,
                    y: top,
                    w: right - left,
                    h: bottom - top,
                }
            } else {
                RectF {
                    x: top,
                    y: left,
                    w: bottom - top,
                    h: right - left,
                }
            };

            recurse(
                tree,
                child,
                child_rect,
                depth + 1,
                show_free,
                show_unknown,
                out,
                budget,
            );

            if last_child {
                c += count - i;
                break;
            }
            left = f_right;
            c += 1;
        }
        top = f_bottom;
    }
}

fn calculate_next_row(
    tree: &FileTree,
    kids: &[NodeId],
    next: usize,
    width: f64,
    total: u64,
    child_w: &mut [f64],
) -> (f64, usize) {
    let my_size = total as f64;
    let mut size_used: u64 = 0;
    let mut row_height = 0.0f64;
    let mut i = next;

    while i < kids.len() {
        let child_size = tree.node(kids[i]).size;
        if child_size == 0 {
            break;
        }
        size_used += child_size;
        let virtual_row_height = size_used as f64 / my_size;
        let candidate =
            child_size as f64 / my_size * width / virtual_row_height;
        if candidate / virtual_row_height < MIN_PROPORTION {
            break;
        }
        row_height = virtual_row_height;
        i += 1;
    }

    // `width >= 1` and `MIN_PROPORTION < 1` guarantee that at least the
    // first child fits, but stay defensive against rounding.
    if i == next {
        row_height = tree.node(kids[next]).size as f64 / my_size;
        i = next + 1;
    }
    while i < kids.len() && tree.node(kids[i]).size == 0 {
        i += 1;
    }

    let used = i - next;
    let row_size = my_size * row_height;
    for k in 0..used {
        let child_size = tree.node(kids[next + k]).size as f64;
        child_w[next + k] = if row_size > 0.0 {
            child_size / row_size
        } else {
            1.0 / used as f64
        };
    }

    (row_height, used)
}

fn leaf_color(
    tree: &FileTree,
    id: NodeId,
    depth: u16,
) -> (u8, u8, u8) {
    let node = tree.node(id);
    match node.kind {
        NodeKind::Free => (100, 100, 100),
        NodeKind::Unknown => (255, 255, 0),
        NodeKind::Dir => {
            let index = (depth as usize) % SUBTREE_PALETTE.len();
            SUBTREE_PALETTE[index]
        }
        NodeKind::File => {
            if node.ext_idx < tree.extensions.len() {
                tree.extensions[node.ext_idx].color
            } else {
                (200, 200, 200)
            }
        }
    }
}
