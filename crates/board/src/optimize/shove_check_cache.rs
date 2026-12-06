// ported from: board/optimize/ShoveCheckCache.java

use std::sync::Arc;

use oxitrace_geometry::{Direction, TileShape};
use rustc_hash::FxHashMap;

use crate::items::Item;
use crate::structure::ShapeEntrySide;

const MAX_ENTRIES: usize = 1 << 16;
const MAX_LINES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShoveKey {
    kind: u8,
    line_count: usize,
    coords: [i32; 4 * MAX_LINES],
    side_no: i32,
    side_x: u64,
    side_y: u64,
    side_has_point: bool,
    dir_x: i32,
    dir_y: i32,
    net_count: usize,
    net0: i32,
    net1: i32,
    layer: i32,
    clearance_class: i32,
    depth: i32,
    via_depth: i32,
    spring_over_depth: i32,
}

pub struct ShoveQuery<'a> {
    pub shape: &'a TileShape,
    pub from_side: Option<&'a ShapeEntrySide>,
    pub dir: Option<&'a Direction>,
    pub layer: i32,
    pub nets: &'a [i32],
    pub clearance_class: i32,
    pub depths: [i32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct ShoveEntry {
    pub result: bool,
    pub ids: i32,
    pub wrote_obstacle: bool,
    pub obstacle: Option<usize>,
    pub wrote_layer: bool,
    pub layer: i32,
}

#[derive(Debug, Default)]
pub struct ShoveCheckCache {
    entries: FxHashMap<ShoveKey, ShoveEntry>,
    stamp: Option<u64>,
    obstacles: Vec<Arc<Item>>,
}

impl Clone for ShoveCheckCache {
    fn clone(&self) -> Self {
        ShoveCheckCache::default()
    }
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }

    a
}

impl ShoveKey {
    pub fn new(query: &ShoveQuery) -> Option<ShoveKey> {
        if query.nets.len() > 2 {
            return None;
        }

        let (dir_x, dir_y) = match query.dir {
            None => (0, 0),
            Some(Direction::Int(d)) => {
                let g = gcd(i64::from(d.x).abs(), i64::from(d.y).abs());

                if g == 0 {
                    (0, 0)
                } else {
                    ((i64::from(d.x) / g) as i32, (i64::from(d.y) / g) as i32)
                }
            }
            Some(Direction::Big(_)) => return None,
        };

        let mut coords = [0; 4 * MAX_LINES];
        let (kind, line_count) = match query.shape {
            TileShape::Octagon(o) => {
                coords[..8].copy_from_slice(&[o.lx, o.ly, o.rx, o.uy, o.ulx, o.lrx, o.llx, o.urx]);
                (1, 0)
            }
            TileShape::Box(b) => {
                coords[..4].copy_from_slice(&[b.ll.x, b.ll.y, b.ur.x, b.ur.y]);
                (2, 0)
            }
            TileShape::Simplex(s) => {
                let n = s.border_line_count();

                if n == 0 || n > MAX_LINES {
                    return None;
                }

                for i in 0..n {
                    let line = s.border_line(i);
                    coords[4 * i..4 * i + 4]
                        .copy_from_slice(&[line.a.x, line.a.y, line.b.x, line.b.y]);
                }

                (3, n)
            }
        };

        let (side_no, side_x, side_y, side_has_point) = match query.from_side {
            None => (i32::MIN, 0, 0, false),
            Some(side) => match side.border_intersection {
                Some(p) => (side.no, p.x.to_bits(), p.y.to_bits(), true),
                None => (side.no, 0, 0, false),
            },
        };

        Some(ShoveKey {
            kind,
            line_count,
            coords,
            side_no,
            side_x,
            side_y,
            side_has_point,
            dir_x,
            dir_y,
            net_count: query.nets.len(),
            net0: query.nets.first().copied().unwrap_or(0),
            net1: query.nets.get(1).copied().unwrap_or(0),
            layer: query.layer,
            clearance_class: query.clearance_class,
            depth: query.depths[0],
            via_depth: query.depths[1],
            spring_over_depth: query.depths[2],
        })
    }
}

impl ShoveCheckCache {
    fn reset(&mut self, stamp: u64) {
        if self.stamp == Some(stamp) {
            return;
        }

        self.entries.clear();
        self.obstacles.clear();
        self.stamp = Some(stamp);
    }

    pub fn get(&mut self, stamp: u64, key: &ShoveKey) -> Option<ShoveEntry> {
        self.reset(stamp);

        self.entries.get(key).copied()
    }

    pub fn put(&mut self, stamp: u64, key: ShoveKey, entry: ShoveEntry) {
        self.reset(stamp);

        if self.entries.len() >= MAX_ENTRIES {
            self.entries.clear();
            self.obstacles.clear();

            return;
        }

        self.entries.insert(key, entry);
    }

    pub fn obstacle(&self, index: usize) -> Option<Arc<Item>> {
        self.obstacles.get(index).cloned()
    }

    pub fn obstacle_index(&mut self, obstacle: &Arc<Item>) -> usize {
        if let Some(last) = self.obstacles.last()
            && Arc::ptr_eq(last, obstacle)
        {
            return self.obstacles.len() - 1;
        }

        self.obstacles.push(Arc::clone(obstacle));

        self.obstacles.len() - 1
    }
}
