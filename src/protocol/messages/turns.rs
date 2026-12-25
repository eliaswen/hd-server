//! Client turns (11292) and their commands.
use serde_json::Value;

/// 11292: client turn batch, decoded with the validated command schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndClientTurn {
    pub a: u32,
    /// Raw 32-bit word, including signed VInt representations (state checksum).
    pub b: u32,
    pub n: u32,
    /// Entire original stream after the three header VInts, including any unknown tail.
    pub commands: Vec<u8>,
    pub first_command_type: Option<u32>,
    pub rest: Vec<u8>,
    pub decoded: Vec<TurnCommand>,
    pub raw_remainder: Vec<u8>,
    #[cfg(test)]
    header: Vec<u8>,
}

/// Known semantic commands plus schema-decoded commands with unresolved effects.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnCommand {
    Schema {
        command_type: u32,
        fields: Vec<Value>,
        #[serde(skip)]
        raw: Vec<u8>,
    },
    TutorialCompleted {
        data_id: i32,
        tick: i32,
    },
    TutorialStarted {
        data_id: i32,
        tick: i32,
    },
    Harvest {
        object_id: i32,
        tick: i32,
    },
    FollowUp22 {
        object_id: i32,
        tick: i32,
    },
    FollowUp23 {
        object_id: i32,
        tick: i32,
    },
    Plant {
        object_id: i32,
        data_id: i32,
        tick: i32,
    },
    People {
        data_id: i32,
        tick: i32,
    },
}

impl TurnCommand {
    pub fn command_type(&self) -> u32 {
        match self {
            Self::Schema { command_type, .. } => *command_type,
            Self::Plant { .. } => 1,
            Self::Harvest { .. } => 2,
            Self::FollowUp22 { .. } => 22,
            Self::FollowUp23 { .. } => 23,
            Self::TutorialCompleted { .. } => 34,
            Self::TutorialStarted { .. } => 35,
            Self::People { .. } => 43,
        }
    }
    pub fn tick(&self) -> Option<u32> {
        let tick = match self {
            Self::Schema {
                command_type,
                fields,
                ..
            } => {
                return crate::game::commands::tick(*command_type, fields);
            }
            Self::Plant { tick, .. }
            | Self::Harvest { tick, .. }
            | Self::FollowUp22 { tick, .. }
            | Self::FollowUp23 { tick, .. }
            | Self::TutorialCompleted { tick, .. }
            | Self::TutorialStarted { tick, .. }
            | Self::People { tick, .. } => *tick,
        };
        u32::try_from(tick).ok()
    }
    pub fn meaning(&self) -> &'static str {
        crate::game::commands::name(self.command_type())
    }
    pub(super) fn read(input: &mut &[u8]) -> Option<Self> {
        let (kind, fields, raw) = crate::game::commands::decode(input)?;
        if ![1, 2, 22, 23, 34, 35, 43].contains(&kind) {
            return Some(Self::Schema {
                command_type: kind,
                fields,
                raw,
            });
        }
        let id = fields.first()?.as_i64()? as i32;
        let data_id = if kind == 1 {
            fields.get(1)?.as_i64()? as i32
        } else {
            id
        };
        let tick = fields.last()?.as_i64()? as i32;
        Some(match kind {
            1 => Self::Plant {
                object_id: id,
                data_id,
                tick,
            },
            2 => Self::Harvest {
                object_id: id,
                tick,
            },
            22 => Self::FollowUp22 {
                object_id: id,
                tick,
            },
            23 => Self::FollowUp23 {
                object_id: id,
                tick,
            },
            34 => Self::TutorialCompleted { data_id, tick },
            35 => Self::TutorialStarted { data_id, tick },
            43 => Self::People { data_id, tick },
            _ => unreachable!(),
        })
    }
    #[cfg(test)]
    pub(super) fn values(&self) -> Vec<i32> {
        match *self {
            Self::Schema { .. } => unreachable!("schema commands retain their original bytes"),
            Self::Plant {
                object_id,
                data_id,
                tick,
            } => vec![1, object_id, data_id, tick],
            Self::Harvest { object_id, tick } => vec![2, object_id, tick],
            Self::FollowUp22 { object_id, tick } => vec![22, object_id, tick],
            Self::FollowUp23 { object_id, tick } => vec![23, object_id, tick],
            Self::TutorialCompleted { data_id, tick } => vec![34, data_id, tick],
            Self::TutorialStarted { data_id, tick } => vec![35, data_id, tick],
            Self::People { data_id, tick } => vec![43, data_id, tick],
        }
    }
}

impl EndClientTurn {
    /// Decode a known prefix only. Unknown types and truncated commands remain
    /// byte-exact in raw_remainder, starting at the undecoded command type.
    pub fn parse(body: &[u8]) -> Option<Self> {
        let mut remaining = body;
        let a = turn_vint(&mut remaining)?;
        let b = turn_vint(&mut remaining)?;
        let n = turn_vint(&mut remaining)?;
        if n > 1000 {
            return None;
        }
        #[cfg(test)]
        let header = body[..body.len() - remaining.len()].to_vec();
        let commands = remaining.to_vec();
        let mut first = remaining;
        let first_command_type = if n > 0 {
            Some(turn_vint(&mut first)?)
        } else {
            None
        };
        let rest = first.to_vec();
        let mut decoded = Vec::new();
        for _ in 0..n {
            let mut candidate = remaining;
            let Some(command) = TurnCommand::read(&mut candidate) else {
                break;
            };
            decoded.push(command);
            remaining = candidate;
        }
        Some(Self {
            #[cfg(test)]
            header,
            a,
            b,
            n,
            commands,
            first_command_type,
            rest,
            decoded,
            raw_remainder: remaining.to_vec(),
        })
    }
    pub fn completed_tutorial_rows(body: &[u8]) -> Vec<u32> {
        Self::parse(body)
            .map(|turn| {
                turn.decoded
                    .into_iter()
                    .filter_map(|cmd| match cmd {
                        TurnCommand::TutorialCompleted { data_id, .. }
                            if (3600000..3600174).contains(&data_id) =>
                        {
                            Some(data_id as u32 - 3600000)
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    /// Re-encode the typed prefix and untouched tail, retaining declared count.
    #[cfg(test)]
    pub fn to_bytes(&self) -> Vec<u8> {
        fn put(out: &mut Vec<u8>, v: i32) {
            let mut n = v >> 6;
            out.push(
                (v as u8 & 0x3f)
                    | if v < 0 { 0x40 } else { 0 }
                    | if n != 0 && n != -1 { 0x80 } else { 0 },
            );
            while n != 0 && n != -1 {
                let next = n >> 7;
                out.push((n as u8 & 0x7f) | if next != 0 && next != -1 { 0x80 } else { 0 });
                n = next;
            }
        }
        let mut out = self.header.clone();
        for command in &self.decoded {
            if let TurnCommand::Schema { raw, .. } = command {
                out.extend(raw);
            } else {
                for v in command.values() {
                    put(&mut out, v);
                }
            }
        }
        out.extend(&self.raw_remainder);
        out
    }
}

// Local to the turn logger: the shared ByteStream VInt reader remains unchanged.
// Bit 6 carries the sign; return the resulting int32 bit pattern as a u32.
pub(crate) fn turn_vint(input: &mut &[u8]) -> Option<u32> {
    let (&first, rest) = input.split_first()?;
    *input = rest;
    let negative = first & 0x40 != 0;
    let mut value = u64::from(first & 0x3f);
    let mut more = first & 0x80 != 0;
    let mut bits = 6;
    while more {
        if bits >= 32 {
            return None;
        }
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= u64::from(byte & 0x7f) << bits;
        bits += 7;
        more = byte & 0x80 != 0;
    }
    if negative {
        // The client's readVInt treats the fifth byte's signed representation explicitly
        // sets bit 31. Extending above bit 33 would lose that sign on cast.
        if bits >= 32 {
            value |= 1 << 31;
        } else {
            value |= u64::MAX << bits;
        }
    }
    Some(value as u32)
}
