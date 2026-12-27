//! Atomically move thanked helpers into the recipient mailbox.
use super::{Backend, Store, model::Farm};
use crate::{
    protocol::letters::{self as wire, Letter},
    replay::gifts::{self, INBOX, OUTBOX, SEQUENCE},
};
use anyhow::{Context, Result};
use serde_json::json;
use std::collections::BTreeSet;

pub(super) fn flush_gifts(backend: &mut dyn Backend, sender: u64) -> Result<BTreeSet<u64>> {
    let mut from = backend.load_home(sender)?;
    let mut recipients = BTreeSet::new();
    while let Some(receiver) = from.replay_state[OUTBOX].as_array()
        .and_then(|pending| pending.first()).and_then(serde_json::Value::as_u64)
    {
        from.replay_state[OUTBOX].as_array_mut().unwrap().remove(0);
        if backend.account(receiver)?.is_none() || receiver == sender {
            backend.save_home(sender, &from)?;
            continue;
        }
        let mut to = backend.load_home(receiver)?;
        let sequence = to.replay_state[SEQUENCE].as_u64().unwrap_or_default()
            .checked_add(1).context("letter IDs exhausted")?;
        let mut letters = gifts::inbox(&to);
        letters.push(Letter {
            id: sequence,
            sender,
            name: from.farm_name.clone().unwrap_or_else(|| format!("Farm {sender}")),
            state: 0,
        });
        to.replay_state[INBOX] = serde_json::to_value(letters)?;
        to.replay_state[SEQUENCE] = json!(sequence);
        backend.save_farm_pair(
            (sender, &Farm::from_home(from.clone())?),
            (receiver, &Farm::from_home(to)?),
        )?;
        recipients.insert(receiver);
    }
    Ok(recipients)
}

impl Store {
    pub(super) fn publish_gifts(&self, backend: &mut dyn Backend, sender: u64) -> Result<()> {
        for receiver in flush_gifts(backend, sender)? {
            let mut hub = self.neighborhood_hub.lock().unwrap();
            if hub.online(receiver) {
                let mut home = backend.load_home(receiver)?;
                if gifts::deliver(&mut home)? {
                    backend.save_home(receiver, &home)?;
                    let letters = gifts::inbox(&home).into_iter().filter(|letter| letter.state != 0).collect::<Vec<_>>();
                    hub.send(receiver, wire::update(&letters));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn deliver_letters(&self, receiver: u64) -> Result<Vec<Letter>> {
        let mut backend = self.lock()?;
        let mut home = backend.load_home(receiver)?;
        if gifts::deliver(&mut home)? {
            backend.save_home(receiver, &home)?;
        }
        Ok(gifts::inbox(&home).into_iter().filter(|letter| letter.state != 0).collect())
    }

    pub(crate) fn letters(&self, receiver: u64) -> Result<crate::net::session::Outgoing> {
        Ok(wire::update(&self.deliver_letters(receiver)?))
    }
}
