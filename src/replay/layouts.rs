//! The farm layout editor (commands 185-196).
//!
//! While a player edits, every movable object has a second position that only
//! exists in the editor. The farm itself changes when a layout is activated.
use super::*;
use extended::int;
use world_rng::Point;

const SLOTS: usize = 5;
const PURCHASED: u32 = 1900154;
const ACTIVE: u32 = 1900155;
/// Classes the client keeps in storage, in the order it visits them.
const STORED: [u32; 3] = [3, 48, 170];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place { x: i32, y: i32, mirrored: bool }

/// One saved position. `target` is what a construction site will become.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry { id: u32, target: Option<u32>, place: Place }

/// Something a layout can position.
#[derive(Clone, Copy, Debug)]
struct Piece { instance: u32, id: u32, target: Option<u32>, spare: bool }

#[derive(Clone, Debug)]
pub(super) struct Editor {
    slot: usize,
    /// Pieces not listed here are picked up.
    places: BTreeMap<u32, Place>,
    /// Stored decorations, which are objects of their own while editing.
    spare: Vec<Piece>,
}

/// What the world simulation has to do after a layout command.
#[derive(Clone, Debug)]
pub(super) enum Step {
    /// Freeze the wildlife, take the mystery box away.
    Open,
    /// The ground changed to these objects.
    Ground(Vec<Object>),
    /// Unfreeze the wildlife, put the mystery box back.
    Close(Vec<Object>),
    /// The farm took a new layout.
    Activate(Vec<Object>),
}

impl Entry {
    fn load(value: &Value) -> Option<Self> {
        let number = |key: &str| value[key].as_i64().and_then(|n| i32::try_from(n).ok());
        Some(Self {
            id: u32::try_from(number("D")?).ok()?,
            target: number("T").and_then(|n| u32::try_from(n).ok()),
            place: Place {
                x: number("X").unwrap_or(0), y: number("Y").unwrap_or(0),
                mirrored: number("M").unwrap_or(0) > 0,
            },
        })
    }

    fn save(&self) -> Value {
        let mut value = json!({"D": self.id});
        if self.place.x != 0 { value["X"] = json!(self.place.x); }
        if self.place.y != 0 { value["Y"] = json!(self.place.y); }
        if self.place.mirrored { value["M"] = json!(1); }
        if let Some(target) = self.target { value["T"] = json!(target); }
        value
    }
}

fn load_entries(layout: &Value) -> Vec<Entry> {
    layout["Objects"].as_array().into_iter().flatten().filter_map(Entry::load).collect()
}

fn save_entries(entries: &[Entry]) -> Value {
    json!({"Objects": entries.iter().map(Entry::save).collect::<Vec<_>>()})
}

fn slot_entries(home: &HomeData, slot: usize) -> Vec<Entry> { load_entries(&home.c["Layouts"][slot]) }

fn store_slot(home: &mut HomeData, slot: usize, entries: &[Entry]) {
    if !home.c["Layouts"].is_array() { home.c["Layouts"] = json!([]); }
    let slots = home.c["Layouts"].as_array_mut().unwrap();
    while slots.len() < SLOTS { slots.push(json!({"Objects": []})); }
    slots[slot] = save_entries(entries);
}

/// Value `index` of a list in `game_config`.
fn config_list(name: &str, index: usize) -> Result<u32> {
    let rows = tables().get("game_config").context("game_config table missing")?;
    let start = rows.iter().position(|row| row.get("Name").is_some_and(|n| n == name))
        .with_context(|| format!("{name} missing"))?;
    let row = rows.get(start + index).filter(|row| index == 0 || row.get("Name").is_none_or(String::is_empty))
        .with_context(|| format!("{name} has no value {index}"))?;
    number(row, "IntValue")
}

fn size(id: u32, mirrored: bool) -> Point {
    let side = |key| definition(id).ok().and_then(|row| number(row, key).ok()).unwrap_or(0).clamp(1, 100) as i32;
    let (w, h) = (side("TileWidth"), side("TileHeight"));
    if mirrored { Point::new(h, w) } else { Point::new(w, h) }
}

fn rect(id: u32, place: Place) -> (Point, Point) { (Point::new(place.x, place.y), size(id, place.mirrored)) }

fn overlap(a: (Point, Point), b: (Point, Point)) -> bool {
    a.0.x < b.0.x + b.1.x && b.0.x < a.0.x + a.1.x && a.0.y < b.0.y + b.1.y && b.0.y < a.0.y + a.1.y
}

fn write_place(value: &mut Value, place: Place) {
    value["X"] = json!(place.x);
    value["Y"] = json!(place.y);
    if place.mirrored { value["Mirrored"] = json!(true); }
    else if let Some(object) = value.as_object_mut() { object.remove("Mirrored"); }
}

fn active_slot(home: &HomeData) -> usize {
    home.avatar_stats.get(&ACTIVE).copied().unwrap_or(0) as usize
}

/// The free slots come first, then those bought in order.
fn owned_slots(home: &HomeData) -> Result<usize> {
    let mut free = 0;
    while free < SLOTS && config_list("LayoutSlotDiamondPrices", free)? == 0 { free += 1; }
    Ok(free + home.avatar_stats.get(&PURCHASED).copied().unwrap_or(0) as usize)
}

/// The slot a command names, if the player has reached its level.
fn slot_field(home: &HomeData, fields: &[Value], index: usize) -> Result<usize> {
    ensure!(feature_enabled("EditMode", home)?, "the layout editor is locked (client error 2)");
    let slot = usize::try_from(int(fields, index)?).ok().filter(|&slot| slot < SLOTS)
        .context("no such layout slot (client error 3)")?;
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
    ensure!(level >= config_list("LayoutSlotUnlockLevels", slot)?, "layout slot locked at this level");
    Ok(slot)
}

fn owned_slot(home: &HomeData, fields: &[Value], index: usize) -> Result<usize> {
    let slot = slot_field(home, fields, index)?;
    ensure!(slot < owned_slots(home)?, "layout slot not bought");
    Ok(slot)
}

/// Gives each saved position the piece that takes it. Exact matches go first
/// (0x4e6030). A field or fruit tree may since hold another crop, and a
/// construction site may be finished (0x6b29c2). Stored decorations fill what
/// is left.
fn assign(entries: &[Entry], pieces: &[Piece], spare: &[Piece]) -> Vec<Option<Piece>> {
    let mut result = vec![None; entries.len()];
    let mut take = |pool: &mut Vec<Piece>, fits: &dyn Fn(&Entry, &Piece) -> bool| {
        for (entry, slot) in entries.iter().zip(&mut result).filter(|(_, slot)| slot.is_none()) {
            *slot = pool.iter().position(|piece| fits(entry, piece)).map(|i| pool.remove(i));
        }
    };
    let exact = |entry: &Entry, piece: &Piece| {
        piece.id == entry.id && (entry.target.is_none() || piece.target == entry.target)
    };
    let mut pieces = pieces.to_vec();
    take(&mut pieces, &exact);
    take(&mut pieces, &|entry, piece| match entry.id / 100000 {
        4 | 62 => piece.id / 100000 == entry.id / 100000 && size(piece.id, false) == size(entry.id, false),
        21 => entry.target == Some(piece.id),
        _ => false,
    });
    take(&mut spare.to_vec(), &exact);
    result
}

fn is_stored_class(id: u32) -> bool { STORED.contains(&(id / 100000)) }

impl Replay {
    pub(super) fn layout_command(&mut self, home: &mut HomeData, kind: u32, fields: &[Value]) -> Result<()> {
        match kind {
            185 => self.buy_layout_slot(home, fields),
            186 => { self.refresh_layout(home); Ok(()) }
            187 => {
                let slot = owned_slot(home, fields, 0)?;
                self.open_editor(home, slot, slot_entries(home, slot))
            }
            188 => {
                self.editing_slot(home, fields)?;
                self.close_editor(home);
                Ok(())
            }
            189 => self.save_layout(home, fields),
            190 => self.pick_up(home, fields),
            191 => self.copy_layout(home, fields),
            192 => self.put_down(home, fields),
            193 => {
                let slot = owned_slot(home, fields, 0)?;
                ensure!(self.editor.is_none(), "the layout editor is open (client error 7)");
                ensure!(slot != active_slot(home), "layout is already active (client error 8)");
                let entries = slot_entries(home, slot);
                ensure!(!entries.is_empty(), "layout is empty (client error 9)");
                ensure!(self.complete(&entries), "layout leaves something out (client error 10)");
                self.activate_layout(home, slot)
            }
            // Puts back an object that is being dragged on the screen
            // (0xa77ac). The server never hears of such a drag.
            195 => Ok(()),
            196 => self.resume_editor(home, fields),
            _ => anyhow::bail!("not a layout command"),
        }
    }

    /// The simulation steps of the last layout command.
    pub(super) fn run_layout_steps(&mut self) {
        let land = self.extra["Bits"]["80"].clone();
        for step in std::mem::take(&mut self.layout_steps) {
            let returns_box = matches!(step, Step::Close(_) | Step::Activate(_));
            for world in &mut self.worlds { world.layout_step(&step, &land); }
            if !returns_box { continue; }
            // The box that comes back is a new one with the same content.
            let Some(index) = self.objects.iter().position(|o| o.instance / 100000 == 53) else { continue };
            let mut value = self.objects.remove(index).value;
            if let Some(object) = value.as_object_mut() {
                object.retain(|key, _| ["ID", "GoodGlobalId", "GoodAmount", "DiamondCost"].contains(&key.as_str()));
            }
            if let Err(error) = self.create(value) { tracing::warn!(%error, "mystery box could not be put back"); }
        }
    }

    /// Whether the editor can move this object.
    fn movable(&self, object: &Object) -> bool {
        let Some(id) = object.value["ID"].as_u64().map(|id| id as u32) else { return false };
        let class = match id / 100000 {
            21 => object.value["TargetData"].as_u64().unwrap_or(0) as u32 / 100000,
            class => class,
        };
        if object.harvested || !matches!(class, 3 | 4 | 6 | 11 | 14 | 18 | 48 | 62 | 79 | 134 | 138 | 146 | 148 | 170 | 188)
            || crate::game::special_objects::position(id).is_some()
        {
            return false;
        }
        // Decorations that came with land not bought yet stay there (0x6d5c20).
        class != 3 || self.worlds.first().is_none_or(|world| {
            let at = |key: &str| object.value[key].as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0);
            world.owns_land(Point::new(at("X"), at("Y")))
        })
    }

    /// Every movable object, in the client's class order.
    fn pieces(&self) -> Vec<Piece> {
        let mut pieces: Vec<_> = self.objects.iter().filter(|o| self.movable(o)).map(|o| Piece {
            instance: o.instance, id: o.value["ID"].as_u64().unwrap_or(0) as u32,
            target: o.value["TargetData"].as_u64().map(|id| id as u32), spare: false,
        }).collect();
        pieces.sort_by_key(|piece| piece.instance / 100000);
        pieces
    }

    /// Turns the stored decorations into pieces. Each uses up an instance
    /// number, whether it is placed or not (0x632c82).
    fn unpack_decorations(&mut self, home: &HomeData) -> Result<Vec<Piece>> {
        let mut spare = Vec::new();
        for class in STORED {
            let serial = self.next.entry(class).or_default();
            for (&id, &count) in home.avatar_stats.range(class * 100000..(class + 1) * 100000) {
                if definition(id).is_err() { continue; }
                ensure!(*serial + count.min(100_000) < 100_000, "instance serial exhausted");
                for _ in 0..count {
                    spare.push(Piece { instance: class * 100000 + *serial, id, target: None, spare: true });
                    *serial += 1;
                }
            }
        }
        Ok(spare)
    }

    /// Whether only decorations are without a position. The rest cannot be
    /// stored, so such a layout could not be activated.
    fn complete(&self, entries: &[Entry]) -> bool {
        let pieces = self.pieces();
        let used: BTreeSet<_> = assign(entries, &pieces, &[]).into_iter().flatten().map(|piece| piece.instance).collect();
        pieces.iter().all(|piece| used.contains(&piece.instance) || is_stored_class(piece.id))
    }

    /// The objects that stay where they are in every layout.
    fn fixed_objects(&self) -> Vec<Object> {
        self.objects.iter().filter(|o| o.instance / 100000 != 53 && !self.movable(o)).cloned().collect()
    }

    fn fits(&self, fixed: &[Object], rects: &[(Point, Point)]) -> bool {
        self.worlds.first().is_none_or(|world| world.fits(fixed, &self.extra["Bits"]["80"], rects))
    }

    /// The farm as the open editor shows it.
    fn edited_ground(&self) -> Vec<Object> {
        let Some(editor) = &self.editor else { return self.objects.clone() };
        let mut ground: Vec<_> = self.objects.iter().filter_map(|object| {
            if object.instance / 100000 == 53 { return None; }
            if !self.movable(object) { return Some(object.clone()); }
            let mut object = object.clone();
            write_place(&mut object.value, *editor.places.get(&object.instance)?);
            Some(object)
        }).collect();
        for piece in &editor.spare {
            let Some(&place) = editor.places.get(&piece.instance) else { continue };
            let mut value = json!({"ID": piece.id});
            write_place(&mut value, place);
            ground.push(Object { instance: piece.instance, value, harvested: false, state: json!({}) });
        }
        ground
    }

    fn edited_pieces(&self, editor: &Editor) -> Vec<Piece> {
        let mut pieces = self.pieces();
        pieces.extend(&editor.spare);
        pieces.sort_by_key(|piece| piece.instance / 100000);
        pieces
    }

    fn edited_entries(&self, editor: &Editor) -> Vec<Entry> {
        self.edited_pieces(editor).into_iter().filter_map(|piece| Some(Entry {
            id: piece.id, target: piece.target, place: *editor.places.get(&piece.instance)?,
        })).collect()
    }

    /// Keeps the unfinished work, which the client offers to resume (196).
    fn save_unfinished(&self, home: &mut HomeData) {
        match &self.editor {
            Some(editor) => home.c["RecoveredLayout"] = json!({
                "LayoutIndex": editor.slot, "Layout": save_entries(&self.edited_entries(editor)),
            }),
            None => if let Some(farm) = home.c.as_object_mut() { farm.remove("RecoveredLayout"); }
        }
    }

    /// The active slot follows the farm.
    fn refresh_layout(&mut self, home: &mut HomeData) {
        if self.editor.is_some() { return; }
        let slot = active_slot(home);
        if slot >= SLOTS { return; }
        let entries: Vec<_> = self.pieces().into_iter().filter_map(|piece| {
            let value = &self.objects.iter().find(|o| o.instance == piece.instance)?.value;
            let at = |key: &str| value[key].as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0);
            Some(Entry { id: piece.id, target: piece.target, place: Place {
                x: at("X"), y: at("Y"), mirrored: value["Mirrored"] == true,
            } })
        }).collect();
        store_slot(home, slot, &entries);
    }

    fn buy_layout_slot(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        let slot = slot_field(home, fields, 0)?;
        let owned = owned_slots(home)?;
        ensure!(slot >= owned, "layout slot already bought (client error 6)");
        ensure!(slot == owned, "the slot before must be bought first (client error 7)");
        spend_diamonds(&mut home.avatar_stats, config_list("LayoutSlotDiamondPrices", slot)?)?;
        add(&mut home.avatar_stats, PURCHASED, 1)
    }

    fn open_editor(&mut self, home: &mut HomeData, slot: usize, entries: Vec<Entry>) -> Result<()> {
        ensure!(self.editor.is_none(), "the layout editor is already open (client error 7)");
        let spare = self.unpack_decorations(home)?;
        let places = entries.iter().zip(assign(&entries, &self.pieces(), &spare))
            .filter_map(|(entry, piece)| Some((piece?.instance, entry.place))).collect();
        self.editor = Some(Editor { slot, places, spare });
        self.save_unfinished(home);
        self.layout_steps.push(Step::Open);
        self.layout_steps.push(Step::Ground(self.edited_ground()));
        Ok(())
    }

    fn close_editor(&mut self, home: &mut HomeData) {
        self.editor = None;
        self.save_unfinished(home);
        self.layout_steps.push(Step::Close(self.objects.clone()));
    }

    fn editing_slot(&self, home: &HomeData, fields: &[Value]) -> Result<usize> {
        let slot = owned_slot(home, fields, 0)?;
        let editor = self.editor.as_ref().context("the layout editor is not open (client error 7)")?;
        ensure!(editor.slot == slot, "another layout is being edited (client error 8)");
        Ok(slot)
    }

    fn resume_editor(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        ensure!(feature_enabled("EditMode", home)?, "the layout editor is locked (client error 2)");
        let discard = fields.first().and_then(Value::as_bool).context("missing discard flag")?;
        let saved = home.c["RecoveredLayout"].clone();
        ensure!(self.editor.is_none(), "the layout editor is already open");
        let slot = saved["LayoutIndex"].as_u64().map(|slot| slot as usize).filter(|&slot| slot < SLOTS)
            .context("no unfinished layout (client error 4)")?;
        if !discard { return self.open_editor(home, slot, load_entries(&saved["Layout"])); }
        self.save_unfinished(home);
        Ok(())
    }

    fn pick_up(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        let instance = u32::try_from(int(fields, 0)?)?;
        let ghost = fields.get(1).and_then(Value::as_bool).context("missing pick-up flag")?;
        let editor = self.editor.as_mut().context("the layout editor is not open (client error 11)")?;
        // An object dropped where it does not fit is only a picture; the real
        // one is still picked up.
        if ghost { return Ok(()); }
        let place = *editor.places.get(&instance).context("object is not in the layout (client error 5)")?;
        ensure!((place.x, place.y) == (int(fields, 2)?, int(fields, 3)?), "object is elsewhere (client error 8)");
        let id = self.objects.iter().find(|o| o.instance == instance).and_then(|o| o.value["ID"].as_u64())
            .or_else(|| editor.spare.iter().find(|piece| piece.instance == instance).map(|piece| u64::from(piece.id)));
        ensure!(id == u64::try_from(int(fields, 4)?).ok(), "another kind of object (client error 7)");
        editor.places.remove(&instance);
        self.layout_steps.push(Step::Ground(self.edited_ground()));
        self.save_unfinished(home);
        Ok(())
    }

    fn put_down(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        let id = u32::try_from(int(fields, 0)?)?;
        let target = u32::try_from(int(fields, 1)?).ok();
        let mirrored = fields.get(5).and_then(Value::as_bool).context("missing mirrored flag")?;
        let checked = fields.get(6).and_then(Value::as_bool).context("missing placement flag")?;
        let place = Place { x: int(fields, 3)?.div_euclid(512), y: int(fields, 4)?.div_euclid(512), mirrored };
        let editor = self.editor.as_ref().context("the layout editor is not open (client error 7)")?;
        let mut picked: Vec<_> = self.edited_pieces(editor).into_iter()
            .filter(|piece| !editor.places.contains_key(&piece.instance)).collect();
        // Any empty or planted field will do; the client goes by crop order.
        picked.sort_by_key(|piece| if piece.id / 100000 == 4 { piece.id } else { 0 });
        let piece = picked.into_iter().find(|piece| match id / 100000 {
            4 => piece.id / 100000 == 4,
            21 => piece.id == id && target.is_some() && piece.target == target,
            _ => piece.id == id,
        }).context("no such object is picked up (client error 8)")?;
        let mut rects: Vec<_> = self.edited_pieces(editor).into_iter()
            .filter_map(|other| Some(rect(other.id, *editor.places.get(&other.instance)?))).collect();
        rects.push(rect(piece.id, place));
        if !self.fits(&self.fixed_objects(), &rects) {
            ensure!(checked, "object does not fit there (client error 12)");
            return Ok(());
        }
        self.editor.as_mut().unwrap().places.insert(piece.instance, place);
        self.layout_steps.push(Step::Ground(self.edited_ground()));
        self.save_unfinished(home);
        Ok(())
    }

    fn save_layout(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        let slot = self.editing_slot(home, fields)?;
        let editor = self.editor.clone().unwrap();
        let active = slot == active_slot(home);
        let pieces = self.edited_pieces(&editor);
        ensure!(!active || pieces.iter().all(|p| is_stored_class(p.id) || editor.places.contains_key(&p.instance)),
            "the active layout leaves something out (client error 9)");
        // The first object that does not fit is picked up and the editor stays
        // open (0x63eba4, 0x3796b4).
        let placed: Vec<_> = pieces.iter()
            .filter_map(|p| Some((p.instance, rect(p.id, *editor.places.get(&p.instance)?)))).collect();
        let fixed = self.fixed_objects();
        let bad = placed.iter().find(|a| placed.iter().any(|b| a.0 != b.0 && overlap(a.1, b.1)))
            .or_else(|| placed.iter().find(|a| !self.fits(&fixed, &[a.1])));
        if let Some((instance, _)) = bad {
            self.editor.as_mut().unwrap().places.remove(instance);
            self.layout_steps.push(Step::Ground(self.edited_ground()));
            self.save_unfinished(home);
            return Ok(());
        }
        store_slot(home, slot, &self.edited_entries(&editor));
        self.close_editor(home);
        if active { self.activate_layout(home, slot)?; }
        Ok(())
    }

    fn copy_layout(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        let from = owned_slot(home, fields, 0)?;
        let to = owned_slot(home, fields, 1)?;
        ensure!(from != to, "layout copied to itself (client error 5)");
        let entries = slot_entries(home, from);
        let active = to == active_slot(home);
        ensure!(!active || self.complete(&entries), "layout leaves something out (client error 11)");
        store_slot(home, to, &entries);
        if active { self.activate_layout(home, to)?; }
        Ok(())
    }

    /// Moves the farm to a saved layout (0x3441da). Stored decorations it uses
    /// leave storage, and decorations it leaves out go there.
    fn activate_layout(&mut self, home: &mut HomeData, slot: usize) -> Result<()> {
        let entries = slot_entries(home, slot);
        let spare = self.unpack_decorations(home)?;
        let pieces = self.pieces();
        let assigned: Vec<_> = entries.iter().zip(assign(&entries, &pieces, &spare))
            .filter_map(|(entry, piece)| Some((piece?, entry.place))).collect();
        let used: BTreeSet<_> = assigned.iter().map(|(piece, _)| piece.instance).collect();
        let rects: Vec<_> = assigned.iter().map(|(piece, place)| rect(piece.id, *place)).collect();
        if !pieces.iter().all(|p| is_stored_class(p.id) || used.contains(&p.instance)) || !self.fits(&self.fixed_objects(), &rects) {
            // The client leaves the farm alone, without an error.
            self.unknown("layout does not fit the farm and was not activated");
            return Ok(());
        }
        let left_out: BTreeSet<_> = pieces.iter().filter(|p| !used.contains(&p.instance)).map(|p| p.instance).collect();
        for piece in pieces.iter().filter(|p| left_out.contains(&p.instance)) {
            add(&mut home.avatar_stats, piece.id, 1)?;
        }
        self.objects.retain(|o| !left_out.contains(&o.instance));
        for (piece, place) in assigned {
            if piece.spare {
                remove(&mut home.avatar_stats, piece.id, 1)?;
                self.objects.push(Object {
                    instance: piece.instance, value: json!({"ID": piece.id}), harvested: false, state: json!({}),
                });
            }
            let index = self.position(i32::try_from(piece.instance)?)?;
            write_place(&mut self.objects[index].value, place);
        }
        home.avatar_stats.insert(ACTIVE, u32::try_from(slot)?);
        self.layout_steps.push(Step::Activate(self.objects.clone()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BARREL: u32 = 300007;

    /// A farm that can edit layouts, with one decoration placed and two stored.
    fn farm() -> (Replay, HomeData) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900001, 100), (1900002, 40), (BARREL, 2)]);
        home.c["Objects"].as_array_mut().unwrap().push(json!({"ID": BARREL, "X": 6, "Y": 6}));
        (Replay::new(&home).unwrap(), home)
    }

    fn run(replay: &mut Replay, home: &mut HomeData, kind: u32, fields: Value) -> Result<()> {
        // Failed commands leave nothing behind, as in `apply_own`.
        let (mut candidate, mut next) = (replay.clone(), home.clone());
        candidate.layout_command(&mut next, kind, fields.as_array().unwrap())?;
        candidate.run_layout_steps();
        (*replay, *home) = (candidate, next);
        Ok(())
    }

    fn placed(replay: &Replay) -> Vec<(u32, i64, i64)> {
        replay.objects.iter().filter(|o| o.value["ID"] == BARREL)
            .map(|o| (o.instance, o.value["X"].as_i64().unwrap(), o.value["Y"].as_i64().unwrap())).collect()
    }

    fn drop_at(x: i32, y: i32) -> Value {
        json!([BARREL, -1, -1, x * 512, y * 512, false, true, x, y, false, 300000])
    }

    #[test]
    fn moving_and_adding_decorations_changes_the_farm_when_saved() {
        let (mut replay, mut home) = farm();
        let before = placed(&replay);
        let first = before[0].0;
        run(&mut replay, &mut home, 186, json!([])).unwrap();
        run(&mut replay, &mut home, 187, json!([0])).unwrap();
        run(&mut replay, &mut home, 190, json!([first, false, 6, 6, BARREL])).unwrap();
        run(&mut replay, &mut home, 192, drop_at(8, 6)).unwrap();
        run(&mut replay, &mut home, 192, drop_at(7, 6)).unwrap();
        assert_eq!(placed(&replay), before, "the farm waits for the layout");
        run(&mut replay, &mut home, 189, json!([0])).unwrap();
        let after = placed(&replay);
        assert_eq!(after.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), [(8, 6), (7, 6)]);
        assert_eq!(home.avatar_stats[&BARREL], 1);
        // Opening and activating each numbered the two stored decorations.
        assert_eq!(after[1].0, first + 3);
        assert_eq!(replay.next[&3], first % 100000 + 5);
        assert!(home.c.get("RecoveredLayout").is_none());
    }

    #[test]
    fn cancelling_leaves_the_farm_alone() {
        let (mut replay, mut home) = farm();
        run(&mut replay, &mut home, 186, json!([])).unwrap();
        let (farm, stats) = (placed(&replay), home.avatar_stats.clone());
        run(&mut replay, &mut home, 187, json!([0])).unwrap();
        run(&mut replay, &mut home, 192, drop_at(7, 6)).unwrap();
        run(&mut replay, &mut home, 188, json!([0])).unwrap();
        assert_eq!((placed(&replay), home.avatar_stats), (farm, stats));
        assert!(replay.editor.is_none());
    }

    #[test]
    fn a_copy_can_be_activated_and_stores_what_it_leaves_out() {
        let (mut replay, mut home) = farm();
        let first = placed(&replay)[0].0;
        run(&mut replay, &mut home, 186, json!([])).unwrap();
        assert!(run(&mut replay, &mut home, 193, json!([1])).is_err(), "empty layout");
        run(&mut replay, &mut home, 191, json!([0, 1])).unwrap();
        run(&mut replay, &mut home, 187, json!([1])).unwrap();
        run(&mut replay, &mut home, 190, json!([first, false, 6, 6, BARREL])).unwrap();
        run(&mut replay, &mut home, 189, json!([1])).unwrap();
        assert_eq!(placed(&replay).len(), 1, "another layout is active");
        run(&mut replay, &mut home, 193, json!([1])).unwrap();
        assert_eq!(placed(&replay), []);
        assert_eq!((home.avatar_stats[&BARREL], home.avatar_stats[&ACTIVE]), (3, 1));
        assert!(run(&mut replay, &mut home, 193, json!([1])).is_err(), "already active");
        run(&mut replay, &mut home, 193, json!([0])).unwrap();
        assert_eq!(placed(&replay).iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), [(6, 6)]);
        assert_eq!(home.avatar_stats[&BARREL], 2);
    }

    #[test]
    fn the_active_layout_keeps_every_building() {
        let (mut replay, mut home) = farm();
        run(&mut replay, &mut home, 186, json!([])).unwrap();
        run(&mut replay, &mut home, 187, json!([0])).unwrap();
        let building = replay.pieces().into_iter().find(|piece| !is_stored_class(piece.id)).unwrap();
        let place = replay.editor.as_ref().unwrap().places[&building.instance];
        assert!(run(&mut replay, &mut home, 190, json!([building.instance, false, place.x + 1, place.y, building.id])).is_err());
        run(&mut replay, &mut home, 190, json!([building.instance, false, place.x, place.y, building.id])).unwrap();
        assert!(run(&mut replay, &mut home, 189, json!([0])).is_err());
        assert!(replay.editor.is_some());
    }

    #[test]
    fn unfinished_work_can_be_resumed_or_discarded() {
        let (mut replay, mut home) = farm();
        run(&mut replay, &mut home, 186, json!([])).unwrap();
        run(&mut replay, &mut home, 187, json!([0])).unwrap();
        run(&mut replay, &mut home, 192, drop_at(7, 6)).unwrap();
        replay.save_objects(&mut home);
        for discard in [false, true] {
            let (mut replay, mut home) = (Replay::new(&home).unwrap(), home.clone());
            run(&mut replay, &mut home, 196, json!([discard])).unwrap();
            assert_eq!(replay.editor.is_some(), !discard);
            assert_eq!(home.c.get("RecoveredLayout").is_some(), !discard);
            if !discard {
                run(&mut replay, &mut home, 189, json!([0])).unwrap();
                assert_eq!(placed(&replay).len(), 2);
            }
            assert!(run(&mut replay, &mut home, 196, json!([true])).is_err(), "nothing left");
        }
    }

    #[test]
    fn slots_are_bought_in_order() {
        let (mut replay, mut home) = farm();
        assert!(run(&mut replay, &mut home, 185, json!([1])).is_err(), "free slot");
        assert!(run(&mut replay, &mut home, 185, json!([3])).is_err(), "slot 2 comes first");
        assert!(run(&mut replay, &mut home, 187, json!([2])).is_err(), "not bought");
        run(&mut replay, &mut home, 185, json!([2])).unwrap();
        assert_eq!((home.avatar_stats[&1900001], home.avatar_stats[&PURCHASED]), (80, 1));
        run(&mut replay, &mut home, 187, json!([2])).unwrap();
        home.avatar_stats.insert(1900002, 22);
        assert!(run(&mut replay, &mut home, 188, json!([2])).is_err(), "level 23");
    }

    #[test]
    fn wild_animals_and_the_mystery_box_wait_for_the_editor() {
        let (mut replay, mut home) = farm();
        run(&mut replay, &mut home, 186, json!([])).unwrap();
        replay.advance_world_to(300);
        run(&mut replay, &mut home, 187, json!([0])).unwrap();
        let animals = replay.worlds[0].ambient_count();
        replay.advance_world_to(3000);
        assert_eq!(replay.worlds[0].ambient_count(), animals);
        run(&mut replay, &mut home, 188, json!([0])).unwrap();
        replay.advance_world_to(3600);
        assert_ne!(replay.worlds[0].ambient_count(), animals);
    }
}
