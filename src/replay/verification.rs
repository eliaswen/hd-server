//! Comparing the simulation with the client's turn checksums.
use super::*;

impl Replay {
    /// Compare the prediction before attempting recovery. The corrected word
    /// applies only to future ticks; animation state is retained as-is.
    pub(crate) fn check_checksum(&mut self, home: &HomeData, tick: u32, client: u32) -> Result<Option<ChecksumCheck>> {
        if self.greg_visit.is_some() {
            return Ok(None);
        }
        self.advance_world_to(tick);
        let predicted = self.worlds[0].rng.state;
        let visitors = self.worlds[0].checksum(&self.objects);
        let estimate = checksum::estimate_for(home, self.clock, tick, predicted, &visitors, self.avatar_id)?;
        if tick < self.clock_tick || tick < self.rng_tick {
            self.rng_synchronized = false;
            return Ok(Some(ChecksumCheck::Unsolved { estimate, predicted, reason: "stale turn tick" }));
        }
        let elapsed = tick.saturating_sub(self.rng_tick);
        let mut matches = Vec::new();
        for (i, world) in self.worlds.iter().enumerate() {
            if checksum::estimate_for(home, self.clock, tick, world.rng.state, &world.checksum(&self.objects), self.avatar_id)? == client {
                matches.push(i);
            }
        }
        if !matches.is_empty() {
            let previous_count = self.worlds.len();
            let state = self.worlds[matches[0]].rng;
            let mut index = 0;
            self.worlds.retain(|_| {
                let keep = matches.contains(&index);
                index += 1;
                keep
            });
            let startup = (previous_count > 1 && self.worlds.len() == 1)
                .then(|| self.worlds[0].board_draws);
            let draws = state.draws.saturating_sub(self.confirmed_rng.draws);
            // An early turn can match several schedules. Keep the prior
            // anchor if the matching checksum admits different RNG words.
            if self.worlds.iter().all(|world| world.rng.state == state.state) {
                self.confirmed_rng = state;
                self.rng_tick = tick;
            }
            return Ok(Some(ChecksumCheck::Matched {
                checksum: client, state: state.state, draws, total_draws: state.draws,
                synchronized: self.rng_synchronized, startup,
            }));
        }
        self.rng_synchronized = false;
        let Some((rng, draws)) = checksum::recover_for(home, self.clock, tick, client, self.confirmed_rng, elapsed, &visitors, self.avatar_id)? else {
            return Ok(Some(ChecksumCheck::Unsolved { estimate, predicted, reason: "no reachable RNG state" }));
        };
        // If startup could not be calibrated, continue with the first
        // remaining schedule (the common 13 board draws).
        self.worlds.truncate(1);
        self.worlds[0].rng = rng;
        self.confirmed_rng = rng;
        self.rng_tick = tick;
        Ok(Some(ChecksumCheck::Recovered {
            checksum: checksum::estimate_for(home, self.clock, tick, rng.state, &visitors, self.avatar_id)?,
            estimate, predicted, state: rng.state, draws, total_draws: rng.draws,
        }))
    }

    pub(crate) fn advance_visit(&mut self, tick: u32) {
        self.advance_to(tick);
    }

    pub(crate) fn visit_checksum(&mut self, home: &HomeData, tick: u32, client: u32) -> Result<Option<u32>> {
        let objects = world_rng::visit_checksum(&self.objects);
        let mut predicted = None;
        let mut matching = Vec::new();
        for (index, world) in self.worlds.iter().enumerate() {
            let checksum = checksum::estimate_visit(home, self.clock, tick, world.rng.state, &objects, self.avatar_id)?;
            predicted.get_or_insert(checksum);
            if checksum == client { matching.push(index); }
        }
        if !matching.is_empty() {
            let mut index = 0;
            self.worlds.retain(|_| {
                let keep = matching.contains(&index);
                index += 1;
                keep
            });
            Ok(Some(client))
        } else {
            Ok(predicted)
        }
    }
}
