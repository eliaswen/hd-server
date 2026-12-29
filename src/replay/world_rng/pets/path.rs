//! The game uses an accumulating estimate and a specific heap tie order.
use super::{Point, grid::{self, Grid, HEIGHT, WIDTH}};

#[derive(Clone, Debug, Default)]
pub(in crate::replay::world_rng) struct Path {
    pub nodes: Vec<usize>,
    segment: usize,
    progress: i32,
    start: Point,
    pub end: Point,
}

impl Path {
    pub fn active(&self) -> bool { self.segment < self.nodes.len() }

    pub fn build(&mut self, grid: &Grid, start: Point, end: Point, cap: usize) {
        let from = start.scaled(1, 512);
        let to = end.scaled(1, 512);
        let goal = grid::index(Point::new(to.x.clamp(0, WIDTH - 1), to.y.clamp(0, HEIGHT - 1))).unwrap();
        let origin = grid::index(from);
        let found = origin.filter(|&i| grid.walk[goal] && grid.regions[i] != 0 && grid.regions[i] == grid.regions[goal])
            .map(|i| search(&grid.walk, i, goal)).unwrap_or_default();
        let nodes = if found.len() < 2 || found.len() - 1 > cap {
            vec![origin.unwrap_or(0), goal]
        } else {
            found
        };
        if nodes.len() <= cap { self.nodes = nodes; }
        self.segment = 0;
        self.progress = 0;
        self.start = start;
        self.end = end;
    }

    pub fn append(&mut self, end: Point, cap: usize) {
        if self.nodes.len() < cap {
            let tile = end.scaled(1, 512);
            self.nodes.push((tile.y * WIDTH + tile.x) as usize);
            self.end = end;
        }
    }

    fn point(&self, i: usize) -> Point {
        if i == 0 { return self.start; }
        if i + 1 >= self.nodes.len() { return self.end; }
        grid::tile(self.nodes[i]).scaled(512, 1) + Point::new(256, 256)
    }

    pub fn walk(&mut self, pos: Point, mut budget: i32, stop: bool) -> Point {
        if !self.active() || budget <= 0 { return pos; }
        loop {
            let i = self.segment;
            let (a, b) = (self.point(i), self.point(i + 1));
            let squared = (b - a).squared();
            let len = if squared < 0 { -1 } else { (squared as u32).isqrt() as i32 };
            self.progress = self.progress.wrapping_add(budget);
            if self.progress < len {
                let (p0, p3) = (self.point(i.saturating_sub(1)), self.point(i + 2));
                return Point::new(
                    curve(p0.x, a.x, b.x, p3.x, self.progress, len),
                    curve(p0.y, a.y, b.y, p3.y, self.progress, len),
                );
            }
            self.progress = 0;
            self.segment += 1;
            if self.segment + 1 >= self.nodes.len() || stop {
                *self = Self::default();
                return b;
            }
            budget -= len;
            if budget <= 0 { return b; }
        }
    }
}

fn curve(p0: i32, p1: i32, p2: i32, p3: i32, t: i32, len: i32) -> i32 {
    let t2 = t.wrapping_mul(t) / len;
    let t3 = t2.wrapping_mul(t) / len;
    let a = ((p2 - p0).wrapping_mul(t) / len).wrapping_add(2 * p1);
    let b = (2 * p0 - 5 * p1 + 4 * p2 - p3).wrapping_mul(t2) / len;
    let c = (3 * (p1 - p2) - p0 + p3).wrapping_mul(t3) / len;
    a.wrapping_add(b).wrapping_add(c) / 2
}

fn search(walk: &[bool], start: usize, goal: usize) -> Vec<usize> {
    let mut keys = vec![0u16; walk.len()];
    let mut parent = vec![None; walk.len()];
    let mut closed = vec![false; walk.len()];
    let mut heap = Vec::new();
    let mut current = start;
    let target = grid::tile(goal);
    while current != goal {
        closed[current] = true;
        let pos = grid::tile(current);
        let mut relax = |dx, dy, cost: i32| {
            let p = pos + Point::new(dx, dy);
            let Some(i) = grid::index(p).filter(|&i| walk[i] && !closed[i]) else { return false };
            if parent[i].is_none() {
                let d = p - target;
                keys[i] = (i32::from(keys[current]) + cost + 5 * (d.x.abs() + d.y.abs())).min(65535) as u16;
                parent[i] = Some(current);
                heap.push(i);
                let mut child = heap.len() - 1;
                while child > 0 {
                    let above = (child - 1) / 2;
                    if keys[heap[child]] >= keys[heap[above]] { break; }
                    heap.swap(child, above);
                    child = above;
                }
            }
            true
        };
        let up = relax(0, -1, 5);
        let down = relax(0, 1, 5);
        let left = relax(-1, 0, 5);
        let right = relax(1, 0, 5);
        if up || left { relax(-1, -1, 14); }
        if left || down { relax(-1, 1, 7); }
        if down || right { relax(1, 1, 14); }
        if up || right { relax(1, -1, 7); }
        let Some(last) = heap.pop() else { return Vec::new() };
        current = last;
        if !heap.is_empty() {
            current = std::mem::replace(&mut heap[0], last);
            let mut i = 0;
            loop {
                let mut best = i;
                for child in [2 * i + 2, 2 * i + 1] {
                    if child < heap.len() && keys[heap[child]] < keys[heap[best]] { best = child; }
                }
                if best == i { break; }
                heap.swap(i, best);
                i = best;
            }
        }
    }
    let mut route = vec![goal];
    while let Some(previous) = parent[current] {
        route.push(previous);
        current = previous;
    }
    route.reverse();
    route
}
