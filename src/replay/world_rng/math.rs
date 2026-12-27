use std::ops::{Add, AddAssign, Sub, Neg};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::replay) struct Point {
    pub x: i32,
    pub y: i32,
}
impl Point {
    pub const fn new(x: i32, y: i32) -> Self { Self { x, y } }
    pub fn squared(self) -> i32 { self.x.wrapping_mul(self.x).wrapping_add(self.y.wrapping_mul(self.y)) }
    pub fn length(self) -> i32 {
        (i64::from(self.x).pow(2) + i64::from(self.y).pow(2)).isqrt() as i32
    }
    pub fn scaled(self, numerator: i32, denominator: i32) -> Self {
        Self::new(self.x.wrapping_mul(numerator) / denominator, self.y.wrapping_mul(numerator) / denominator)
    }
    pub fn push(self, strength: i32) -> Self {
        let radius = self.length();
        if radius == 0 { Self::default() } else { self.scaled(strength, radius) }
    }
    pub fn angle(self) -> i32 {
        let (x, y) = (self.x, self.y);
        let (ax, ay) = (x.abs(), y.abs());
        let t = |p: i32, q: i32| ATAN[(p * 128 / q) as usize];
        if x == 0 && y == 0 { 0 }
        else if x > 0 && y >= 0 { if y < x { t(y, x) } else { 90 - t(x, y) } }
        else if x <= 0 && y > 0 { if ax < y { 90 + t(ax, y) } else { 180 - t(y, ax) } }
        else if x < 0 && y <= 0 { if ay < ax { 180 + t(ay, ax) } else { 270 - t(ax, ay) } }
        else if ax < ay { 270 + t(ax, ay) }
        else { (360 - t(ay, ax)) % 360 }
    }
    pub fn heading(degrees: i32, magnitude: i32) -> Self {
        Self::new(sin(degrees + 90, magnitude), sin(degrees, magnitude))
    }
}
impl Add for Point {
    type Output = Self;
    fn add(self, other: Self) -> Self { Self::new(self.x.wrapping_add(other.x), self.y.wrapping_add(other.y)) }
}
impl AddAssign for Point { fn add_assign(&mut self, other: Self) { *self = *self + other; } }
impl Sub for Point {
    type Output = Self;
    fn sub(self, other: Self) -> Self { Self::new(self.x.wrapping_sub(other.x), self.y.wrapping_sub(other.y)) }
}
impl Neg for Point {
    type Output = Self;
    fn neg(self) -> Self { Self::new(self.x.wrapping_neg(), self.y.wrapping_neg()) }
}

pub(super) fn angle_difference(a: i32, b: i32) -> i32 {
    let d = (a - b).rem_euclid(360);
    d.min(360 - d)
}
fn sin(degrees: i32, magnitude: i32) -> i32 {
    let d = degrees.rem_euclid(360);
    let s = if d < 180 { SIN[d.min(180 - d) as usize] }
        else { -SIN[(d - 180).min(360 - d) as usize] };
    s * magnitude / 1024
}
const SIN: [i32; 91] = [
    0,18,36,54,71,89,107,125,143,160,178,195,213,230,248,265,282,299,316,333,350,367,384,400,416,433,449,465,
      481,496,512,527,543,558,573,587,602,616,630,644,658,672,685,698,711,724,737,749,761,773,784,796,807,818,828,839,849,
      859,868,878,887,896,904,912,920,928,935,943,949,956,962,968,974,979,984,989,994,998,1002,1005,1008,1011,1014,1016,
      1018,1020,1022,1023,1023,1024,1024
];
const ATAN: [i32; 129] = [
    0,0,1,1,2,2,3,3,4,4,4,5,5,6,6,7,7,8,8,8,9,9,10,10,11,11,11,12,12,13,13,14,14,14,15,15,16,16,17,17,17,18,18,
      19,19,19,20,20,21,21,21,22,22,22,23,23,24,24,24,25,25,25,26,26,27,27,27,28,28,28,29,29,29,30,30,30,31,31,31,32,32,32,
      33,33,33,34,34,34,35,35,35,35,36,36,36,37,37,37,37,38,38,38,39,39,39,39,40,40,40,40,41,41,41,41,42,42,42,42,43,43,43,
      43,44,44,44,44,45,45,45
];
