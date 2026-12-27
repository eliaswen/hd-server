//! Durable request-board changes and the donor's server-command reservation.
use super::{Backend, Store, model::Farm};
use crate::{
    game::{neighborhood::Neighborhoods, request_board::Entry},
    net::session::Outgoing,
    protocol::{neighborhood::{self as wire, DonationRequest}, stream::Writer},
    replay::{self, request_board},
};
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, Weak};

pub(crate) struct Donation {
    key: (u64, u64),
    request: DonationRequest,
    entry: Entry,
    pub(crate) command: Outgoing,
}

pub(crate) enum DonationStart {
    WaitingForStock,
    Ready(Arc<Donation>),
    AlreadyReserved,
}

fn day() -> u64 {
    replay::now_ms() / 86_400_000
}

fn board_entries(state: &Neighborhoods, group: u64) -> impl Iterator<Item = &Entry> {
    state.player_social.boards.get(&group).into_iter().flat_map(|board| board.entries.values())
        .filter(move |entry| state.membership_id(entry.requester) == Some(group))
}

pub(super) fn board_message(state: &Neighborhoods, group: u64) -> Outgoing {
    wire::donation_board(board_entries(state, group))
}

pub(super) fn post(state: &mut Neighborhoods, player: u64, posts: Vec<(u32, u32)>) -> Result<u64> {
    let group = state.membership_id(player).context("item requests require neighborhood membership")?;
    for (item, requested) in posts {
        let id = u32::try_from(state.allocate()?)?;
        ensure!(id <= i32::MAX as u32, "request IDs exhausted");
        let board = state.player_social.boards.entry(group).or_default();
        board.entries.insert(player, Entry { id, requester: player, item, donated: 0, requested });
        board.statistics.entry(player).or_default().add(day(), false, requested);
    }
    Ok(group)
}

impl Store {
    pub(super) fn materialize_donations(&self, player: u64) -> Result<()> {
        let mut backend = self.lock()?;
        let mut home = backend.load_home(player)?;
        if request_board::settle_receipts(&mut home, |_| true)? {
            backend.save_home(player, &home)?;
        }
        Ok(())
    }

    pub(super) fn broadcast_board(&self, state: &Neighborhoods, group: u64) {
        let out = board_message(state, group);
        let mut hub = self.neighborhood_hub.lock().unwrap();
        for &member in state.groups[&group].members.keys() {
            hub.send(member, out.clone());
        }
    }

    pub(crate) fn start_donation(&self, player: u64, request: DonationRequest) -> Result<DonationStart> {
        ensure!(request.donor == player && request.requester != player, "invalid donor");
        let backend = self.lock()?;
        let state = backend.load_neighborhoods()?;
        let entry = validated_entry(&state, &request)?;
        let mut donor = backend.load_home(player)?;
        let mut receiver = backend.load_home(request.requester)?;
        request_board::settle_receipts(&mut receiver, |_| true)?;
        request_board::receive(&mut receiver, request.item, request.qty)?;
        if donor.avatar_stats.get(&request.item).copied().unwrap_or_default() < request.qty {
            return Ok(DonationStart::WaitingForStock);
        }
        request_board::donate(&mut donor, request.item, request.qty)?;
        let key = (request.group, request.requester);
        let mut reservations = self.reservations.lock().unwrap();
        reservations.donations.retain(|_, entry| entry.strong_count() > 0);
        if reservations.donations.contains_key(&key)
            || reservations.donations.values().filter_map(Weak::upgrade)
                .any(|pending| pending.request.donor == player)
        {
            return Ok(DonationStart::AlreadyReserved);
        }
        let command = wire::donation_command(197, request, &entry, reservations.command_id());
        let pending = Arc::new(Donation { key, request, entry, command });
        reservations.donations.insert(key, Arc::downgrade(&pending));
        Ok(DonationStart::Ready(pending))
    }

    pub(crate) fn settle_donation(&self, donation: &Arc<Donation>) -> Result<()> {
        let request = &donation.request;
        let mut backend = self.lock()?;
        let mut reservations = self.reservations.lock().unwrap();
        if !reservations.donations.get(&donation.key).and_then(Weak::upgrade)
            .is_some_and(|pending| Arc::ptr_eq(&pending, donation))
        {
            return Ok(());
        }
        let previous = backend.load_neighborhoods()?;
        let entry = validated_entry(&previous, request)?;
        ensure!(entry.id == donation.entry.id, "request was replaced");
        let mut next = previous.clone();
        let board = next.player_social.boards.get_mut(&request.group).unwrap();
        board.entries.insert(request.requester, entry.clone());
        board.statistics.entry(request.donor).or_default().add(day(), true, request.qty);
        let mut donor = backend.load_home(request.donor)?;
        let mut receiver = backend.load_home(request.requester)?;
        request_board::donate(&mut donor, request.item, request.qty)?;
        let mut capacity_check = receiver.clone();
        request_board::settle_receipts(&mut capacity_check, |_| true)?;
        request_board::receive(&mut capacity_check, request.item, request.qty)?;
        let notice = wire::donation_command(198, *request, &entry, reservations.command_id());
        drop(reservations);
        let derby_help = self.queue_derby_help(&next, &mut donor, request.donor)?;
        let mut hub = self.neighborhood_hub.lock().unwrap();
        let online = hub.farm_owner_is_home(request.requester);
        if online {
            let mut receipts = request_board::receipts(&receiver)?;
            receipts.push(request_board::Receipt { item: request.item, qty: request.qty, command: notice.body.clone() });
            receiver.replay_state[request_board::RECEIPTS] = serde_json::to_value(receipts)?;
        } else {
            receiver = capacity_check;
        }
        backend.save_farm_pair_with_social(
            (request.donor, &Farm::from_home(donor)?),
            (request.requester, &Farm::from_home(receiver)?),
            Some((&previous, &next)),
        )?;
        if online {
            hub.send_farm_owner(request.requester, notice);
        }
        if let Some(out) = derby_help {
            hub.send(request.donor, out);
        }
        drop(hub);
        self.reservations.lock().unwrap().donations.remove(&donation.key);
        self.broadcast_board(&next, request.group);
        Ok(())
    }
}

fn validated_entry(state: &Neighborhoods, request: &DonationRequest) -> Result<Entry> {
    ensure!(
        state.membership_id(request.donor) == Some(request.group)
            && state.membership_id(request.requester) == Some(request.group),
        "donation requires shared neighborhood membership"
    );
    let mut entry = state.player_social.boards.get(&request.group)
        .and_then(|board| board.entries.get(&request.requester)).cloned().context("request missing")?;
    ensure!(entry.item == request.item && request.qty > 0
        && request.qty <= entry.requested.saturating_sub(entry.donated), "donation exceeds request");
    entry.donated += request.qty;
    Ok(entry)
}

pub(super) fn trading_stats(backend: &dyn Backend, state: &Neighborhoods, group: u64) -> Result<Outgoing> {
    let mut writer = Writer::new();
    let members = &state.groups[&group].members;
    let board = state.player_social.boards.get(&group);
    writer.vint(members.len() as u32);
    for &id in members.keys() {
        let (name, level) = backend.player_identity(id)?;
        writer.long(id).string(name.as_deref().unwrap_or("Farmer")).vint(level).vint(0);
        let counts = board.and_then(|board| board.statistics.get(&id)).map_or([[0; 2]; 3], |stats| stats.counts(day()));
        for [requested, donated] in counts {
            writer.vint(requested).vint(donated);
        }
    }
    let week = 7 * 86_400;
    writer.vint((week - replay::now_ms() / 1000 % week) as u32);
    Ok(Outgoing { msg_type: 22533, body: writer.into_bytes(), corrupt: false })
}
