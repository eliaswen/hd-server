//! Reservations tie a roadside purchase to the session that received its command.
use super::{Store, model::Farm};
use crate::{
    game::home::CASH,
    net::session::Outgoing,
    protocol::messages::{RoadsidePurchaseResult, RoadsideStand, RoadsideStandRefill, RoadsideStandSold},
    protocol::stream::Writer,
    replay::market,
};
use anyhow::{Context, Result};
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, Weak}};

#[derive(Default)]
pub(super) struct Reservations {
    next_id: u32,
    pub(super) help: BTreeMap<(u64, u32, i64), Weak<super::help::FarmHelp>>,
    stands: BTreeMap<(u64, usize), Weak<Purchase>>,
    pub(super) donations: BTreeMap<(u64, u64), Weak<super::request_board::Donation>>,
}

impl Reservations {
    pub(super) fn command_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = (id + 1) & i32::MAX as u32;
        id
    }
}

pub(crate) struct Purchase {
    buyer: u64,
    seller: u64,
    index: usize,
    listing: RoadsideStand,
    pub(crate) command: Outgoing,
}

impl Store {
    pub(crate) fn allocate_server_command_id(&self) -> u32 {
        self.reservations.lock().unwrap().command_id()
    }

    pub(super) fn reserved_stands(&self, seller: u64) -> BTreeSet<usize> {
        self.reservations.lock().unwrap().stands.range((seller, 0)..=(seller, usize::MAX))
            .filter_map(|(&(_, index), purchase)| (purchase.strong_count() > 0).then_some(index))
            .collect()
    }

    pub(crate) fn request_purchase(
        &self, buyer: u64, seller: u64, index: usize, item: u32, shown: Option<&RoadsideStand>,
    ) -> Result<(Option<Arc<Purchase>>, Option<Outgoing>)> {
        let backend = self.lock()?;
        let mut seller_home = backend.load_home(seller)?;
        market::catch_up_reserved(&mut seller_home, crate::replay::now_ms(), &self.reserved_stands(seller));
        if index >= market::total(&seller_home) {
            return Ok((None, None));
        }
        let empty = RoadsideStand::default();
        let stand = seller_home.roadside_stands.get(index).unwrap_or(&empty);
        let response = |kind, buyer, amount| Outgoing::new(&RoadsidePurchaseResult {
            buyer, owner: Some(seller), kind, quantity: stand.quantity,
            amount, stand: index as u32, unknown: -1, item: stand.item,
        });
        let mut reservations = self.reservations.lock().unwrap();
        reservations.stands.retain(|_, entry| entry.strong_count() > 0);
        if let Some(held) = reservations.stands.get(&(seller, index)).and_then(Weak::upgrade) {
            return Ok((None, (held.buyer != buyer).then(|| response(3, Some(held.buyer), 0))));
        }
        if let Some(sold_to) = stand.buyer {
            return Ok((None, Some(response(3, Some(sold_to), 0))));
        }
        if item == 0 || stand.item != item || !shown.is_some_and(|shown| same_stack(shown, stand)) {
            return Ok((None, Some(refill(seller, index, stand))));
        }
        let buyer_home = backend.load_home(buyer)?;
        if buyer == seller || !crate::replay::feature_enabled("RoadsideShop", &seller_home)?
            || market::can_buy(&buyer_home, stand).is_err()
        {
            return Ok((None, Some(response(2, Some(buyer), 0))));
        }
        let stat = |id| buyer_home.avatar_stats.get(&id).copied().unwrap_or(0);
        let short = stand.price.saturating_sub(stat(CASH));
        if short != 0 {
            return Ok((None, Some(response(4, Some(buyer), short))));
        }

        let command_id = reservations.command_id();
        let mut writer = Writer::new();
        writer.vint(243).long(buyer).long(seller).int(item).int(index as u32)
            .int(stand.quantity).int(stand.price).vint(command_id).vint(0);
        let reservation = Arc::new(Purchase {
            buyer, seller, index, listing: stand.clone(),
            command: Outgoing { msg_type: 28430, body: writer.into_bytes(), corrupt: false },
        });
        reservations.stands.insert((seller, index), Arc::downgrade(&reservation));
        Ok((Some(reservation), Some(response(0, Some(buyer), stand.price))))
    }

    pub(crate) fn complete_purchase(&self, purchase: &Arc<Purchase>) -> Result<Option<Outgoing>> {
        let mut backend = self.lock()?;
        let mut reservations = self.reservations.lock().unwrap();
        let key = (purchase.seller, purchase.index);
        let current = reservations.stands.get(&key).and_then(Weak::upgrade);
        if !current.is_some_and(|current| Arc::ptr_eq(&current, purchase)) {
            return Ok(None);
        }
        let mut buyer = backend.load_home(purchase.buyer)?;
        let mut seller = backend.load_home(purchase.seller)?;
        let empty = RoadsideStand::default();
        let stand = seller.roadside_stands.get(purchase.index).unwrap_or(&empty);
        if !same_stack(stand, &purchase.listing) || stand.buyer.is_some()
            || market::buy(&mut buyer, stand).is_err()
        {
            reservations.stands.remove(&key);
            return Ok(Some(refill(purchase.seller, purchase.index, stand)));
        }

        market::sale(&mut seller, purchase.index, purchase.buyer);
        buyer.validate()?;
        seller.validate()?;
        let buyer = Farm::from_home(buyer)?;
        let seller = Farm::from_home(seller)?;
        backend.save_farm_pair((purchase.buyer, &buyer), (purchase.seller, &seller))
            .context("committing roadside purchase")?;
        reservations.stands.remove(&key);
        let message = Outgoing::new(&RoadsideStandSold {
            seller: purchase.seller, buyer: purchase.buyer, stand: purchase.index as u32,
        });
        self.neighborhood_hub.lock().unwrap().send_to_farm(purchase.seller, false, purchase.buyer, message);
        Ok(None)
    }
}

fn same_stack(a: &RoadsideStand, b: &RoadsideStand) -> bool {
    (a.item, a.quantity, a.price) == (b.item, b.quantity, b.price)
}

fn refill(owner: u64, index: usize, stand: &RoadsideStand) -> Outgoing {
    Outgoing::new(&RoadsideStandRefill {
        quantity: stand.quantity, price: stand.price, item: stand.item,
        stand: index as u32, owner,
    })
}
