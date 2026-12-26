//! Pay: who works in some of the mod's blocks does it for an emerald, which pays for 20 minutes.
//!
//! The time is counted in the block's own ticks: a speed upgrade, a bed or `/time` changes nothing
//! about it. Once paid it runs out with or without work to do, but nobody is paid before there is
//! some. The emeralds lie in a slot of their own, after the upgrades, where hoppers bring them too.
use std::sync::{Mutex, PoisonError};

use mod_api::{
    CanPlaceItemEvent, ClientHost, EntityRef, Hand, HostTransaction, ItemKey, ItemStack, LevelRef,
    MenuContainer, MenuSlotRulesEvent, PlayerRef, Registrar, Screen, ScreenDrawEvent,
    ScreenTooltipEvent, ServerHost,
};

use crate::healer::HAPPY;
use crate::nbt::Compound;
use crate::screen;
use crate::stock::int;
use crate::upgrades::{Kind, PERIOD, Upgrades};

const EMERALD: &str = "minecraft:emerald";
/// Ticks of work for an emerald: a day of the game, 20 minutes.
const SHIFT: i32 = 24_000;
/// Saved: the ticks still paid for.
pub const PAID: &str = "Paid";
/// The data slot with the seconds still paid for, after the status and the whole wait.
const DATA: usize = 3;

/// The slot for emeralds of a block.
#[derive(Clone, Copy)]
pub struct Pay {
    slot: usize,
    emerald: ItemKey,
}

/// The blocks with one, by name.
static PAYERS: Mutex<Vec<(String, Pay)>> = Mutex::new(Vec::new());

/// Slots for `kinds` of upgrades, as `Upgrades::register` has them, and the one for emeralds.
pub fn register(
    r: &mut dyn Registrar,
    menu: &str,
    first: usize,
    kinds: &'static [Kind],
) -> (Upgrades, Pay) {
    register_with(r, menu, first, kinds, &["pay"])
}

/// The same, with the pictures of the pay's slot and of those after it.
pub fn register_with(
    r: &mut dyn Registrar,
    menu: &str,
    first: usize,
    kinds: &'static [Kind],
    pictures: &[&str],
) -> (Upgrades, Pay) {
    let upgrades = Upgrades::register_with(r, menu, first, kinds, pictures);
    let pay = Pay {
        slot: upgrades.slots(),
        emerald: r.item_key(EMERALD),
    };
    PAYERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((menu.to_owned(), pay));
    (upgrades, pay)
}

impl Pay {
    pub fn slot(&self) -> usize {
        self.slot
    }

    /// How many slots the block has.
    pub fn slots(&self) -> usize {
        self.slot + 1
    }

    /// Answers for the emeralds' slot. False for the block's other slots.
    pub fn rule(&self, event: &mut MenuSlotRulesEvent<'_>) -> bool {
        if event.container != MenuContainer::Main || event.slot != self.slot {
            return false;
        }
        event.may_place &= event.stack.item() == self.emerald;
        true
    }

    /// Whether a hopper may put this in the emeralds' slot.
    pub fn takes(&self, event: &CanPlaceItemEvent<'_>) -> bool {
        event.slot as usize == self.slot && event.stack.item() == self.emerald
    }

    /// Whether `worker` works in this look, paid before, or now with an emerald of the block's.
    /// `paid` is the ticks paid for.
    pub fn works(
        &self,
        host: &mut dyn ServerHost,
        level: LevelRef,
        worker: EntityRef,
        items: &mut [Option<ItemStack>],
        paid: &mut i32,
        silent: bool,
    ) -> bool {
        if *paid > 0 {
            return true;
        }
        let Some(slot) = items.get_mut(self.slot) else {
            return false;
        };
        let Some(stack) = slot.take_if(|stack| stack.item() == self.emerald) else {
            return false;
        };
        *slot = stack.shrink(1);
        *paid = SHIFT;
        worker.broadcast_event(host, HAPPY);
        if let Some(at) = worker.position(host).filter(|_| !silent) {
            crate::play(host, level, "minecraft:entity.villager.yes", at);
        }
        true
    }

    /// Adds the slot to the screen, in the place of the last one.
    pub fn place(&self, screen: &mut Screen) {
        screen.slots.push(Some(AT));
    }

    /// Draws how much of the paid time is left, over the slot.
    pub fn draw(&self, event: &mut ScreenDrawEvent<'_>) {
        let left = event.data.get(DATA).copied().unwrap_or(0);
        if left <= 0 {
            return;
        }
        let [x, y] = event.origin;
        let [left_edge, top] = [x + AT[0], y + AT[1] - GAUGE];
        let part = left as f32 / screen::seconds(i64::from(SHIFT)) as f32;
        let wide = (16.0 * part).clamp(1.0, 16.0).round();
        event.draw.fill([left_edge, top, 16.0, 2.0], 0xFF37_3737);
        event.draw.fill([left_edge, top, wide, 2.0], 0xFF17_DD62);
    }

    /// Says what the slot is for, and how long the pay lasts.
    pub fn tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        let [x, y] = event.at;
        let [left, top] = AT;
        if !(left..left + 16.0).contains(&x) || !(top - GAUGE..top + 16.0).contains(&y) {
            return;
        }
        let paid = event.data.get(DATA).copied().unwrap_or(0);
        let lines = [("pay_slot", 0), ("paid_for", paid)];
        let count = if paid > 0 { 2 } else { 1 };
        for status in lines.into_iter().take(count) {
            let line = screen::line(host, status).map(|(line, _)| line);
            event.lines.extend(line);
        }
    }
}

/// The corner of the slot, between the upper row and the upgrades, and how far over it the gauge is.
const AT: [f32; 2] = [152.0, screen::ROWS[0]];
const GAUGE: f32 = 4.0;

/// The ticks still paid for, as saved.
pub fn paid(nbt: &Compound) -> i32 {
    int(nbt, PAID, 0)
}

/// What a look leaves of the paid ticks.
pub fn spent(paid: i32) -> i32 {
    (paid - PERIOD as i32).max(0)
}

/// Puts one of the emeralds `player` clicked with in the block at `pos`. None when the click is for
/// something else, or the slot is full.
pub fn give(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    let block = level.block(host, pos)?.id(host);
    let pay = PAYERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(payer, _)| *payer == block)
        .map(|&(_, pay)| pay)?;
    if held.item() != pay.emerald || !crate::may_act(host, player) {
        return None;
    }
    let entity = host.block_entity(level, pos)?;
    let slot = u32::try_from(pay.slot).ok()?;
    let there = entity.item_slot(host, slot).ok()?;
    let count = there.map_or(0, |there| there.count());
    if count >= host.max_stack_size(pay.emerald)? {
        return None;
    }
    let more = ItemStack::new(pay.emerald, count + 1)?;
    let hand = crate::held_slot(host, player, Hand::Main)?;
    // As with any item, a creative player keeps it.
    let rest = if player.has_infinite_materials(host) == Some(true) {
        Some(held.clone())
    } else {
        held.clone().shrink(1)
    };
    let done = host.transaction(|host, tx| {
        if entity.set_item_slot(host, tx, slot, Some(more)) != Ok(true) {
            return Err("failed");
        }
        player
            .set_inventory_slot(host, hand, rest)
            .map_err(|_| "failed")
    });
    if done.is_ok() {
        let _ = entity.set_changed(host);
        let middle = pos.map(|at| f64::from(at) + 0.5);
        crate::play(host, level, "minecraft:entity.villager.trade", middle);
    }
    Some(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_emerald_pays_for_twenty_minutes_at_any_speed() {
        let mut paid = SHIFT;
        let mut looks = 0;
        while paid > 0 {
            paid = spent(paid);
            looks += 1;
        }
        assert_eq!(i64::from(looks) * PERIOD, 20 * 60 * 20);
        assert_eq!(spent(0), 0);
    }

    #[test]
    fn the_menus_have_room_for_the_pay() {
        // The block's own slots, the hoe's among them, three upgrades and the pay.
        for (menu, own) in [
            (
                include_str!("../data/villagers_in_a_box/horizon/menu/crop_farm.json"),
                7,
            ),
            (
                include_str!("../data/villagers_in_a_box/horizon/menu/ranch.json"),
                6,
            ),
            (
                include_str!("../data/villagers_in_a_box/horizon/menu/fishery.json"),
                6,
            ),
            (
                include_str!("../data/villagers_in_a_box/horizon/menu/bakery.json"),
                10,
            ),
        ] {
            let menu: String = menu.split_whitespace().collect();
            assert!(
                menu.contains(&format!("\"slots\":{},", own + 3 + 1)),
                "{menu}"
            );
            assert!(menu.contains(&format!("\"data_slots\":{}", DATA + 1)));
        }
    }
}
