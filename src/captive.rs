//! The zombie or sheep kept in some of the mod's blocks.
//!
//! It is caught with the block's item, comes with the block when it is placed, and goes with the
//! item again when it is broken.
use std::sync::{Mutex, PoisonError};

use mod_api::{
    BlockDropsEvent, BlockPart, EntityRef, Hand, ItemKey, ItemStack, LevelRef, PlayerRef,
    Registrar, ServerHost, SetPlacedByEvent,
};

use crate::guest::Guest;
use crate::housing::{Home, captive};
use crate::nbt::Compound;
use crate::rules;

pub fn register(r: &mut dyn Registrar, home: Home) {
    let item = r.item_key(home.block());
    ITEMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(item);
    let block = r.block_key(home.block());
    r.block_part(block, WithCaptive);
}

/// Whether `stack` is a block that keeps a `guest`.
pub fn takes(host: &dyn ServerHost, stack: &ItemStack, guest: Guest) -> bool {
    let id = stack.item().id(host);
    Home::ALL
        .iter()
        .any(|home| home.captive() == Some(guest) && home.block() == id)
}

fn carried(stack: &ItemStack) -> Option<Compound> {
    stack
        .components()
        .and_then(|components| rules::stored(components.as_nbt()))
}

/// The item `block` with a `guest` in it.
fn with_captive(
    host: &dyn ServerHost,
    block: &str,
    guest: Guest,
    data: Compound,
) -> Result<ItemStack, &'static str> {
    let line = match guest {
        Guest::Sheep => "with_sheep",
        _ => "with_zombie",
    };
    crate::carrying(host, block, &rules::captive_components(line, data))
}

/// Catches `mob` in one of the blocks `player` holds. On an error it is still in the world.
pub fn catch(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    mob: EntityRef,
) -> Result<(), &'static str> {
    let is_sheep = Guest::of(host, mob) == Some(Guest::Sheep);
    if carried(held).is_some() {
        return Err(if is_sheep { "has_sheep" } else { "has_zombie" });
    }
    // Lambs have no wool to shear.
    if is_sheep && mob.nbt(host).is_none_or(|data| rules::is_baby(&data)) {
        return Err("adult_sheep_only");
    }
    let slot = crate::held_slot(host, player, Hand::Main).ok_or("failed")?;
    let taken = crate::take(host, mob)?;
    let block = held.item().id(host);
    let result = with_captive(host, &block, taken.guest, taken.data.clone()).and_then(|farm| {
        let rest = held.clone().shrink(1);
        // The only one held changes in the hand; one of many goes to the inventory.
        let (in_hand, given) = match rest {
            None => (farm, None),
            Some(rest) => (rest, Some(farm)),
        };
        player
            .set_inventory_slot(host, slot, Some(in_hand))
            .map_err(|_| "failed")?;
        if let Some(farm) = given
            && player.give_stack(host, farm).is_err()
        {
            let _ = player.set_inventory_slot(host, slot, Some(held.clone()));
            return Err("failed");
        }
        Ok(())
    });
    if result.is_err() {
        taken.put_back(host);
        return result;
    }
    crate::play(host, taken.level, "minecraft:item.bundle.insert", taken.pos);
    Ok(())
}

/// Drops a broken block with its captive in it, if it has one.
pub fn drop_with_captive(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Result<(), &'static str> {
    note_dropped(None);
    let Some(home) = Home::at(host, level, pos) else {
        return Ok(());
    };
    let Some(mob) = home
        .captive()
        .and_then(|guest| captive(host, level, pos, guest))
    else {
        return Ok(());
    };
    let taken = crate::take(host, mob)?;
    let dropped = with_captive(host, home.block(), taken.guest, taken.data.clone())
        .is_ok_and(|farm| matches!(level.pop_resource(host, pos, farm), Ok(Some(_))));
    if !dropped {
        taken.put_back(host);
        return Err("failed");
    }
    note_dropped(Some(pos));
    Ok(())
}

/// Takes the plain block out of the drops when one with a captive has dropped.
pub fn block_drops(event: &mut BlockDropsEvent<'_>) {
    // Explosions and the like have no breaker, and don't ask `drop_with_captive`.
    if event.breaker.is_some() && has_dropped([event.pos.x, event.pos.y, event.pos.z]) {
        event
            .drops
            .retain(|drop| !is_keeper(drop.stack.item()) || carried(&drop.stack).is_some());
    }
}

/// Where the block being broken stands, once its item has dropped with the captive. The block entity
/// can't tell: the game copies its data for the drops before the block's parts hear of the break.
static DROPPED: Mutex<Option<[i32; 3]>> = Mutex::new(None);

fn note_dropped(pos: Option<[i32; 3]>) {
    *DROPPED.lock().unwrap_or_else(PoisonError::into_inner) = pos;
}

/// Whether the block at `pos` has dropped already. Asked once a break.
fn has_dropped(pos: [i32; 3]) -> bool {
    let dropped = DROPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    dropped == Some(pos)
}

/// The items of these blocks. A listener to drops has no `Host` to look one up with.
static ITEMS: Mutex<Vec<ItemKey>> = Mutex::new(Vec::new());

fn is_keeper(item: ItemKey) -> bool {
    ITEMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&item)
}

/// A block placed with a captive in its item has it inside.
struct WithCaptive;

#[mod_api::horizon_part]
impl BlockPart for WithCaptive {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let guest = Home::at(host, event.level, event.pos).and_then(Home::captive);
        if let (Some(guest), Some(data)) = (guest, event.stack.and_then(carried)) {
            let _ = crate::housing::move_captive_in(host, event.level, event.pos, guest, data);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_farm_is_forgotten_after_one_break() {
        let farm = [1, 64, -3];
        note_dropped(Some(farm));
        assert!(!has_dropped([1, 64, -2]), "another block");
        assert!(!has_dropped(farm), "forgotten with the first break");
        note_dropped(Some(farm));
        assert!(has_dropped(farm));
        assert!(!has_dropped(farm));
        // A creative break has no drops to forget it. The next break does.
        note_dropped(Some(farm));
        note_dropped(None);
        assert!(!has_dropped(farm));
    }
}
