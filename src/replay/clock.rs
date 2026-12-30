//! Farm time: offline catch-up and advancing to a turn's tick.
use super::*;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn normalize_saved_trees(home: &mut HomeData) {
    if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
        let mut states = home.replay_state.get_mut("ObjectStates")
            .and_then(Value::as_array_mut).into_iter().flatten();
        for object in objects {
            let mut empty = json!({});
            fruit_trees::normalize_saved(object, states.next().unwrap_or(&mut empty));
        }
    }
}

/// Prepare a copy at delivery time. Stored homes are not silently rewritten
/// on login; the next replayed turn saves the newly advanced timer snapshot.
pub fn elapsed_home(mut home: HomeData, now: u64) -> HomeData {
    market::catch_up(&mut home, now);
    elapsed_farm(home, now)
}

pub(super) fn elapsed_farm(mut home: HomeData, now: u64) -> HomeData {
    home.clock = u32::try_from(now / 1000).unwrap_or(0);
    normalize_saved_trees(&mut home);
    request_board::age(&mut home, now);
    if let Some(saved) = home.timer_saved_at_ms {
        let ticks = now.saturating_sub(saved) / 66;
        let rules = mastery::Rules::of(&home);
        orders::advance_travel(&mut home.replay_state, ticks.saturating_mul(66 * 30));
        let travel = home.replay_state["TruckTravel"].as_u64().unwrap_or(0);
        if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
            let states = home.replay_state["ObjectStates"].as_array_mut();
            let mut states = states.into_iter().flatten();
            let mut mastery = rules.progress(&*objects).offline();
            for object in objects.iter_mut() {
                timers::advance_object(object, ticks, &mut mastery);
                orders::apply_travel(object, travel);
                if let Some(state) = states.next() {
                    timers::advance_state(state, ticks);
                }
            }
            world_rng::tom::catch_up(objects, ticks);
        }
        if let Err(error) = boat::offline(&mut home, ticks) { tracing::warn!(%error, "boat catch-up failed"); }
        achievements::age_timed(&mut home, ticks);

        boosters::age_manager(&mut home, ticks);
        offers::age_offline(&mut home, ticks);
        home.timer_saved_at_ms = Some(saved.saturating_add(ticks * 66));
    }
    home
}

/// Development action: run every server-simulated object timer to completion
/// (crops, animals, construction, production queues, order slots, fruit-tree
/// growth and private object timers). Visitor spawning is not touched.
pub fn finish_timers(home: &mut HomeData) {
    lake::finish_timers(home);
    town::finish_timers(home);
    normalize_saved_trees(home);
    market::advance(home, u64::MAX, true);
    let rules = mastery::Rules::of(home);
    orders::advance_travel(&mut home.replay_state, u64::MAX);
    if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
        let states = home.replay_state["ObjectStates"].as_array_mut();
        let mut states = states.into_iter().flatten();
        let mut mastery = rules.progress(&*objects).offline();
        for object in objects.iter_mut() {
            orders::apply_travel(object, 0);
            timers::advance_object(object, u64::MAX, &mut mastery);
            if let Some(state) = states.next() {
                timers::advance_state(state, u64::MAX);
            }
        }
        world_rng::tom::finish(objects);
        world_rng::wheel::finish(objects);
    }
}

impl Replay {
    pub(super) fn advance_world_to(&mut self, tick: u32) {
        for world in &mut self.worlds {
            if !world.advance_to(tick) {
                self.rng_synchronized = false;
            }
        }
    }

    /// Interleave live helper work with the world's odd pass. Other animations
    /// run first; class 181's slow decisions see this tick's completed work.
    pub(super) fn advance_helper_tick(&mut self, home: &mut HomeData, notes: &mut Vec<ReplayNote>, work: bool) -> u64 {
        let tick = self.clock_tick + 1;
        let inputs = self.helper_walk_inputs(home);
        for world in &mut self.worlds {
            world.helper_inputs(inputs);
            world.begin_step();
        }
        let odd = self.clock_tick & 1 != 0;
        let elapsed = self.advance_objects_to(tick, &mut self.mastery(home));
        if odd && work { self.run_helpers(home, 1, notes); }
        let inputs = self.helper_walk_inputs(home);
        for world in &mut self.worlds {
            world.helper_inputs(inputs);
            world.finish_step();
        }
        if let Err(error) = self.advance_boat_from(home, tick - 1, tick) {
            notes.push(ReplayNote::simulation(format!("boat timer: {error:#}")));
        }
        elapsed
    }

    /// Advances without mastery, for farms this session does not produce on.
    pub(super) fn advance_to(&mut self, tick: u32) -> u64 {
        self.advance_with(tick, mastery::Progress::default())
    }

    pub(super) fn advance_with(&mut self, tick: u32, mut mastery: mastery::Progress) -> u64 {
        if tick <= self.clock_tick {
            return 0;
        }
        self.advance_world_to(tick);
        self.advance_objects_to(tick, &mut mastery)
    }

    fn advance_objects_to(&mut self, tick: u32, mastery: &mut mastery::Progress) -> u64 {
        orders::advance_travel(&mut self.extra, u64::from(tick - self.clock_tick) * 1000);
        let odd_units = u64::from(tick / 2 - self.clock_tick / 2);
        // Keep the established fractional clock for the older farm objects.
        let numerator = u64::from(tick - self.clock_tick) * 1000 + self.clock_fraction;
        let elapsed = numerator / (30 * 66);
        self.clock_fraction = numerator % (30 * 66);
        self.clock_tick = tick;
        for object in &mut self.objects {
            orders::apply_travel(&mut object.value, self.extra["TruckTravel"].as_u64().unwrap_or(0));
            timers::advance_object_with_odd(&mut object.value, elapsed, odd_units, mastery);
            timers::advance_state(&mut object.state, elapsed);
        }
        elapsed
    }
}
