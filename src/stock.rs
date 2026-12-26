//! The stock of a housed villager. It has no workstation to restock at, so a click does it.
use mod_api::{EntityRef, PlayerRef, ServerHost};

use crate::housing;
use crate::nbt::{Compound, Tag, field};
use crate::upgrades::{PLAIN_PACE, wait};

/// Vanilla's restock limits, in ticks: twice a day, the second not before `SECOND_RESTOCK`.
const RESTOCKS_A_DAY: i32 = 2;
const SECOND_RESTOCK: i64 = 2400;
const NEW_DAY: i64 = 12000;

/// Restocks a housed villager that has run out of something, just before its trades are shown.
/// When it is too early for that, `player` is told how long is left.
pub fn restock(host: &mut dyn ServerHost, player: PlayerRef, villager: EntityRef) {
    if housing::is_trading(host, villager) {
        return;
    }
    if let Some([ticks, _]) = refill(host, villager, PLAIN_PACE) {
        housing::tell_wait(host, player, "restocks_in", ticks);
    }
}

/// Restocks a villager that has run out of something, or gives the ticks until it can, and those
/// of the whole wait.
/// `pace` is that of its block.
pub fn refill(host: &mut dyn ServerHost, villager: EntityRef, pace: i32) -> Option<[i64; 2]> {
    let now = villager.level(host)?.game_time(host)?;
    match stock(&villager.nbt(host)?, now, pace) {
        Stock::Fine => None,
        Stock::Refilled(changes) => {
            villager.merge_nbt(host, changes);
            None
        }
        Stock::Wait(ticks, whole) => Some([ticks, whole]),
    }
}

#[derive(Debug, PartialEq)]
enum Stock {
    /// Nothing is sold out.
    Fine,
    /// The data a restock changes.
    Refilled(Compound),
    /// Something is sold out, and the next restock is this many ticks away, of a wait this long.
    Wait(i64, i64),
}

/// What a villager clicked at game time `now` has in stock. Only a sold out offer uses up one of
/// the day's restocks; the restock then fills every offer.
fn stock(villager: &Compound, now: i64, pace: i32) -> Stock {
    let Some(Tag::Compound(offers)) = field(villager, "Offers") else {
        return Stock::Fine;
    };
    let Some(Tag::List(recipes)) = field(offers, "Recipes") else {
        return Stock::Fine;
    };
    if !recipes.iter().any(is_sold_out) {
        return Stock::Fine;
    }
    let last = match field(villager, "LastRestock") {
        Some(Tag::Long(last)) => *last,
        _ => 0,
    };
    let [second_restock, new_day] = [SECOND_RESTOCK, NEW_DAY].map(|ticks| wait(ticks, pace));
    // A villager from another world may have restocked in this one's future.
    let today = if now > last + new_day || now < last {
        0
    } else {
        int(villager, "RestocksToday", 0)
    };
    if today > 0 {
        let pause = if today < RESTOCKS_A_DAY {
            second_restock
        } else {
            new_day
        };
        let next = last + pause + 1;
        if now < next {
            return Stock::Wait(next - now, pause + 1);
        }
    }
    let mut offers = offers.clone();
    let recipes = recipes.iter().cloned().map(refilled).collect();
    offers.insert("Recipes".into(), Tag::List(recipes));
    Stock::Refilled(Compound::from([
        ("Offers".into(), Tag::Compound(offers)),
        ("LastRestock".into(), Tag::Long(now)),
        ("RestocksToday".into(), Tag::Int(today + 1)),
    ]))
}

fn is_sold_out(recipe: &Tag) -> bool {
    matches!(recipe, Tag::Compound(r) if int(r, "uses", 0) >= int(r, "maxUses", 4))
}

/// One offer in stock again, its demand moved by how much of it was sold, as in vanilla.
fn refilled(recipe: Tag) -> Tag {
    let Tag::Compound(mut recipe) = recipe else {
        return recipe;
    };
    let uses = int(&recipe, "uses", 0);
    let unsold = int(&recipe, "maxUses", 4) - uses;
    let demand = int(&recipe, "demand", 0) + uses - unsold;
    recipe.insert("demand".into(), Tag::Int(demand));
    recipe.insert("uses".into(), Tag::Int(0));
    Tag::Compound(recipe)
}

pub fn int(compound: &Compound, key: &str, default: i32) -> i32 {
    match field(compound, key) {
        Some(Tag::Int(value)) => *value,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seller(uses: i32, last: i64, today: i32) -> Compound {
        let recipe = Compound::from([
            ("uses".into(), Tag::Int(uses)),
            ("maxUses".into(), Tag::Int(12)),
        ]);
        let recipes = Tag::List(vec![Tag::Compound(recipe)]);
        let offers = Compound::from([("Recipes".into(), recipes)]);
        Compound::from([
            ("Offers".into(), Tag::Compound(offers)),
            ("LastRestock".into(), Tag::Long(last)),
            ("RestocksToday".into(), Tag::Int(today)),
        ])
    }

    #[test]
    fn restocking_empties_uses_and_moves_demand() {
        let Stock::Refilled(changes) = stock(&seller(12, 0, 0), 100, PLAIN_PACE) else {
            panic!("not refilled");
        };
        assert_eq!(int(&changes, "RestocksToday", 0), 1);
        assert_eq!(field(&changes, "LastRestock"), Some(&Tag::Long(100)));
        let Some(Tag::Compound(offers)) = field(&changes, "Offers") else {
            panic!("no offers");
        };
        let Some(Tag::List(recipes)) = field(offers, "Recipes") else {
            panic!("no recipes");
        };
        let Tag::Compound(recipe) = &recipes[0] else {
            panic!("no recipe");
        };
        assert_eq!(int(recipe, "uses", 9), 0);
        assert_eq!(int(recipe, "demand", 0), 12);
    }

    #[test]
    fn restocks_twice_a_day() {
        let wait = |last, today, now| match stock(&seller(12, last, today), now, PLAIN_PACE) {
            Stock::Wait(ticks, _) => ticks,
            Stock::Refilled(_) => 0,
            Stock::Fine => panic!("sold out"),
        };
        assert_eq!(wait(1000, 1, 1100), 2301, "too soon after the first");
        assert_eq!(wait(1000, 1, 3401), 0);
        assert_eq!(wait(1000, 2, 9000), 4001, "both used");
        assert_eq!(wait(1000, 2, 13001), 0, "a new day");
        assert_eq!(wait(1_000_000, 2, 5), 0, "from another world");
    }

    #[test]
    fn a_partly_sold_offer_does_not_use_up_a_restock() {
        assert_eq!(stock(&seller(11, 0, 0), 100, PLAIN_PACE), Stock::Fine);
        assert_eq!(stock(&seller(0, 0, 0), 100, PLAIN_PACE), Stock::Fine);
    }

    #[test]
    fn a_faster_stall_restocks_sooner() {
        let at = |today, now| stock(&seller(12, 1000, today), now, 4 * PLAIN_PACE);
        assert_eq!(at(1, 1100), Stock::Wait(501, 601));
        assert_eq!(at(2, 1100), Stock::Wait(2901, 3001));
        assert!(matches!(at(2, 4001), Stock::Refilled(_)));
    }
}
