use super::{LogicRandom, Point, math::angle_difference};

#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    pub center: Point,
    pub radius_squared: i32,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Lists {
    pub avoid: Vec<Entry>,
    pub attract: Vec<Entry>,
    pub land: Vec<Entry>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Animal {
    pub kind: usize,
    pub position: Point,
    pub instance: Option<u32>,
    /// The client's instance ID, which also counts animals the server never saved.
    pub client_id: Option<u32>,
    pub heading: i32,
    pub goal: Point,
    pub leaving: bool,
    state: i32,
    pub speed: i32,
    scale: i32,
    lift: i32,
    turn: i32,
    climb: i32,
    turn_timer: i32,
    speed_timer: i32,
    climb_timer: i32,
    motion_ticks: i32,
    avoid_timer: i32,
    animation_timer: i32,
    avoid_scan: i32,
    attract_scan: i32,
    land_scan: i32,
    nearby: Option<usize>,
    away_count: i32,
    away_vector: Point,
    attract_vector: Point,
    land_vector: Point,
    push: Point,
    avoid_active: bool,
    attract_active: bool,
    land_active: bool,
    near_avoid: bool,
    found_attract: bool,
    inside_attract: bool,
    found_land: bool,
    previous_land: bool,
    wave_ending: bool,
    fleeing_frog: bool,
    pub sees_truck: bool,
}

impl Animal {
    pub fn new(kind: usize, scale: i32, position: Point, rng: &mut LogicRandom) -> Self {
        let offset = [20, 80, 20, 26, 26][kind];
        Self {
            kind, position, scale,
            speed: (rng.draw(12) + offset) * scale / 100,
            heading: rng.draw(360) * 8,
            lift: if kind == 0 { 160 } else { 8 },
            avoid_scan: 2, attract_scan: 4, sees_truck: true,
            ..Self::default()
        }
    }

    /// Fly towards `goal`, as set by command 50 (0x62d4a8).
    pub fn aim(&mut self, goal: Point) {
        self.goal = goal;
        self.heading = (goal - self.position).angle() * 8;
    }

    /// The remembered object is an index into the lists, so rebuilding the
    /// lists clears it (0x0a26ee).
    pub fn forget_nearby(&mut self) { self.nearby = None; }

    pub fn give_lists(&mut self) {
        self.avoid_active = true;
        self.attract_active = true;
        self.land_active = true;
    }

    #[cfg(test)]
    pub fn rest_for(&mut self, ticks: i32) { self.state = 3; self.turn_timer = ticks; }
    #[cfg(test)]
    pub fn rest_left(&self) -> i32 { self.turn_timer }

    /// A resting bird takes off and a landing one gives up (0x22e698).
    pub fn startle(&mut self) {
        if self.kind != 1 { return; }
        match self.state {
            3 => self.turn_timer = 0,
            4 => { self.state = 0; self.lift = 8; }
            _ => {}
        }
    }

    fn limit_speed(&mut self) {
        let (lo, hi) = [(10, 44), (80, 120), (16, 28), (24, 36), (0, 0)][self.kind];
        self.speed = self.speed.clamp(lo, hi) * self.scale / 100;
    }

    /// A tapped animal picks a new direction at once. All but birds also
    /// speed up (0x59b8da).
    pub fn tap(&mut self) {
        self.turn_timer = 0;
        if self.kind != 1 {
            self.speed = 999_999;
            self.limit_speed();
        }
    }

    fn rest(&self, rng: &mut LogicRandom) -> i32 {
        let (bound, base) = [(400, 100), (1500, 1000), (200, 100), (70, 20), (70, 20)][self.kind];
        rng.draw(bound) + base
    }

    fn scan_attract(&mut self, lists: &Lists) {
        self.attract_scan += 1;
        if self.attract_scan < 6 { return; }
        self.attract_scan = 0;
        self.found_attract = false;
        self.inside_attract = false;
        if !self.attract_active { return; }
        let mut best = 1 << 30;
        for entry in &lists.attract {
            let d = entry.center - self.position;
            let distance = d.squared();
            if distance < best {
                self.found_attract = true;
                self.attract_vector = d;
                best = distance;
            }
            if distance < entry.radius_squared {
                self.inside_attract = true;
            }
        }
    }

    fn scan_avoid(&mut self, lists: &Lists) {
        self.avoid_scan += 1;
        if self.avoid_scan < 6 { return; }
        self.avoid_scan = 0;
        self.near_avoid = false;
        if !self.avoid_active { return; }
        if let Some(entry) = self.nearby.and_then(|i| lists.avoid.get(i)) {
            let d = self.position - entry.center;
            if d.squared() < entry.radius_squared {
                self.avoid_timer = 8;
                self.away_vector = d;
                self.near_avoid = true;
                return;
            }
        }
        self.nearby = None;
        let mut best = 1 << 30;
        for (i, entry) in lists.avoid.iter().enumerate() {
            let d = self.position - entry.center;
            let distance = d.squared();
            if distance < entry.radius_squared && distance < best {
                self.avoid_timer = 8;
                self.away_vector = d;
                self.nearby = Some(i);
                best = distance;
                self.near_avoid = true;
            }
        }
    }

    fn scan_land(&mut self, position: Point, lists: &Lists) {
        self.land_scan += 1;
        if self.land_scan < 6 { return; }
        self.land_scan = 0;
        self.found_land = false;
        if !self.land_active { return; }
        for entry in &lists.land {
            if self.goal != Point::default() && entry.center != self.goal { continue; }
            let d = entry.center - position;
            if d.squared() < entry.radius_squared {
                self.land_vector = d + Point::new(60, 60);
                self.found_land = true;
                return;
            }
        }
    }

    fn near_truck(&mut self, truck: Option<Point>) -> bool {
        let Some(truck) = truck.filter(|_| self.sees_truck) else { return false };
        let d = self.position - truck;
        // The client compares the squared distance as unsigned.
        if d.squared() as u32 > 0x3fffff { return false; }
        self.avoid_timer = 8;
        self.away_vector = d;
        true
    }

    fn turn_away(&mut self, direction: Point, rng: &mut LogicRandom) {
        self.state = 3;
        self.turn_timer = self.rest(rng);
        self.speed = 16;
        self.heading = (rng.draw(180) + direction.angle()) * 8 - 720;
        let old = self.away_count;
        self.away_count += 1;
        if self.kind == 3 { self.fleeing_frog = true; }
        else if old >= 10 { self.attract_active = false; }
    }

    fn animation(&mut self, delta: Point) {
        if delta.x != delta.y && self.kind != 0 && (self.kind == 1 || self.animation_timer <= 0) {
            self.animation_timer = 20;
        }
    }

    pub fn tick(&mut self, lists: &Lists, truck: Option<Point>, rng: &mut LogicRandom) {
        let k = self.kind;
        let Point { x, y } = self.position;
        self.turn_timer -= 1;
        self.animation_timer -= 1;
        self.avoid_timer -= 1;
        if k == 4 {
            self.motion_ticks += 1;
            if self.motion_ticks > 109 { self.leaving = true; return; }
        }
        if k == 3 {
            self.scan_attract(lists);
            if self.state != 3 {
                self.motion_ticks += 1;
                if self.motion_ticks > 17 {
                    self.state = 3;
                    self.turn_timer = self.rest(rng);
                    self.nearby = None;
                    self.scan_avoid(lists);
                    self.heading = if self.near_avoid { self.away_vector.angle() * 8 }
                        else if !self.wave_ending { rng.draw(360) * 8 }
                        else if self.found_attract { self.attract_vector.angle() * 8 }
                        else { 1440 };
                }
            }
            if self.state == 3 {
                if x < -512 || self.inside_attract { self.leaving = true; return; }
                if self.fleeing_frog {
                    self.motion_ticks += 1;
                    if self.motion_ticks > 19 {
                        self.fleeing_frog = false;
                        self.turn_timer = self.rest(rng);
                    }
                }
            }
        }
        match self.state {
            1 | 2 => {
                if self.goal == Point::default() {
                    self.heading += if self.state == 1 { self.turn } else { -self.turn };
                }
            }
            3 => {
                if self.turn_timer > 0 {
                    if matches!(k, 2 | 3) && self.near_truck(truck) { self.state = 0; self.motion_ticks = 0; }
                    return;
                }
                match k {
                    0 => { self.climb = rng.draw(8) + 2; self.climb_timer = 25; self.lift = 8; }
                    1 => {
                        self.motion_ticks = 0;
                        self.state = 5;
                        self.lift = 8;
                        self.climb = rng.draw(8) + 2;
                        self.climb_timer = 25;
                        let mut h = rng.draw(360);
                        while h == 45 || (135..=315).contains(&h) { h = (h + 1) % 360; }
                        self.heading = h * 8;
                        return;
                    }
                    _ => { self.state = 0; self.motion_ticks = 0; }
                }
            }
            4 => {
                self.motion_ticks += 1;
                if self.motion_ticks > 84 { self.state = 3; self.goal = Point::default(); return; }
                self.position += self.land_vector.scaled(1, 85);
                return;
            }
            5 => {
                self.motion_ticks += 1;
                self.heading += self.turn;
                let magnitude = (((self.motion_ticks << 12) / 110 * self.speed) >> 12) + 1;
                let delta = Point::heading(self.heading / 8, magnitude);
                self.position += delta;
                self.animation(delta);
                if self.motion_ticks >= 110 { self.state = 0; }
                return;
            }
            _ => {}
        }
        if !self.leaving && k != 4 {
            let extra = if k < 2 { 5120 } else { 0 };
            let y_max = 18944 + extra - if k == 2 { 500 } else { 0 };
            if y < -7680 || x < -7680 || x > 32256 + extra || y > y_max {
                self.leaving = true;
                return;
            }
        }
        self.scan_avoid(lists);
        let truck = k != 1 && self.near_truck(truck);
        if truck { self.near_avoid = true; }
        self.scan_attract(lists);
        if self.turn_timer <= 0 {
            self.state = match k { 0 | 1 => rng.draw(2) + 1, 2 => rng.draw(3), _ => 0 };
            self.turn = match k {
                0 => 8 * rng.draw(20) + 16,
                1 => { let r = rng.draw(3); if r != 0 { 16 * r } else { 2 * rng.draw(8) } }
                2 => 8 * rng.draw(6),
                _ => 0,
            };
            let q = self.turn >> 3;
            self.turn_timer = match k {
                0 => rng.draw(180 - 12 * q) >> 1,
                1 => rng.draw(100 - 30 * q) >> 1,
                2 => (rng.draw(400 - 200 * q) + 10).max(10) >> 1,
                _ => rng.draw(60),
            };
        }
        self.speed_timer -= 1;
        if self.speed_timer <= 0 {
            let r = match k { 0 => rng.draw(18) - 8, 1 => rng.draw(34) - 16, 4 => 0, _ => rng.draw(10) - 4 };
            self.speed += r * self.scale / 100;
            self.limit_speed();
            self.speed_timer = match k { 0 => rng.draw(15), 1 => rng.draw(90) + 30, _ => rng.draw(45) + 15 };
        }
        self.climb_timer -= 1;
        if self.climb_timer <= 0 {
            if k == 0 { self.climb += rng.draw(10) - 4; }
            if k == 1 {
                if rng.draw(3) == 0 { self.climb += rng.draw(19) - 10; }
                else {
                    let r = rng.draw(6);
                    let up = if self.lift <= 399 { r != 0 } else { r == 0 };
                    self.climb += if up { 14 } else { -14 };
                }
            }
            let limit = if k == 1 { 16 } else { 8 };
            self.climb = self.climb.clamp(-limit, limit);
            self.climb_timer = match k { 0 => rng.draw(5), 1 => rng.draw(2) + 5, _ => 999 };
        }
        let mut delta = Point::heading(self.heading / 8, self.speed);
        if self.near_avoid || (self.avoid_timer > 0 && k <= 1) {
            if truck {
                delta += self.away_vector.push(64);
            } else if k == 2 || k == 3 {
                if angle_difference((-self.away_vector).angle(), delta.angle()) <= 119 {
                    self.turn_away(self.away_vector, rng);
                    return;
                }
            } else {
                delta += self.away_vector.push(32);
                self.attract_active = false;
            }
        } else if self.avoid_timer <= 0 {
            delta += self.push;
        }
        if k == 2 || (k == 3 && !self.wave_ending) {
            if k == 2 && delta.x < 0 && x + delta.x < 0 {
                self.turn_away(Point::new(256, 0), rng); return;
            }
            if delta.y < 0 && y + delta.y < 0 {
                self.turn_away(Point::new(0, 256), rng); return;
            }
            if delta.x > 0 && x + delta.x >= 0x6001 {
                self.turn_away(Point::new(-256, 0), rng); return;
            }
        }
        if self.found_attract && !self.inside_attract && !self.near_avoid && k != 3 && self.state != 3 {
            delta += self.attract_vector.push(16);
        }
        let old = self.lift;
        self.lift = (self.lift + self.climb).clamp(0, 792);
        if self.lift == 0 && old != 0 && k == 1 { self.climb_timer = 90; self.climb = 0; }
        let next = self.position + delta;
        self.scan_land(next, lists);
        let distance = self.land_vector + next - self.goal;
        let close = self.found_land && self.goal != Point::default() && distance.x.abs() < 100 && distance.y.abs() < 100;
        if close { self.climb = -32; }
        if self.lift == 0 {
            let inside = next.x > 0;
            if k == 0 {
                if (self.land_active && !lists.land.is_empty() && !(self.found_land && !self.previous_land)) || !inside || self.near_avoid {
                    self.climb = rng.draw(8) + 2;
                    self.climb_timer = 25;
                    self.lift = 8;
                } else {
                    self.state = 3;
                    self.turn_timer = self.rest(rng);
                }
            }
            if k == 1 && self.found_land && (close || !self.previous_land) && inside && !self.near_avoid
                && angle_difference(self.heading >> 3, self.land_vector.angle()) <= 29
            {
                self.state = 4;
                self.motion_ticks = 0;
                self.turn_timer = self.rest(rng);
            }
        }
        self.animation(delta);
        self.previous_land = self.found_land;
        self.push = Point::default();
        self.position = next;
    }

    pub fn leave(&mut self, center: Point, map_height: i32) {
        if self.kind >= 3 { self.wave_ending = true; return; }
        self.attract_active = false;
        if self.kind != 2 { self.avoid_active = false; }
        if (self.state == 3 && !self.fleeing_frog) || self.kind == 1 || self.state == 4 { return; }
        let (d, multiplier) = if self.kind == 2 {
            (Point::new(center.x, 0x1e00 + map_height * 512) - self.position, 2)
        } else { (self.position - center, 1) };
        self.push = if d == Point::default() { Point::new(512, 512) }
            else { d.push(16).scaled(multiplier, 1) };
    }
}
