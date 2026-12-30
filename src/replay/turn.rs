//! Applying a client turn, command by command.
use super::*;

impl Replay {
    /// Work on candidates; the account store commits this session state only
    /// after its matching home replacement is durable.
    pub fn apply(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8]) -> Vec<ReplayNote> {
        self.apply_own(home, turn, body, false)
    }

    pub(crate) fn apply_market_turn(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8]) -> Vec<ReplayNote> {
        if self.is_lake() {
            self.apply_lake(home, turn, body)
        } else if self.is_town() {
            self.apply_town(home, turn, body)
        } else {
            self.apply_own(home, turn, body, true)
        }
    }

    fn apply_own(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8], market_only: bool) -> Vec<ReplayNote> {
        if self.greg_visit.is_some() {
            return self.apply_greg(home, turn, body);
        }
        if self.seen.contains(body) {
            tracing::debug!(
                turn_tick = turn.a,
                "duplicate turn ignored; no commands applied twice"
            );
            return vec![ReplayNote::duplicate()];
        }
        self.resume_offer_timer(home);
        self.sync_help(home);
        self.sync_donations(home);
        request_board::age(home, now_ms());
        self.board_posts.clear();
        self.derby_events.clear();
        self.derby_claims.clear();
        let boat_before = derby::boat_count(home);
        achievements::refresh(home);
        for world in &mut self.worlds {
            world.update_home(&home.avatar_stats, &self.extra["Bits"]);
        }
        let mut notes = Vec::new();
        // Development policy: arrival order wins. No divergence or tick check
        // is allowed to disable this simulation's replay context.
        if self.last_turn.is_some_and(|last| turn.a <= last) {
            tracing::debug!(turn_tick=turn.a,last_tick=?self.last_turn,"non-increasing turn tick; continuing replay in arrival order");
        }
        for (command_index, command) in turn.decoded.iter().enumerate() {
            if let Some(tick) = command.tick() {
                achievements::advance_timed(home, self.clock_tick, tick);
                let elapsed = self.advance_farm(home, tick, &mut notes);
                if elapsed > 0 {
                    market::advance(home, elapsed, false);
                }
            }
            // Tutorial rows are saved by the account store, in every area.
            if market_only && matches!(command.command_type(), 34 | 35) {
                continue;
            }
            if market_only && !matches!(command.command_type(), 30..=32 | 36 | 37 | 52 | 212..=216) {
                notes.push(ReplayNote::command(NoteKind::Unsupported, command_index, command, "unsupported in own away area"));
                continue;
            }
            // Saved animals that have left the farm in every world are gone.
            let worlds = &self.worlds;
            self.objects.retain(|o| o.instance / 100000 != 45 || worlds.iter().any(|world| world.has_ambient(o.instance)));
            let from_storage = match command {
                TurnCommand::Schema { command_type: 4, fields, .. } => fields.first().and_then(Value::as_u64)
                    .and_then(|id| u32::try_from(id).ok())
                    .is_some_and(|id| has_stored_decoration(id, home).unwrap_or(false)),
                _ => false,
            };
            let mut candidate = self.clone();
            let mut next_home = home.clone();
            let result = if market_only {
                match command {
                    TurnCommand::Schema { command_type: kind @ 212..=216, fields, .. } => {
                        candidate.booster_command(&mut next_home, *kind, fields, candidate.away_mode)
                    }
                    TurnCommand::Schema { command_type, fields, .. } => candidate.extended_command(&mut next_home, *command_type, fields).map(|_| ()),
                    _ => Err(anyhow::anyhow!("market command fields unavailable")),
                }
            } else {
                candidate.execute(&mut next_home, command)
            };
            match result {
                Ok(()) => {
                    for world in &mut candidate.worlds {
                        if !market_only {
                            world.update_objects(&self.objects, &candidate.objects, command, from_storage);
                        }
                        world.update_home(&next_home.avatar_stats, &candidate.extra["Bits"]);
                    }
                    if !candidate.layout_steps.is_empty() {
                        candidate.run_layout_steps();
                        candidate.save_objects(&mut next_home);
                    }
                    for (kind, warning) in candidate.warnings.drain(..) {
                        notes.push(ReplayNote::command(kind, command_index, command, format!("{warning}; known effects applied, replay continues")));
                    }
                    tracing::debug!(turn_tick=turn.a,command_index,command_type=command.command_type(),meaning=command.meaning(),
                        stats_changes=?stat_changes(&home.avatar_stats,&next_home.avatar_stats),
                        objects_before=self.objects.len(),objects_after=candidate.objects.len(),
                        "replayed command into candidate home; account store will commit the snapshot");
                    if !market_only {
                        candidate.note_derby_command(home, &next_home, command);
                    }
                    *self = candidate;
                    achievements::refresh(&mut next_home);
                    *home = next_home;
                }
                Err(error) => {
                    // The client has run this command even if the server
                    // rejects it, so its animations and draws still count.
                    if !market_only {
                        for world in &mut self.worlds {
                            world.update_objects(&self.objects, &self.objects, command, from_storage);
                        }
                    }
                    let note = ReplayNote::failed(command_index, command, &error);
                    tracing::debug!(turn_tick=turn.a,command_index,command_type=command.command_type(),reason=%note,"command effects rolled back; skipping only this command and continuing replay");
                    notes.push(note);
                }
            }
        }
        if turn.decoded.len() != turn.n as usize || !turn.raw_remainder.is_empty() {
            notes.push(ReplayNote::turn(NoteKind::Undecodable, "unknown/truncated command or optional tail retained raw; replay continues on the next packet"));
        }
        achievements::advance_timed(home, self.clock_tick, turn.a);
        let elapsed = self.advance_farm(home, turn.a, &mut notes);
        market::advance(home, elapsed, false);
        if !market_only {
            // The delivered home may hold orders the stored one does not.
            home.predefined_orders = self.predefined_orders;
            home.special_order_slots = self.special_order_slots.clone();
            home.order_board_unlocked = self.order_board_unlocked;
        }
        self.note_derby_boat(boat_before, derby::boat_count(home));
        self.save_objects(home);
        if home.roadside_saved_at_ms.is_some() {
            home.roadside_saved_at_ms = Some(now_ms());
        }
        if self.extra["TruckTravel"].as_u64().unwrap_or(0) > 0
            || home.timer_saved_at_ms.is_some()
            || home.avatar_stats.contains_key(&1900070)
            || boosters::has_active(home)
            || achievements::has_timed_events(home)
            || self
                .objects
                .iter()
                .any(|o| timers::has_running(&o.value) || timers::remaining(&o.state["Timer"]) > 0)
        {
            home.timer_saved_at_ms = Some(now_ms());
        }
        self.seen.insert(body.to_vec());
        if self.seen.len() > 256 {
            self.seen.pop_first();
        }
        self.last_turn = Some(turn.a);
        notes
    }
}
