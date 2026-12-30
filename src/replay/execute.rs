//! Effects of one decoded client command, dispatched by command type.
use super::*;
use extended::int;

impl Replay {
    pub(super) fn execute(&mut self, home: &mut HomeData, command: &TurnCommand) -> Result<()> {
        if self.run_command(home, command)? {
            self.update_pets(command);
            self.fill_orders(home)?;
            self.save_objects(home);
        }
        Ok(())
    }

    /// Returns false when the command changed nothing, so orders are not
    /// refilled and the farm is not saved for it.
    fn run_command(&mut self, home: &mut HomeData, command: &TurnCommand) -> Result<bool> {
        match command {
            TurnCommand::Harvest { object_id, .. } => return self.harvest(home, *object_id),
            // The crop is credited on command 21; the client counts the harvest
            // towards a bonus drop here (0x6f922d).
            TurnCommand::FollowUp22 { object_id, .. } => {
                if self.position(*object_id).is_ok_and(|i| self.objects[i].harvested) {
                    self.drop_counter(home, "CounterFieldCollect", 1)?;
                }
            }
            TurnCommand::FollowUp23 { object_id, .. } => {
                let i = self.position(*object_id)?;
                ensure!(
                    self.objects[i].instance / 100000 == 4 && self.objects[i].harvested,
                    "clear requires credited harvest"
                );
                self.replace(i, 400000)?;
            }
            TurnCommand::Plant {
                object_id, data_id, ..
            } => self.plant(home, *object_id, *data_id)?,
            TurnCommand::Schema {
                command_type,
                fields,
                ..
            } => return self.run_schema_command(home, *command_type, fields),
            // Tutorial visitors and declined deals only change the simulation;
            // see `World::update_objects`.
            _ => {}
        }
        Ok(true)
    }

    /// Returns false when the command changed nothing (see [`Self::run_command`]).
    pub(super) fn run_schema_command(&mut self, home: &mut HomeData, command_type: u32, fields: &[Value]) -> Result<bool> {
        let int = |i: usize| int(fields, i);
        match command_type {
            3 => return self.move_object(fields),
            4 if matches!(int(0)?, 5600001 | 6300001 | 9500001 | 10600001 | 10700001 | 12400001 | 13000001 | 15400001) => {
                ensure!(fields.get(5) == Some(&json!(false)), "TempShopObject feature disabled (client error 0xb)");
                let mirrored = fields.get(4).and_then(Value::as_bool)
                    .context("placement mirrored flag missing or invalid")?;
                self.repair_fixed_building(home, u32::try_from(int(0)?)?, int(1)?, int(2)?, int(3)?, mirrored)?;
            }
            4 | 5 => self.purchase_object(home, command_type, fields)?,
            9 => self.feed_animal(home, int(0)?)?,
            10 => self.start_production(home, int(0)?, int(1)?)?,
            12 => self.instant_production(home, int(0)?, int(1)?)?,
            13 => self.collect_production(home, int(0)?)?,
            14 => self.collect_animal(home, int(0)?)?,
            15 => self.instant_animal(home, int(0)?)?,
            16 => self.instant_construction(home, int(0)?)?,
            17 => self.claim_construction(home, int(0)?)?,
            21 => {}
            24 => self.instant_crop(home, int(0)?)?,
            25 => return self.paint_part(home, fields),
            26 => self.mark_orders_seen(home, int(0)?)?,
            27 => self.trash_order(home, int(0)?)?,
            28 => self.complete_order(home, int(0)?)?,
            29 => self.speed_up_order(home, int(0)?)?,
            33 => self.acknowledge_order_unlock(home, int(0)?)?,
            40 => self.complete_visitor(home, int(0)?)?,
            // : pay and clear the persisted truck reward stash once.
            41 => self.collect_order_reward(home)?,
            53 => self.flip_object(int(0)?)?,
            86..=89 => self.pet_action(home, command_type, int(0)? as u32)?,
            245 => self.apply_pet_name(fields)?,
            93 => self.store_decoration(home, int(0)?)?,
            96 => self.buy_mastery_star(home, int(0)?)?,
            102 => self.thank_helper(home, fields)?,
            103 => gifts::collect(home)?,
            131 if int(0)? == 12000002 && int(1)? == 120 => {
                let enabled = fields.get(2).and_then(Value::as_bool).context("invalid Derby opt-in setting")?;
                self.derby_events.push(crate::game::derby::Event::OptIn(enabled));
                self.extended_command(home, command_type, fields)?;
            }
            104 => self.buy_gift(home, u32::try_from(int(0)?)?, u32::try_from(int(1)?)?, int(2)?)?,
            105 => self.open_gift(home, int(0)?)?,
            107 => self.next_catalogue_gift(home, u32::try_from(int(0)?)?)?,
            185..=193 | 195 | 196 => self.layout_command(home, command_type, fields)?,
            // The postman walks on the client only, and his walk draws nothing.
            106 => return Ok(false),
            167 | 168 | 170 | 171 | 174 | 179 => return Ok(false),
            169 => self.derby_events.push(crate::game::derby::Event::Acknowledge {
                slot: usize::try_from(int(0)?)?, id: u32::try_from(int(1)?)?, mode: u32::try_from(int(2)?)?,
            }),
            176 if fields.get(1).and_then(Value::as_u64) == Some(1) => {
                self.derby_events.push(crate::game::derby::Event::StartIntroSeen);
                self.derby_events.push(crate::game::derby::Event::ClearExpired);
            }
            177 => self.derby_events.push(crate::game::derby::Event::ClearExpired),
            172 | 173 | 175 | 239 => {
                self.derby_claims.push(derby::decode_claim(command_type, fields)?);
                return Ok(false);
            }
            197 | 198 => return Ok(false), // Settled by the account store.
            199 => self.post_neighborhood_request(home, u32::try_from(int(0)?)?, u32::try_from(int(1)?)?)?,
            201 => self.collect_neighborhood_donation(home)?,
            205 | 206 | 208 | 209 => self.helper_command(home, command_type, fields)?,
            212..=216 => self.booster_command(home, command_type, fields, 1)?,
            261 | 263 => {} // The server already persisted the notified help state.
            _ => {
                if !self.extended_command(home, command_type, fields)? {
                    self.unsupported(format!(
                        "command {command_type} has no established effect specification"
                    ));
                }
            }
        }
        Ok(true)
    }
}
