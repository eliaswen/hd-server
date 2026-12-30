//! Own-farm tile occupancy and ordered walk regions.
use super::super::{Object, Point, class, coordinate, definition, flag, integer, mystery, special_objects, tables, truthy};
use crate::replay::tables::named_data_rows;
use serde_json::Value;

pub(in crate::replay::world_rng) const WIDTH: i32 = 85;
pub(in crate::replay::world_rng) const HEIGHT: i32 = 71;
const SIZE: usize = (WIDTH * HEIGHT) as usize;
const ALWAYS_FIXED: [u32; 10] = [2, 32, 35, 63, 73, 88, 95, 130, 178, 182];

pub(in crate::replay::world_rng) fn index(p: Point) -> Option<usize> {
    ((0..WIDTH).contains(&p.x) && (0..HEIGHT).contains(&p.y))
        .then_some((p.y * WIDTH + p.x) as usize)
}

pub(in crate::replay::world_rng) fn tile(i: usize) -> Point {
    Point::new(i as i32 % WIDTH, i as i32 / WIDTH)
}

#[derive(Clone, Debug)]
pub(in crate::replay::world_rng) struct Grid {
    pub walk: Vec<bool>,
    pub regions: Vec<usize>,
    pub queues: Vec<Vec<usize>>,
    placement: Vec<bool>,
    vacant: Vec<bool>,
}

impl Grid {
    pub fn build(objects: &[Object], bits: &Value, fixed: impl IntoIterator<Item = u32>, wheel: Option<Point>, initial: bool) -> Self {
        let map = mystery::tile_map();
        let tile_rows: Vec<_> = named_data_rows(&tables()["tiles"]).collect();
        let mut occupied = vec![None; SIZE];
        let saved = objects.iter().map(|o| &o.value);
        let missing: Vec<_> = ALWAYS_FIXED.into_iter().chain(fixed)
            .filter(|kind| !initial || *kind != 130)
            .filter(|kind| !objects.iter().any(|o| class(o) == *kind))
            .map(|kind| serde_json::json!({"ID":kind * 100000})).collect();
        for object in saved.chain(&missing) {
            let Some(id) = object["ID"].as_u64().and_then(|id| u32::try_from(id).ok()) else { continue };
            let kind = id / 100000;
            if !matches!(kind, 2 | 3 | 4 | 5 | 6 | 10 | 11 | 14 | 18 | 21 | 32 | 35 | 39 | 40 | 48 |
                53 | 56 | 57 | 58 | 62 | 63 | 71 | 73 | 74 | 79 | 81 | 88 | 91 | 92 | 95 | 96 | 99 |
                100 | 102 | 103 | 106 | 107 | 111 | 124 | 130 | 134 | 135 | 137 | 138 | 140 | 142 |
                146 | 148 | 154 | 157 | 158 | 163 | 170 | 174 | 175 | 178 | 182 | 188 | 189 | 191 |
                204 | 214 | 215 | 223) { continue; }
            let Ok(row) = definition(id) else { continue };
            let (x, y) = if kind == 74 && let Some(p) = wheel {
                (p.x, p.y)
            } else {
                special_objects::position(id)
                    .unwrap_or_else(|| (coordinate(object, "X"), coordinate(object, "Y")))
            };
            let (mut w, mut h) = (integer(row, "TileWidth"), integer(row, "TileHeight"));
            if truthy(&object["Mirrored"]) { std::mem::swap(&mut w, &mut h); }
            let passable = kind == 140 || (matches!(kind, 48 | 170) && flag(row, "Passable"));
            for ty in y.max(0)..y.saturating_add(h).min(HEIGHT) {
                for tx in x.max(0)..x.saturating_add(w).min(WIDTH) {
                    occupied[index(Point::new(tx, ty)).unwrap()].get_or_insert(passable);
                }
            }
        }
        let expansion_open = |v: u32| {
            let Some(bit) = (v / 100).checked_sub(1) else { return true };
            bits.get((bit / 32) as usize).and_then(Value::as_i64)
                .is_some_and(|word| word as u32 & (1 << (bit % 32)) != 0)
        };
        let shut: Vec<_> = map.iter().enumerate()
            .map(|(i, &v)| occupied[i] == Some(false) || !expansion_open(v)).collect();
        let mut regions = vec![0; SIZE];
        let mut queues = vec![Vec::new()];
        let open = |regions: &[usize], i: usize| regions[i] == 0 && !shut[i];
        let width = WIDTH as usize;
        for seed in (0..SIZE).rev().filter(|&i| !shut[i]) {
            if regions[seed] != 0 { continue; }
            let mut queue = vec![seed];
            let mut cursor = 0;
            while let Some(&i) = queue.get(cursor) {
                cursor += 1;
                if !open(&regions, i) { continue; }
                let row = i / width * width;
                let (mut left, mut right) = (i, i);
                while left > row && open(&regions, left - 1) { left -= 1; }
                while right + 1 < row + width && open(&regions, right + 1) { right += 1; }
                for j in left..=right {
                    regions[j] = queues.len();
                    if j >= width && open(&regions, j - width) { queue.push(j - width); }
                    if j + width < SIZE && open(&regions, j + width) { queue.push(j + width); }
                }
            }
            queues.push(queue);
        }
        let walk = map.iter().enumerate().map(|(i, &v)| {
            regions[i] != 0 && tile_rows.get((v % 100) as usize).is_some_and(|row| flag(row, "Passable"))
        }).collect();
        let placement = map.iter().enumerate().map(|(i, &v)| {
            occupied[i].is_none() && expansion_open(v)
                && tile_rows.get((v % 100) as usize).is_some_and(|row| !flag(row, "BlocksBuilding"))
        }).collect();
        let vacant = occupied.iter().map(Option::is_none).collect();
        Self { walk, regions, queues, placement, vacant }
    }

    pub fn region(&self, p: Point) -> usize {
        index(p).map_or(0, |i| self.regions[i])
    }

    /// Whether no object covers the tile, not even one that can be walked on.
    pub fn vacant(&self, p: Point) -> bool { index(p).is_some_and(|i| self.vacant[i]) }

    /// Whether all these corners and sizes are on free ground, without overlap.
    pub fn fits(&self, rects: &[(Point, Point)]) -> bool {
        let mut free = self.placement.clone();
        rects.iter().all(|&(corner, size)| (0..size.y).all(|y| (0..size.x).all(|x| {
            index(corner + Point::new(x, y)).is_some_and(|i| std::mem::take(&mut free[i]))
        })))
    }

    pub fn can_place(&self, p: Point, w: i32, h: i32) -> bool {
        w > 0 && h > 0 && (0..h).all(|y| (0..w).all(|x| {
            index(p + Point::new(x, y)).is_some_and(|i| self.placement[i])
        }))
    }
}
