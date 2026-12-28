//! Schema-driven command boundaries. Semantics are deliberately separate.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::OnceLock};
#[derive(Clone, Deserialize)]
struct Field {
    t: String,
    #[serde(default)]
    count: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    elem: Vec<Field>,
    #[serde(default)]
    fields: Vec<Field>,
}
/// Parse the cached tables now (see `Server::start`).
pub(crate) fn preload() {
    schema();
}

fn schema() -> &'static BTreeMap<String, Vec<Field>> {
    static DATA: OnceLock<BTreeMap<String, Vec<Field>>> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut fields: BTreeMap<String, Vec<Field>> =
            serde_json::from_str(&crate::data::resource_data::load("command-schema.json")).unwrap();
        // Truck-help lists carry quantities following each item, and use the
        // standard server-command trailer.
        let fill: Vec<Field> = serde_json::from_str(r#"[
            {"t":"pair"}, {"t":"pair"}, {"t":"vint"},
            {"t":"list","count":"vint","elem":[{"t":"vint"},{"t":"vint"}]},
            {"t":"list","count":"vint","elem":[{"t":"vint"},{"t":"vint"}]},
            {"t":"vint","role":"id"}, {"t":"vint","role":"tick"}
        ]"#).expect("truck fill schema");
        fields.insert("261".into(), fill.clone());
        fields.insert("262".into(), fill);
        for kind in ["167", "170", "174"] {
            let donation = fields.get_mut(kind).expect("donation command schema");
            donation.extend(serde_json::from_str::<Vec<Field>>(r#"[
                {"t":"vint","role":"id"}, {"t":"vint","role":"tick"}
            ]"#).expect("donation command trailer"));
        }
        // The static schema has the length of 170's list both as a field and as
        // the list's own count.
        if let Some(Field { fields: taken, .. }) = fields.get_mut("170").and_then(|taken| taken.first_mut())
            && taken.iter().position(|field| field.t == "list") == Some(5)
        {
            taken.remove(4);
        }
        fields.insert("263".into(), serde_json::from_str(r#"[
            {"t":"pair"},
            {"t":"list","count":"vint","elem":[
                {"t":"list","count":"vint","elem":[{"t":"vint"}]},
                {"t":"list","count":"vint","elem":[{"t":"vint"}]},
                {"t":"vint"}, {"t":"vint"}, {"t":"vint"}, {"t":"vint"},
                {"t":"bool"}, {"t":"vint"}, {"t":"vint"}, {"t":"bool"},
                {"t":"vint"}, {"t":"vint"}, {"t":"vint"}, {"t":"vint"},
                {"t":"vint"}, {"t":"vint"}, {"t":"opt_pair"},
                {"t":"vint"}, {"t":"vint"}, {"t":"bool"}, {"t":"bool"}
            ]},
            {"t":"vint","role":"id"}, {"t":"vint","role":"tick"}
        ]"#).expect("truck order publication schema"));
        // A request entry has an optional final ID. The original extracted
        // layout read it even when its presence bit was clear.
        for kind in ["197", "198"] {
            let mut donation: Vec<Field> = serde_json::from_str(r#"[
                {"t":"pair"},{"t":"pair"},{"t":"pair"},{"t":"vint"},{"t":"bool"},
                {"t":"nested","fields":[
                    {"t":"pair"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint"},
                    {"t":"list","count":"vint","elem":[
                        {"t":"pair"},{"t":"string"},{"t":"vint"},{"t":"vint"},{"t":"vint"},
                        {"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint"}
                    ]},{"t":"opt_pair"}
                ]}
            ]"#).expect("donation command schema");
            if kind == "198" {
                donation.push(serde_json::from_str(r#"{"t":"vint"}"#).unwrap());
            }
            donation.extend(serde_json::from_str::<Vec<Field>>(r#"[
                {"t":"vint","role":"id"}, {"t":"vint","role":"tick"}
            ]"#).expect("donation command trailer"));
            fields.insert(kind.into(), donation);
        }
        fields.insert("168".into(), serde_json::from_str(r#"[
            {"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"opt_pair"},{"t":"bool"},
            {"t":"vint","role":"id"},{"t":"vint","role":"tick"}
        ]"#).expect("regular Derby finish schema"));
        fields.insert("171".into(), serde_json::from_str(r#"[
            {"t":"pair"},{"t":"pair"},{"t":"vint"},{"t":"vint"},{"t":"bool"},{"t":"vint"},{"t":"bool"},
            {"t":"vint","role":"id"},{"t":"vint","role":"tick"}
        ]"#).expect("regular Derby trash schema"));
        fields
    })
}
// These membership layouts supersede the extracted generic schema, which
// omitted the length-prefixed name/blob in command 134.
fn fields_for(kind: u32) -> Option<&'static [Field]> {
    static MEMBERSHIP: OnceLock<BTreeMap<String, Vec<Field>>> = OnceLock::new();
    if matches!(kind, 134..=138) {
        let map = MEMBERSHIP.get_or_init(|| serde_json::from_str(r#"{
            "134": [{"t":"pair"},{"t":"blob"},{"t":"bool"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"bool"},{"t":"vint","role":"id"},{"t":"vint","role":"tick"}],
            "135": [{"t":"pair"},{"t":"vint","role":"id"},{"t":"vint","role":"tick"}],
            "136": [{"t":"pair"},{"t":"vint"},{"t":"vint"},{"t":"vint"},{"t":"vint","role":"id"},{"t":"vint","role":"tick"}],
            "137": [{"t":"pair"},{"t":"vint"},{"t":"vint","role":"id"},{"t":"vint","role":"tick"}],
            "138": [{"t":"pair"},{"t":"vint","role":"tick"}]
        }"#).expect("membership schema"));
        return map.get(&kind.to_string()).map(Vec::as_slice);
    }
    schema().get(&kind.to_string()).map(Vec::as_slice)
}
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    bit: usize,
    budget: usize,
}
impl Reader<'_> {
    fn raw(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.pos.checked_add(n)?;
        let result = self.bytes.get(self.pos..end)?;
        self.pos = end;
        self.bit = 0;
        Some(result)
    }
    fn number(&mut self, t: &str) -> Option<i64> {
        Some(match t {
            "vint" => {
                self.bit = 0;
                let mut rest = self.bytes.get(self.pos..)?;
                let before = rest.len();
                let n = crate::protocol::messages::turn_vint(&mut rest)? as i32;
                self.pos += before - rest.len();
                i64::from(n)
            }
            "int8" => i64::from(self.raw(1)?[0] as i8),
            "u16" => i64::from(u16::from_be_bytes(self.raw(2)?.try_into().ok()?)),
            "u32" => i64::from(u32::from_be_bytes(self.raw(4)?.try_into().ok()?)),
            _ => return None,
        })
    }
    fn fields(&mut self, fields: &[Field], depth: usize) -> Option<Vec<Value>> {
        if depth > 16 {
            return None;
        }
        let mut result = Vec::new();
        for f in fields {
            self.budget = self.budget.checked_sub(1)?;
            result.push(match f.t.as_str() {
                "vint" | "int8" | "u16" | "u32" => json!(self.number(&f.t)?),
                "bool" => {
                    if self.bit == 0 {
                        self.pos = self.pos.checked_add(1)?;
                    }
                    let byte = *self.bytes.get(self.pos.checked_sub(1)?)?;
                    let value = byte & (1 << self.bit) != 0;
                    self.bit = (self.bit + 1) % 8;
                    json!(value)
                }
                "opt_pair" => {
                    let present = self.raw(1)?[0] & 1 != 0;
                    if present { json!([self.number("u32")?, self.number("u32")?]) } else { Value::Null }
                }
                "pair" => json!([self.number("u32")?, self.number("u32")?]),
                "string" | "blob" => {
                    let n = self.number("u32")? as u32 as i32;
                    if n == -1 {
                        Value::Null
                    } else {
                        if !(0..=900000).contains(&n) {
                            return None;
                        }
                        // Retain bytes, including non-UTF8 string payloads.
                        json!(self.raw(n as usize)?)
                    }
                }
                "nested" => json!(self.fields(&f.fields, depth + 1)?),
                "list" => {
                    // The client writes a null list as -1.
                    let n = match self.number(&f.count)? { -1 => 0, n => n };
                    if !(0..=10000).contains(&n) {
                        return None;
                    }
                    // The static schema did not trace the element decoder here.
                    if n != 0 && f.elem.is_empty() {
                        return None;
                    }
                    let mut items = Vec::new();
                    for _ in 0..n {
                        items.push(self.fields(&f.elem, depth + 1)?);
                    }
                    json!(items)
                }
                _ => return None,
            });
        }
        Some(result)
    }
}
/// No input is committed on failure, including invalid/special factory arms.
pub fn decode(input: &mut &[u8]) -> Option<(u32, Vec<Value>, Vec<u8>)> {
    let original = *input;
    let mut r = Reader {
        bytes: original,
        pos: 0,
        bit: 0,
        budget: 100000,
    };
    let kind = u32::try_from(r.number("vint")?).ok()?;
    let fields = fields_for(kind)?;
    // Empty schemas are invalid or special handlers, not zero-byte commands.
    if fields.is_empty() && kind != 177 {
        return None;
    }
    let values = r.fields(fields, 0)?;
    let raw = original[..r.pos].to_vec();
    *input = &original[r.pos..];
    Some((kind, values, raw))
}
/// Whether an echoed server command is the one that was sent. The client fills in the
/// execution tick and writes an absent optional pair as -1.
pub fn same_command(sent: &[u8], echo: &[u8]) -> bool {
    fn clean(value: &mut Value) {
        let Value::Array(items) = value else { return };
        if items.len() == 2 && items.iter().all(|item| item.as_u64() == Some(0xffff_ffff)) {
            *value = Value::Null;
        } else {
            items.iter_mut().for_each(clean);
        }
    }
    let normal = |mut bytes: &[u8]| {
        let (kind, mut values, _) = decode(&mut bytes)?;
        values.pop();
        values.iter_mut().for_each(clean);
        Some((kind, values))
    };
    normal(sent).is_some_and(|sent| normal(echo) == Some(sent))
}
/// Read the tick at the location identified by the command's wire schema.
pub fn tick(kind: u32, values: &[Value]) -> Option<u32> {
    fn find(fields: &[Field], values: &[Value]) -> Option<u32> {
        for (field, value) in fields.iter().zip(values) {
            if field.role == "tick" {
                return u32::try_from(value.as_i64()?).ok();
            }
            if field.t == "nested" {
                if let Some(tick) = find(&field.fields, value.as_array()?) {
                    return Some(tick);
                }
            }
        }
        None
    }

    find(fields_for(kind)?, values)
}

#[path = "command_names.rs"]
mod names;
pub use names::name;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_captured_derby_task_echo_decodes_in_full() {
        // Slot 1, task 16200057, quantity 16, 431 minutes, 62 points.
        let bytes: Vec<u8> = [
            0xaa, 0x02, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0x01, 0xb9, 0xc5, 0xb9, 0x0f,
            0x01, 0x10, 0xaf, 0x06, 0x3e, 0x01, 0x00, 0x7f, 0x7f, 0x02, 0xa2, 0x14,
        ].into();
        let mut input = bytes.as_slice();
        let (kind, values, _) = decode(&mut input).unwrap();
        assert!(input.is_empty());
        assert_eq!(kind, 170);
        assert_eq!(values[0].as_array().unwrap()[2..8], [json!(1), json!(16200057), json!([[16]]), json!(431), json!(62), json!(1)]);
        assert_eq!(values.last(), Some(&json!(1314)));
    }
    #[test]
    fn command_ticks_follow_the_schema() {
        assert_eq!(tick(235, &[json!(91), json!(8)]), Some(91));
        assert_eq!(
            tick(226, &[json!(4), json!(92), json!(1_000_000)]),
            Some(92)
        );
        assert_eq!(tick(296, &[json!([93, [0, 1], 8, [1]])]), Some(93));
        assert_eq!(tick(272, &[json!([false, [0, 1]])]), None);
        use crate::protocol::stream::Writer;
        let mut command = Writer::new();
        command.vint(231).vint(0).long(0).bool(false).long(0).vint(0).vint(0);
        let mut zero = command.clone();
        zero.vint(0);
        assert_eq!(decode(&mut zero.into_bytes().as_slice()).unwrap().0, 231);
        // An unresolved element decoder cannot be treated as reading zero bytes.
        command.vint(1).vint(0);
        let bytes = command.into_bytes();
        let mut input = bytes.as_slice();
        assert!(decode(&mut input).is_none());
        assert_eq!(input, bytes);
    }

    #[test]
    fn primitives_and_bounds() {
        let fs: Vec<Field> = serde_json::from_value(json!([
            {"t":"bool"},{"t":"bool"},{"t":"int8"},{"t":"u16"},{"t":"u32"},
            {"t":"pair"},{"t":"string"},{"t":"blob"},
            {"t":"list","count":"vint","elem":[{"t":"bool"},{"t":"bool"}]}
        ]))
        .unwrap();
        let bytes = [
            3, 255, 1, 2, 0, 0, 0, 9, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 2, 0xff, 0x41, 255, 255,
            255, 255, 2, 1,
        ];
        let mut r = Reader {
            bytes: &bytes,
            pos: 0,
            bit: 0,
            budget: 100,
        };
        let v = r.fields(&fs, 0).unwrap();
        assert_eq!(
            v,
            json!([
                true,
                true,
                -1,
                258,
                9,
                [1, 2],
                [255, 65],
                null,
                [[true, false], [false, false]]
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        assert_eq!(r.pos, bytes.len());
        for kind in [76, 78, 84, 85, 108, 117, 224, 275, 276, 277, 305] {
            let mut w = crate::protocol::stream::Writer::new();
            w.vint(kind);
            let bytes = w.into_bytes();
            let mut input = bytes.as_slice();
            assert!(decode(&mut input).is_none());
            assert_eq!(input, bytes);
        }
    }

    #[test]
    fn captured_echoes_match_the_commands_that_were_sent() {
        let bytes = |hex: &str| (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>();
        // Recorded live: the server's command, then the client's echo.
        let pairs = [
            // Derby help credit.
            ("b30200000000000000010000000000000015010300", "b302000000000000000100000000000000150103b270"),
            // Donation given.
            ("85030000000000000001000000000000001000000000000000150101000000000000001585ea30010a1000000200",
             "85030000000000000001000000000000001000000000000000150101000000000000001585ea30010a100001ffffffffffffffff02a70c"),
            // Donation received, with an empty and with a null list.
            ("86030000000000000001000000000000001500000000000000100101000000000000001585ea30060a100000000b00",
             "86030000000000000001000000000000001500000000000000100101000000000000001585ea30060a100001ffffffffffffffff000b8d18"),
            ("86030000000000000001000000000000001000000000000000150101000000000000001085ea30010a110000000200",
             "86030000000000000001000000000000001000000000000000150101000000000000001085ea30010a117f01ffffffffffffffff0002a06c"),
            // Roadside purchase.
            ("b3030000000000000015000000000000001000061a82000000040000000a000000140600",
             "b3030000000000000015000000000000001000061a82000000040000000a0000001406a903"),
            // Boat and truck help.
            ("860400000000000000100000000000000015eecdcdd67604a1cbc9020287ea300281ea3002a28db7010202a3f9e7013ba3f7e701b2020500",
             "860400000000000000100000000000000015eecdcdd60604a1cbc9020287ea300281ea3002a28db7010202a3f9e7013ba3f7e701b20205950b"),
            ("b004010000000000000015010000000000000010a18db7010901be01b50100000000000000",
             "b004010000000000000015010000000000000010a18db7010901be01b5010000000000008e08"),
        ];
        for (i, (sent, echo)) in pairs.iter().enumerate() {
            assert!(same_command(&bytes(sent), &bytes(echo)), "pair {i}");
            for (j, (_, other)) in pairs.iter().enumerate().filter(|&(j, _)| j != i) {
                assert!(!same_command(&bytes(sent), &bytes(other)), "pairs {i} and {j}");
            }
        }
        // Another quantity is another command.
        assert!(!same_command(&bytes(pairs[4].0), &bytes(&pairs[4].1.replace("0000000a", "0000000b"))));
    }
}
