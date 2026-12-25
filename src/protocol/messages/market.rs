//! Roadside stands, the newspaper and fruit-tree help.
use anyhow::{Result, ensure};

use super::Message;
use crate::protocol::stream::{Reader, Writer};

/// 10219: request the current newspaper for the client's layout.
pub(crate) struct NewspaperRequest {
    pub phone_layout: bool,
    pub level: u32,
    pub capacity: u32,
    pub language: String,
}

impl Message for NewspaperRequest {
    const TYPE: u16 = 10219;
    fn encode(&self, w: &mut Writer) {
        w.bool(self.phone_layout).vint(self.level).vint(self.capacity).string(&self.language);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let request = Self {
            phone_layout: r.bool()?,
            level: r.vint()?,
            capacity: r.vint()?,
            language: r.string()?.unwrap_or_default(),
        };
        ensure!(matches!(request.capacity, 36 | 60), "invalid newspaper capacity");
        ensure!(request.language.len() <= 16, "invalid newspaper language");
        Ok(request)
    }
}

pub(crate) struct NewspaperListing {
    pub level: u32,
    pub seller: u64,
    pub price: u32,
    pub quantity: u32,
    pub item: u32,
}

pub(crate) struct Newspaper(pub Vec<NewspaperListing>);

impl Message for Newspaper {
    const TYPE: u16 = 28054;
    fn encode(&self, w: &mut Writer) {
        w.vint(0).vint(self.0.len() as u32);
        for listing in &self.0 {
            w.vint(listing.level).long(listing.seller).vint(listing.price)
                .vint(0).vint(listing.quantity).vint(listing.item);
        }
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        ensure!(r.vint()? == 0, "dynamic ads unsupported");
        let count = r.vint()?;
        ensure!(count <= 60, "too many newspaper listings");
        let mut listings = Vec::new();
        for _ in 0..count {
            let level = r.vint()?;
            let seller = r.long()?;
            let price = r.vint()?;
            r.vint()?;
            listings.push(NewspaperListing {
                level, seller, price, quantity: r.vint()?, item: r.vint()?,
            });
        }
        Ok(Self(listings))
    }
}

/// A player's roadside stand. A zero item ID denotes an empty stand.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoadsideStand {
    pub item: u32,
    pub quantity: u32,
    pub price: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buyer: Option<u64>,
    #[serde(default)]
    pub advertised: bool,
}

impl RoadsideStand {
    pub(super) fn encode(&self, w: &mut Writer) {
        if let Some(buyer) = self.buyer {
            w.bool(true).long(buyer).bool(self.advertised);
        } else {
            w.u8(u8::from(self.advertised) << 1);
        }
        w.vint(self.price).vint(self.quantity).vint(self.item);
    }

    pub(super) fn decode(r: &mut Reader) -> Result<Self> {
        let flags = r.u8()?;
        let (buyer, advertised) = if flags & 1 != 0 {
            let buyer = r.long()?;
            ensure!(buyer != 0, "sold roadside stand has zero buyer ID");
            (Some(buyer), r.bool()?)
        } else {
            (None, flags & 2 != 0)
        };
        Ok(Self {
            buyer,
            advertised,
            price: r.vint()?,
            quantity: r.vint()?,
            item: r.vint()?,
        })
    }
}

/// 12215: client asks Greg to purchase a listed stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GregPurchaseRequest {
    pub stand: u32,
    pub item: u32,
    pub quantity: u32,
    pub price: u32,
}

impl Message for GregPurchaseRequest {
    const TYPE: u16 = 12215;
    fn encode(&self, w: &mut Writer) {
        w.vint(self.stand).vint(self.item).vint(self.quantity).vint(self.price);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { stand: r.vint()?, item: r.vint()?, quantity: r.vint()?, price: r.vint()? })
    }
}

/// 23809: update the buyer on the player's own stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnStandSold {
    pub stand: u32,
    pub buyer: u64,
}

impl Message for OwnStandSold {
    const TYPE: u16 = 23809;
    fn encode(&self, w: &mut Writer) { w.vint(self.stand).long(self.buyer); }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { stand: r.vint()?, buyer: r.long()? })
    }
}

/// 26837: update a seller's stand and notify the client's stand listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoadsideStandSold {
    pub stand: u32,
    pub buyer: u64,
    pub seller: u64,
}

impl Message for RoadsideStandSold {
    const TYPE: u16 = 26837;
    fn encode(&self, w: &mut Writer) { w.vint(self.stand).long(self.buyer).long(self.seller); }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { stand: r.vint()?, buyer: r.long()?, seller: r.long()? })
    }
}

/// 21901: refill a stand on a visited farm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoadsideStandRefill {
    pub quantity: u32,
    pub stand: u32,
    pub price: u32,
    pub item: u32,
    pub owner: u64,
}

impl Message for RoadsideStandRefill {
    const TYPE: u16 = 21901;
    fn encode(&self, w: &mut Writer) {
        w.vint(self.quantity).vint(self.stand).vint(self.price).vint(self.item).long(self.owner);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { quantity: r.vint()?, stand: r.vint()?, price: r.vint()?, item: r.vint()?, owner: r.long()? })
    }
}

/// 21817: notify visitors of a revival on the owner's farm (by help key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FruitTreeRevived {
    pub help_id: i32,
    pub helper: u64,
    pub owner: u64,
}

impl Message for FruitTreeRevived {
    const TYPE: u16 = 21817;
    fn encode(&self, w: &mut Writer) {
        w.signed_vint(self.help_id).long(self.helper).long(self.owner);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { help_id: r.signed_vint()?, helper: r.long()?, owner: r.long()? })
    }
}

/// 23591: notify the owner of the helper, leaving growth for command 66.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FruitTreeReviveStarted {
    pub help_id: i32,
    pub owner: u64,
    pub helper: u64,
}

impl Message for FruitTreeReviveStarted {
    const TYPE: u16 = 23591;
    fn encode(&self, w: &mut Writer) {
        w.signed_vint(self.help_id).long(self.owner).long(self.helper);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { help_id: r.signed_vint()?, owner: r.long()?, helper: r.long()? })
    }
}

/// 23066: purchase result while visiting another farm. The fifth VInt's
/// meaning is unresolved, including its observed -1 sentinel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoadsidePurchaseResult {
    pub buyer: Option<u64>,
    pub owner: Option<u64>,
    pub kind: u32,
    pub quantity: u32,
    pub amount: u32,
    pub stand: u32,
    pub unknown: i32,
    pub item: u32,
}

impl Message for RoadsidePurchaseResult {
    const TYPE: u16 = 23066;
    fn encode(&self, w: &mut Writer) {
        if let Some(buyer) = self.buyer {
            w.bool(true).long(buyer).bool(self.owner.is_some());
        } else {
            w.u8(u8::from(self.owner.is_some()) << 1);
        }
        if let Some(owner) = self.owner { w.long(owner); }
        w.vint(self.kind).vint(self.quantity).vint(self.amount).vint(self.stand).signed_vint(self.unknown).vint(self.item);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let flags = r.u8()?;
        let (buyer, has_owner) = if flags & 1 != 0 {
            (Some(r.long()?), r.bool()?)
        } else { (None, flags & 2 != 0) };
        let owner = if has_owner { Some(r.long()?) } else { None };
        Ok(Self { buyer, owner, kind: r.vint()?, quantity: r.vint()?, amount: r.vint()?, stand: r.vint()?, unknown: r.signed_vint()?, item: r.vint()? })
    }
}
