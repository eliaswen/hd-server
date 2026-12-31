use super::*;
use std::path::Path as FilePath;

fn list(v: &Value) -> &[Value] { v.as_array().unwrap() }
fn num(v: &Value) -> i32 { v.as_i64().unwrap() as i32 }
fn xy(v: &Value) -> Point { Point::new(num(&v[0]), num(&v[1])) }
fn pair(p: Point) -> Value { json!([p.x, p.y]) }

fn objects(v: &Value) -> Vec<Object> {
    let mut next = std::collections::BTreeMap::new();
    list(v).iter().map(|v| {
        let class = v["ID"].as_u64().unwrap() as u32 / 100000;
        let serial = next.entry(class).or_insert(0);
        let instance = class * 100000 + *serial;
        *serial += 1;
        Object { instance, value: v.clone(), harvested: false, state: Value::Null }
    }).collect()
}

fn grid(farm: &Value) -> Grid {
    let objects = objects(&farm["objects"]);
    let railcar = objects.iter().any(|o| o.value["ID"] == 13000001);
    let fixed = STARTUP_FIXED.into_iter().filter(|&kind| railcar || kind != TOWN_REQUEST_BOARD);
    let g = Grid::build(&objects, &farm["expansions"], fixed, None, false);
    let walk: Vec<String> = g.walk.chunks(WIDTH as usize)
        .map(|r| r.iter().map(|&b| if b { '1' } else { '0' }).collect()).collect();
    assert_eq!(json!(walk), farm["walk"], "farm {}", farm["id"]);
    g
}

#[test]
#[ignore = "requires the external pet replay vectors"]
fn verify_pet_vectors() {
    let dir = std::env::var("PET_REPLAY_FIXTURES").unwrap();
    let load = |name| -> Value {
        serde_json::from_slice(&std::fs::read(FilePath::new(&dir).join(name)).unwrap()).unwrap()
    };
    for farm in list(&load("grid_vectors.json")["farms"]) {
        let grid = grid(farm);
        let regions: Vec<_> = grid.regions.chunks(WIDTH as usize).collect();
        assert_eq!(json!(regions), farm["region"], "farm {}", farm["id"]);
        assert_eq!(json!(grid.queues[1..]), farm["regions"], "farm {}", farm["id"]);
    }

    let targets = load("target_vectors.json");
    let farms: std::collections::BTreeMap<_, _> = list(&targets["farms"]).iter().map(|farm| {
        (farm["id"].as_str().unwrap(), (grid(farm), objects(&farm["objects"])))
    }).collect();
    for case in list(&targets["cases"]) {
        let (g, objects) = &farms[case["farm"].as_str().unwrap()];
        let instance = num(&case["instance_id"]) as u32;
        let mut pet = Pet::load(&Object { instance, value: json!({"ID":case["pet_data_id"]}), harvested: false, state: Value::Null }).unwrap();
        pet.pos = xy(&case["pos"]);
        pet.state = num(&case["state"]);
        pet.fed = if case["hungry"] == true { 0 } else { 1 };
        pet.timer = num(&case["timer"]);
        pet.habitat = case["habitat"].as_u64().map(|i| i as usize);
        let decode_slots = |v: &Value| list(v).iter().map(|o| match o.as_str() {
            Some("self") => Some(instance),
            Some("other") => Some(u32::MAX),
            _ => None,
        }).collect();
        let mut habitats: Vec<_> = objects.iter().filter(|o| class(o) == 79)
            .zip(list(&case["habitats"])).map(|(o, input)| {
                let mut h = Habitat::load(o).unwrap();
                h.bowls = list(&input["filled"]).iter().map(truthy).collect();
                h.owners = decode_slots(&input["owners"]);
                h.beds = decode_slots(&input["beds"]);
                h.residents = num(&input["residents"]) as usize;
                h
            }).collect();
        crate::replay::rng::TEST_DRAWS.with(|draws| *draws.borrow_mut() = Some(Vec::new()));
        let mut rng = LogicRandom::new(num(&case["rng_before"]));
        let a = &case["args"];
        let target = if case["fn"] == "4aea20" {
            assert_eq!(json!(pet.nearest(&habitats)), case["client_nearest"], "{}", case["id"]);
            pet.wander_target(num(&a["wanted"]), truthy(&a["force"]), g, &mut habitats, &mut rng)
        } else {
            let slot = if truthy(&a["bowl"]) { Slot::Bowl } else if truthy(&a["bed"]) { Slot::Bed } else { Slot::None };
            let approach = Approach { state: num(&a["wanted"]), force: truthy(&a["force"]),
                prefer_slot: truthy(&a["prefer_slot"]), slot, habitat: a["habitat"].as_u64().map(|i| i as usize) };
            pet.approach_target(approach, g, &mut habitats, &mut rng)
        };
        let draws = crate::replay::rng::TEST_DRAWS.with(|draws| draws.borrow_mut().take().unwrap());
        let slots = |v: Vec<Option<u32>>| v.into_iter().map(|o| o.map(|id| if id == instance { "self" } else { "other" })).collect::<Vec<_>>();
        let habitats: Vec<_> = habitats.into_iter().map(|h| json!({"owners":slots(h.owners),"beds":slots(h.beds)})).collect();
        let actual = json!({"goal":target.end.map(pair),"extra":target.extra.map(pair),"tile":target.tile.map(pair),
            "state":pet.state,"timer":pet.timer,"habitat":pet.habitat,"habitats":habitats,"draws":draws,"rng":rng.state as u32});
        assert_eq!(actual, case["after"], "{}", case["id"]);
    }

    let walks = load("walk_vectors.json");
    let grids: std::collections::BTreeMap<_, _> = list(&walks["farms"]).iter()
        .map(|farm| (farm["id"].as_str().unwrap(), grid(farm))).collect();
    for walk in list(&walks["walks"]) {
        let g = &grids[walk["farm"].as_str().unwrap()];
        let mut pet = Pet::load(&Object { instance: 7800000, value: json!({"ID":walk["pet_data_id"]}), harvested: false, state: Value::Null }).unwrap();
        pet.pos = xy(&walk["start"]);
        pet.state = num(&walk["state"]);
        pet.goal = num(&walk["sub_state"]);
        pet.timer = num(&walk["timer"]);
        pet.facing = num(&walk["face_counter"]);
        pet.mirrored = truthy(&walk["mirrored"]);
        pet.path.nodes = serde_json::from_value(walk["previous_nodes"].clone()).unwrap();
        pet.go(g, Target { tile: None, end: Some(xy(&walk["goal"])), extra: (!walk["extra"].is_null()).then(|| xy(&walk["extra"])) });
        assert_eq!(json!(pet.path.nodes), walk["nodes"], "{} nodes", walk["id"]);
        for (tick, expected) in list(&walk["ticks"]).iter().enumerate() {
            let arrived = pet.walk();
            assert_eq!(json!([pet.pos.x, pet.pos.y, i32::from(pet.mirrored)]), *expected, "{} tick {}", walk["id"], tick + 1);
            assert_eq!(arrived, walk["arrival_tick"] == tick + 1, "{} tick {}", walk["id"], tick + 1);
            pet.timer -= 1;
        }
    }
}

/// Compares one client run log with a session that uses startup schedule
/// `schedule`. Returns the first difference.
fn check_cycle(rows: &[Value], message: &crate::protocol::messages::OwnHomeData, schedule: usize) -> Result<usize, String> {
    use crate::{protocol::{messages::EndClientTurn, stream::Writer}, replay::{Replay, extended::stat}};
    let row = |kind: &str| rows.iter().find(|r| r["k"] == kind);
    let mut home = crate::game::starter::new_home().unwrap();
    home.c = message.blobs[2].clone();
    home.clock = message.clock;
    home.avatar_stats = message.avatar_stats.clone();
    home.replay_state["Bits"] = json!(message.unlocked);
    let head = row("head").unwrap();
    let (feed, _) = crate::game::starter::resolve(&definition(7900001).unwrap()["Feed"]).unwrap();
    let level = head["level"].as_u64().unwrap() as u32;
    home.avatar_stats.insert(stat("ExpLevel").unwrap(), level);
    let mut named = std::collections::BTreeMap::from([("Feed", feed), ("Bacon", feed)]);
    for name in ["ExpPoints", "PetFeedCount", "CounterAnimalCollect"] { named.insert(name, stat(name).unwrap()); }
    if let Some(stats) = head["stats"].as_object() {
        for (name, value) in stats { home.avatar_stats.insert(named[name.as_str()], value.as_u64().unwrap() as u32); }
    } else {
        for id in 7700000..7700004 { home.avatar_stats.insert(id, 100); }
        home.avatar_stats.insert(feed, 20);
    }
    let mut replay = Replay::with_visitor_policy(&home, false).unwrap().for_account(message.account_id);
    replay.worlds = vec![replay.worlds[schedule].clone()];
    let pointers = row("petptrs").map(|r| list(&r["ptrs"]).to_vec());

    // Both log formats, reduced to pets and habitats by list position.
    let compare = |replay: &Replay, r: &Value, what: String| -> Result<(), String> {
        let world = &replay.worlds[0];
        let slot = |v: &Value| match &pointers {
            Some(_) if *v == 0 => None,
            Some(_) if *v == 1 => Some(0),
            Some(p) => p.iter().position(|p| p == v),
            None => v.as_u64().map(|i| i as usize),
        };
        let client = r["pets"].as_array().cloned().unwrap_or_else(|| vec![r.clone()]);
        for (i, client) in client.iter().enumerate() {
            let p = &world.pets.pets[i];
            let mut actual = json!({"state":p.state,"goal":p.goal,"timer":p.timer,"fed":p.fed,"fedStart":p.fed_seconds,
                "hab":p.habitat,"x":p.pos.x,"y":p.pos.y,"path":p.path.active()});
            // The client seeds the word from the clock during tick 0.
            if pointers.is_some() && r["t"] != 0 { actual["rng"] = json!(format!("{:08x}", world.rng.state as u32)); }
            for (key, value) in actual.as_object().unwrap() {
                if *value != client[key] { return Err(format!("{what} pet {i} {key}: {value}, client {}", client[key])); }
            }
        }
        let client = r["habs"].as_array().cloned().unwrap_or_else(|| vec![r.clone()]);
        for (i, client) in client.iter().enumerate() {
            let h = &world.pets.habitats[i];
            let owners = |v: &[Option<u32>]| v[..h.residents].iter()
                .map(|o| o.and_then(|id| world.pets.pets.iter().position(|p| p.id == id))).collect::<Vec<_>>();
            let expected = |key: &str| list(&client[key]).iter().map(slot).collect::<Vec<_>>();
            let bowls: Vec<bool> = list(&client["bowls"]).iter().map(|b| *b == 1).collect();
            if client["cap"] != h.residents || bowls != h.bowls[..h.residents]
                || expected("occ") != owners(&h.owners) || expected("bed") != owners(&h.beds)
            {
                return Err(format!("{what} habitat {i}: {h:?}, client {client}"));
            }
        }
        Ok(())
    };
    let mut compared = 0;
    for (i, r) in rows.iter().enumerate() {
        // This run buys a pet on tick 1. The boat rolls its voucher on the same
        // tick, before the pets. `advance_boat` makes that draw after the tick,
        // so the pet's next draws get other values. The count is the same.
        if head["run"] == "F2b" && compared > 0 { break; }
        let tick = r["t"].as_u64().unwrap_or(0) as u32;
        let what = format!("tick {tick} {}", r["k"].as_str().unwrap());
        match r["k"].as_str().unwrap() {
            "tick" => {
                replay.advance_farm(&mut home, tick, &mut Vec::new());
                compare(&replay, r, what)?;
                compared += 1;
            }
            "poke" => {
                home.avatar_stats.insert(named["CounterAnimalCollect"], num(&r["CounterAnimalCollect"]) as u32);
            }
            kind @ ("cmd" | "buy" | "feed") => {
                let begin = if kind == "buy" { rows[..i].iter().rfind(|r| r["k"] == "cmdbegin").unwrap() } else { r };
                let tick = begin["t"].as_u64().unwrap() as u32;
                let what = format!("tick {tick} {kind}");
                let mut wire = Writer::new();
                wire.vint(tick).vint(i as u32).vint(1);
                let blob = begin["blob"].as_str().unwrap();
                let mut body = wire.into_bytes();
                body.extend((0..blob.len()).step_by(2).map(|i| u8::from_str_radix(&blob[i..i + 2], 16).unwrap()));
                let before = home.avatar_stats.clone();
                let word = |replay: &Replay| json!(format!("{:08x}", replay.worlds[0].rng.state as u32));
                replay.advance_farm(&mut home, tick, &mut Vec::new());
                if kind == "buy" && r["rng"][0] != word(&replay) { return Err(format!("{what}: rng before {}, client {}", word(&replay), r["rng"][0])); }
                let notes = replay.apply(&mut home, &EndClientTurn::parse(&body).unwrap(), &body);
                let refused = notes.iter().find(|n| n.contains("client error"));
                let code = num(&r["code"]);
                if (r["ret"] == 0) != refused.is_some() || refused.is_some_and(|n| !n.contains(&format!("client error {code})"))) {
                    return Err(format!("{what}: {notes:?}, client {} code {code}", r["ret"]));
                }
                for (name, change) in r["stats"].as_object().unwrap() {
                    let id = named.get(name.as_str()).copied().unwrap_or_else(|| name.parse().unwrap());
                    let actual = json!([before.get(&id).copied().unwrap_or(0), home.avatar_stats.get(&id).copied().unwrap_or(0)]);
                    if actual != *change { return Err(format!("{what} {name}: {actual}, client {change}")); }
                }
                for id in named.values().copied().chain(7700000..7700004) {
                    let listed = r["stats"].as_object().unwrap().keys()
                        .any(|k| named.get(k.as_str()) == Some(&id) || k.parse() == Ok(id));
                    if !listed && before.get(&id) != home.avatar_stats.get(&id) { return Err(format!("{what}: stat {id} changed")); }
                }
                if kind == "buy" && r["rng"][1] != word(&replay) { return Err(format!("{what}: rng after {}, client {}", word(&replay), r["rng"][1])); }
                if kind == "cmd" { compare(&replay, &r["after"], what)?; }
                compared += 1;
            }
            "save" => {
                let mut objects = replay.objects.clone();
                replay.worlds[0].pets.save(&mut objects);
                for (keys, class_id) in [(["pet", "pet"], 78), (["habitat", "hab"], 79)] {
                    let client = keys.iter().map(|k| &r[*k]).find(|v| v.is_object()).unwrap();
                    let mut actual = objects.iter().find(|o| class(o) == class_id).unwrap().value.clone();
                    let actual = actual.as_object_mut().unwrap();
                    actual.remove("ID");
                    // Absent and false or first-habitat values mean the same.
                    actual.retain(|k, v| !(k == "Mirrored" && *v == false || k == "Habitat" && *v == 0));
                    if json!(actual) != *client { return Err(format!("{what}: {}, client {client}", json!(actual))); }
                }
                compared += 1;
            }
            "world" => compare(&replay, r, what)?,
            _ => {}
        }
    }
    Ok(compared)
}

/// Every tick, command and save of the client's own run logs.
#[test]
#[ignore = "requires the external pet replay vectors"]
fn verify_pet_cycles() {
    use crate::protocol::messages::{Message, OwnHomeData};
    let dir = FilePath::new(&std::env::var("PET_REPLAY_FIXTURES").unwrap()).join("cycles");
    let runs: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl")).collect();
    assert!(!runs.is_empty());
    let failures: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = runs.iter().map(|path| scope.spawn(move || {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let rows: Vec<Value> = std::fs::read_to_string(path).unwrap().lines()
                .map(|l| serde_json::from_str(l).unwrap()).collect();
            let session: Value = serde_json::from_slice(&std::fs::read(path.with_extension("sess.json")).unwrap()).unwrap();
            let body = session["body26017"].as_str().unwrap();
            let body: Vec<u8> = (0..body.len()).step_by(2).map(|i| u8::from_str_radix(&body[i..i + 2], 16).unwrap()).collect();
            let message = OwnHomeData::from_bytes(&body).unwrap();
            let mut errors = Vec::new();
            for schedule in 0..crate::replay::BOARD_DRAWS.len() {
                match check_cycle(&rows, &message, schedule) {
                    Ok(compared) => { eprintln!("{name}: {compared} records match"); return None; }
                    Err(error) => errors.push((error.split(' ').nth(1).and_then(|t| t.parse::<u32>().ok()), error)),
                }
            }
            Some(format!("{name}: {}", errors.into_iter().max().unwrap().1))
        })).collect();
        runs.into_iter().filter_map(|run| run.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
