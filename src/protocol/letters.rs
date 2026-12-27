//! Thank-you letters in 26017 and 28328.
use super::stream::{Reader, Writer};
use crate::net::session::Outgoing;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub(crate) const CAPACITY: usize = 60;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Letter {
    pub id: u64,
    pub sender: u64,
    pub name: String,
    /// Zero is an undelivered server record and never appears on the wire.
    pub state: u32,
}

pub(crate) fn encode(w: &mut Writer, letters: &[Letter]) {
    w.vint(letters.len() as u32);
    for letter in letters {
        w.vint(letter.state).vint(6).long(letter.id).string(&letter.name)
            .signed_vint((letter.sender >> 32) as i32).signed_vint(letter.sender as i32)
            .vint(0).vint(0).vint(0).int(u32::MAX).int(u32::MAX)
            .vint(0).int(u32::MAX).int(u32::MAX);
        for _ in 0..6 {
            w.vint(0);
        }
        w.int(u32::MAX).int(u32::MAX).vint(0).vint(0).int(u32::MAX).int(u32::MAX);
    }
}

pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Vec<Letter>> {
    let count = r.vint()? as usize;
    ensure!(count <= CAPACITY, "mailbox has too many letters");
    let mut letters = Vec::with_capacity(count);
    for _ in 0..count {
        let state = r.vint()?;
        ensure!(matches!(state, 2 | 3) && r.vint()? == 6, "unsupported letter");
        let id = r.long()?;
        let name = r.string()?.context("letter sender is missing its name")?;
        let sender = (u64::from(r.signed_vint()? as u32) << 32) | u64::from(r.signed_vint()? as u32);
        ensure!(r.raw(3)? == [0; 3], "unexpected letter fields");
        r.string()?;
        r.string()?;
        ensure!(r.vint()? == 0, "unexpected letter reward");
        r.string()?;
        r.string()?;
        ensure!(r.raw(6)? == [0; 6], "unexpected letter rewards");
        r.string()?;
        r.string()?;
        ensure!(r.raw(2)? == [0; 2], "unexpected letter reward count");
        r.bytes()?;
        r.bytes()?;
        letters.push(Letter { id, sender, name, state });
    }
    Ok(letters)
}

pub(crate) fn update(letters: &[Letter]) -> Outgoing {
    let mut writer = Writer::new();
    encode(&mut writer, letters);
    Outgoing { msg_type: 28328, body: writer.into_bytes(), corrupt: false }
}
