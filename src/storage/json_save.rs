//! Versioned, hand-editable representation of a farm. Legacy HomeData is
//! decoded here so backend callers never depend on the old layout.
use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::model::{Farm, FarmMap, FarmObject, Player, ReplayState, Stand};
use crate::game::{
    home::{CASH, DIAMONDS, FREE_CASH, HomeData},
    progression::{EXP_LEVEL, EXP_POINTS},
};

const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct Quantities(BTreeMap<String, u32>);

impl<'de> Deserialize<'de> for Quantities {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Quantities;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("game identifiers mapped to quantities")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut entries: A,
            ) -> Result<Quantities, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((name, quantity)) = entries.next_entry::<String, u32>()? {
                    if values.insert(name.clone(), quantity).is_some() {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate game identifier {name:?}"
                        )));
                    }
                }
                Ok(Quantities(values))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Progress {
    level: Option<u32>,
    within_level_xp: Option<u32>,
    other_statistics: Quantities,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Balances {
    coins: Option<u32>,
    diamonds: Option<u32>,
    roadside_coins: Option<u32>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DiskMap {
    #[serde(skip_serializing_if = "Option::is_none")]
    width_tiles: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height_tiles: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    object_version: Option<u32>,
    properties: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    object_list_position: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    objects: Option<Vec<DiskObject>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskObject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<i32>,
    #[serde(default = "empty_properties")]
    properties: Value,
}

fn empty_properties() -> Value {
    Value::Object(Map::new())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskStand {
    item: String,
    quantity: u32,
    price: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    buyer: Option<u64>,
    #[serde(default)]
    advertised: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DiskFarm {
    version: u32,
    #[serde(default)]
    farm_name: Option<String>,
    #[serde(default)]
    progress: Progress,
    #[serde(default)]
    balances: Balances,
    #[serde(default)]
    inventory: Quantities,
    #[serde(default)]
    helper_inventories: [Quantities; 2],
    #[serde(default)]
    roadside_stands: Vec<DiskStand>,
    #[serde(default)]
    farm_settings: Map<String, Value>,
    #[serde(default)]
    seasonal_state: Map<String, Value>,
    map: DiskMap,
    #[serde(default)]
    replay: ReplayState,
}

const NAMED_STATS: [(u32, &str); 10] = [
    (0, "empty"),
    (CASH, "coins"),
    (DIAMONDS, "diamonds"),
    (FREE_CASH, "roadside_coins"),
    (EXP_LEVEL, "level"),
    (EXP_POINTS, "within_level_xp"),
    (1_900_004, "achievement_points"),
    (1_900_007, "barn_rank"),
    (1_900_006, "silo_rank"),
    (1_900_008, "roadside_slots"),
];

pub(super) fn data_name(id: u32) -> String {
    if let Some((_, name)) = NAMED_STATS.iter().find(|(stat, _)| *stat == id) {
        return (*name).to_owned();
    }
    crate::replay::saved_data_names()
        .0
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("id:{id}"))
}

pub(super) fn data_id(name: &str) -> Result<u32> {
    if let Some((id, _)) = NAMED_STATS.iter().find(|(_, key)| *key == name) {
        return Ok(*id);
    }
    if let Some(id) = name.strip_prefix("id:") {
        return id
            .parse()
            .with_context(|| format!("invalid numeric identifier {name:?}"));
    }
    crate::replay::saved_data_names()
        .1
        .get(name)
        .copied()
        .with_context(|| format!("unknown game identifier {name:?}"))
}

fn names(items: &BTreeMap<u32, u32>) -> Quantities {
    Quantities(
        items
            .iter()
            .map(|(&id, &quantity)| (data_name(id), quantity))
            .collect(),
    )
}

fn ids(items: Quantities) -> Result<BTreeMap<u32, u32>> {
    let mut result = BTreeMap::new();
    for (name, quantity) in items.0 {
        ensure!(
            result.insert(data_id(&name)?, quantity).is_none(),
            "multiple keys refer to {name:?}"
        );
    }
    Ok(result)
}

impl DiskFarm {
    pub fn from_farm(farm: &Farm) -> Self {
        let mut stats = farm.player.stats.clone();
        let progress = Progress {
            level: stats.remove(&EXP_LEVEL),
            within_level_xp: stats.remove(&EXP_POINTS),
            other_statistics: Quantities::default(),
        };
        let balances = Balances {
            coins: stats.remove(&CASH),
            diamonds: stats.remove(&DIAMONDS),
            roadside_coins: stats.remove(&FREE_CASH),
        };
        let mut properties = farm.map.properties.clone();
        let object_list_position = farm.map.objects.as_ref().and_then(|_| {
            let position = properties.keys().position(|key| key == "Objects");
            properties.shift_remove("Objects");
            position
        });
        Self {
            version: VERSION,
            farm_name: farm.player.name.clone(),
            progress: Progress {
                other_statistics: names(&stats),
                ..progress
            },
            balances,
            inventory: names(&farm.player.inventory),
            helper_inventories: farm.player.helpers.each_ref().map(names),
            roadside_stands: farm
                .roadside
                .iter()
                .map(|stand| DiskStand {
                    item: data_name(stand.item),
                    quantity: stand.quantity,
                    price: stand.price,
                    buyer: stand.buyer,
                    advertised: stand.advertised,
                })
                .collect(),
            farm_settings: farm.farm_settings.clone(),
            seasonal_state: farm.seasonal_state.clone(),
            map: DiskMap {
                width_tiles: farm.map.width_tiles,
                height_tiles: farm.map.height_tiles,
                object_version: farm.map.object_version,
                properties,
                object_list_position,
                objects: farm.map.objects.as_ref().map(|objects| {
                    objects
                        .iter()
                        .map(|object| DiskObject {
                            kind: object.kind.map(data_name),
                            x: object.x,
                            y: object.y,
                            properties: object.properties.clone(),
                        })
                        .collect()
                }),
            },
            replay: farm.replay.clone(),
        }
    }

    pub fn into_farm(self) -> Result<Farm> {
        ensure!(
            self.version == VERSION,
            "unsupported farm save version {}",
            self.version
        );
        let mut stats = ids(self.progress.other_statistics).context("progress.other_statistics")?;
        for (id, value) in [
            (EXP_LEVEL, self.progress.level),
            (EXP_POINTS, self.progress.within_level_xp),
            (CASH, self.balances.coins),
            (DIAMONDS, self.balances.diamonds),
            (FREE_CASH, self.balances.roadside_coins),
        ] {
            ensure!(
                !stats.contains_key(&id),
                "use the dedicated field for {}",
                data_name(id)
            );
            stats.extend(value.map(|value| (id, value)));
        }
        crate::game::home::merge_free_cash(&mut stats);
        let [first, second] = self.helper_inventories;
        let mut properties = self.map.properties;
        for (key, present) in [
            ("TileMapWidth", self.map.width_tiles.is_some()),
            ("TileMapHeight", self.map.height_tiles.is_some()),
            ("ObjectVersion", self.map.object_version.is_some()),
        ] {
            ensure!(
                !present || properties.get(key).is_none_or(Value::is_null),
                "{key} is also defined in map.properties"
            );
        }

        let objects = self
            .map
            .objects
            .map(|objects| {
                ensure!(
                    !properties.contains_key("Objects"),
                    "map specifies two object lists"
                );
                let index = self.map.object_list_position.unwrap_or(properties.len());
                ensure!(
                    index <= properties.len(),
                    "map object list position is out of range"
                );
                properties.shift_insert(index, "Objects".to_owned(), Value::Null);
                objects
                    .into_iter()
                    .enumerate()
                    .map(|(index, object)| {
                        let read = || -> Result<FarmObject> {
                            let kind = object.kind.as_deref().map(data_id).transpose()?;
                            for (key, present) in [
                                ("ID", kind.is_some()),
                                ("X", object.x.is_some()),
                                ("Y", object.y.is_some()),
                            ] {
                                if present {
                                    let fields = object.properties.as_object().context(
                                        "typed object fields require a properties object",
                                    )?;
                                    ensure!(
                                        fields.get(key).is_none_or(Value::is_null),
                                        "{key} is also defined in properties"
                                    );
                                }
                            }
                            Ok(FarmObject {
                                kind,
                                x: object.x,
                                y: object.y,
                                properties: object.properties,
                            })
                        };
                        read().with_context(|| format!("map.objects[{index}]"))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        ensure!(
            objects.is_some() || self.map.object_list_position.is_none(),
            "map object list position requires objects"
        );
        Ok(Farm {
            player: Player {
                name: self.farm_name,
                stats,
                inventory: ids(self.inventory).context("inventory")?,
                helpers: [
                    ids(first).context("helper_inventories[0]")?,
                    ids(second).context("helper_inventories[1]")?,
                ],
            },
            roadside: self
                .roadside_stands
                .into_iter()
                .enumerate()
                .map(|(index, stand)| {
                    Ok(Stand {
                        item: data_id(&stand.item)
                            .with_context(|| format!("roadside_stands[{index}].item"))?,
                        quantity: stand.quantity,
                        price: stand.price,
                        buyer: stand.buyer,
                        advertised: stand.advertised,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
            farm_settings: self.farm_settings,
            seasonal_state: self.seasonal_state,
            map: FarmMap {
                width_tiles: self.map.width_tiles,
                height_tiles: self.map.height_tiles,
                object_version: self.map.object_version,
                properties,
                objects,
            },
            replay: self.replay,
        })
    }
}

/// Accept both the editable format and legacy starter/home exports.
pub(crate) fn decode_home(bytes: &[u8]) -> Result<HomeData> {
    let value: Value = serde_json::from_slice(bytes)?;
    let home = if let Some(version) = value.get("version") {
        ensure!(
            version.as_u64() == Some(u64::from(VERSION)),
            "unsupported farm save version {version}"
        );
        // Deserialize original text to let Serde report field locations.
        serde_json::from_slice::<DiskFarm>(bytes)?
            .into_farm()?
            .into_home()?
    } else {
        let mut home: HomeData = serde_json::from_slice(bytes)?;
        home.migrate_legacy()?;
        home
    };
    home.validate()?;
    Ok(home)
}

pub(crate) fn load_home(path: &Path) -> Result<HomeData> {
    (|| decode_home(&std::fs::read(path)?))()
        .with_context(|| format!("reading farm save {}", path.display()))
}
