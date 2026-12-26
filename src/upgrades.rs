//! Upgrades: items that change how a block works, each in a slot of its own at the end of the
//! block's slots. Hoppers neither bring nor take them. A click on the block with one puts it in.
use std::sync::{Mutex, PoisonError};

use mod_api::{
    BlockEntityRef, ClientHost, Hand, HostTransaction, ItemKey, ItemStack, LevelRef,
    MenuSlotRulesEvent, PlayerRef, Registrar, ScreenExtras, ScreenTooltipEvent, ServerHost,
};

use crate::housing::Home;

/// Ticks between two looks of a block at what it does.
pub const PERIOD: i64 = 20;
/// The ticks of work a look does without an upgrade: as many as have passed.
pub const PLAIN_PACE: i32 = PERIOD as i32;
/// The speed upgrades, with the ticks of work a look does: 1.5, 2, 3 and 4 times as many.
const SPEEDS: [(&str, i32); 4] = [
    ("villagers_in_a_box:iron_speed_upgrade", 30),
    ("villagers_in_a_box:gold_speed_upgrade", 40),
    ("villagers_in_a_box:diamond_speed_upgrade", 60),
    ("villagers_in_a_box:netherite_speed_upgrade", 80),
];
const SILENCE: &str = "villagers_in_a_box:silence_upgrade";
const EFFICIENCY: &str = "villagers_in_a_box:efficiency_upgrade";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The mobs in the block make no sound.
    Silence,
    /// Everything takes less time.
    Speed,
    /// Every golem, harvest, shearing and catch gives twice as much, and bread takes less wheat.
    Efficiency,
}

impl Kind {
    /// The name of its slot, in the empty slot's picture and tooltip.
    fn slot(self) -> &'static str {
        match self {
            Self::Silence => "silence",
            Self::Speed => "speed",
            Self::Efficiency => "efficiency",
        }
    }
}

/// The upgrade slots of a block.
#[derive(Clone, Copy)]
pub struct Upgrades {
    /// The first of them, after the block's other slots.
    first: usize,
    kinds: &'static [Kind],
    silence: ItemKey,
    speeds: [(ItemKey, i32); 4],
    efficiency: ItemKey,
}

/// What the upgrades in a block do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Installed {
    pub silent: bool,
    /// The ticks of work in one look.
    pub pace: i32,
    pub efficient: bool,
}

impl Upgrades {
    /// Slots for `kinds`, after the block's `first` own ones, on the screens of `menu`, which has
    /// the same name as its block.
    pub fn register(
        r: &mut dyn Registrar,
        menu: &str,
        first: usize,
        kinds: &'static [Kind],
    ) -> Self {
        Self::register_with(r, menu, first, kinds, &[])
    }

    /// The same, with more slots after them, for what the pictures `last` show.
    pub fn register_with(
        r: &mut dyn Registrar,
        menu: &str,
        first: usize,
        kinds: &'static [Kind],
        last: &[&str],
    ) -> Self {
        let icons = kinds
            .iter()
            .enumerate()
            .fold(ScreenExtras::new(), |icons, (nth, kind)| {
                let icon = format!("villagers_in_a_box:container/slot/{}", kind.slot());
                icons.slot_icon(first + nth, icon)
            });
        let icons = last.iter().enumerate().fold(icons, |icons, (nth, last)| {
            let icon = format!("villagers_in_a_box:container/slot/{last}");
            icons.slot_icon(first + kinds.len() + nth, icon)
        });
        r.menu_screen_extras(menu, icons);
        let upgrades = Self {
            first,
            kinds,
            silence: r.item_key(SILENCE),
            speeds: SPEEDS.map(|(id, pace)| (r.item_key(id), pace)),
            efficiency: r.item_key(EFFICIENCY),
        };
        let block = menu.to_owned();
        TAKERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((block, upgrades));
        upgrades
    }

    /// The slot that takes `item`, if the block has one for it.
    fn slot_for(&self, item: ItemKey) -> Option<u32> {
        let nth = self.kinds.iter().position(|&kind| self.is(kind, item))?;
        u32::try_from(self.first + nth).ok()
    }

    /// How many of the block's slots are for upgrades.
    pub fn count(&self) -> usize {
        self.kinds.len()
    }

    /// How many slots the block has up to the last of these.
    pub fn slots(&self) -> usize {
        self.first + self.kinds.len()
    }

    fn is(&self, kind: Kind, item: ItemKey) -> bool {
        match kind {
            Kind::Silence => item == self.silence,
            Kind::Speed => self.speeds.iter().any(|&(speed, _)| speed == item),
            Kind::Efficiency => item == self.efficiency,
        }
    }

    /// Answers for an upgrade slot: one upgrade of its kind. False for the block's other slots.
    pub fn rule(&self, event: &mut MenuSlotRulesEvent<'_>) -> bool {
        let Some(nth) = event.slot.checked_sub(self.first) else {
            return false;
        };
        event.may_place &= self
            .kinds
            .get(nth)
            .is_some_and(|&kind| self.is(kind, event.stack.item()));
        event.max_stack = 1;
        true
    }

    pub fn installed(&self, items: &[Option<ItemStack>]) -> Installed {
        let mut installed = Installed {
            silent: false,
            pace: PLAIN_PACE,
            efficient: false,
        };
        let slots = items.iter().skip(self.first);
        for (&kind, slot) in self.kinds.iter().zip(slots) {
            let Some(item) = slot.as_ref().map(ItemStack::item) else {
                continue;
            };
            match kind {
                Kind::Silence => installed.silent = item == self.silence,
                Kind::Efficiency => installed.efficient = item == self.efficiency,
                Kind::Speed => {
                    let speed = self.speeds.iter().find(|&&(speed, _)| speed == item);
                    installed.pace = speed.map_or(PLAIN_PACE, |&(_, pace)| pace);
                }
            }
        }
        installed
    }

    /// Says what goes in the empty upgrade slot under the mouse.
    pub fn tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        let [x, y] = event.at;
        for (nth, kind) in self.kinds.iter().enumerate() {
            let [left, top] = crate::screen::upgrade(nth);
            if (left..left + 16.0).contains(&x) && (top..top + 16.0).contains(&y) {
                let key = format!("container.villagers_in_a_box.{}_slot", kind.slot());
                event.lines.extend(host.translate(&key));
            }
        }
    }
}

/// The blocks with upgrade slots, by name.
static TAKERS: Mutex<Vec<(String, Upgrades)>> = Mutex::new(Vec::new());

/// Puts the upgrade `player` clicked with in the block at `pos`, and gives back the one it takes the
/// place of. None, with nothing changed, when it isn't one the block takes or has already.
pub fn install(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    let block = level.block(host, pos)?.id(host);
    let slot = TAKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(taker, _)| *taker == block)
        .and_then(|(_, upgrades)| upgrades.slot_for(held.item()))?;
    let entity = host.block_entity(level, pos)?;
    let old = entity.item_slot(host, slot).ok()?;
    if !crate::may_act(host, player) || old.as_ref().is_some_and(|old| old.item() == held.item()) {
        return None;
    }
    let done = swap(host, player, held, entity, slot, old);
    if done.is_ok() {
        let _ = entity.set_changed(host);
        let middle = pos.map(|at| f64::from(at) + 0.5);
        crate::play(host, level, "minecraft:block.smithing_table.use", middle);
    }
    Some(done)
}

/// The slot of the block that takes this tool, and the sound of putting it in.
fn tool_slot(home: Home, tool: &str) -> Option<(usize, &'static str)> {
    let any = "minecraft:item.armor.equip_generic";
    match home {
        Home::Ranch if tool == crate::ranch::SHEARS_ID => {
            Some((0, "minecraft:item.armor.equip_iron"))
        }
        Home::Fishery if tool == crate::fishery::ROD_ID => Some((0, any)),
        Home::CropFarm if crate::crop_farm::is_hoe(tool) => Some((crate::crop_farm::HOE, any)),
        _ => None,
    }
}

/// Puts the tool `player` clicked with in the block at `pos`. None when the click is for something
/// else, or there is one in it already.
pub fn give_tool(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    let home = Home::at(host, level, pos)?;
    let (slot, sound) = tool_slot(home, &held.item().id(host))?;
    let slot = u32::try_from(slot).ok()?;
    if !crate::may_act(host, player) {
        return None;
    }
    let entity = host.block_entity(level, pos)?;
    if entity.item_slot(host, slot).ok()?.is_some() {
        return None;
    }
    let done = swap(host, player, held, entity, slot, None);
    if done.is_ok() {
        let _ = entity.set_changed(host);
        let middle = pos.map(|at| f64::from(at) + 0.5);
        crate::play(host, level, sound, middle);
    }
    Some(done)
}

/// Puts one of `held` in `slot`, and gives `player` the `old` item there: all of it, or nothing.
pub fn swap(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    entity: BlockEntityRef,
    slot: u32,
    old: Option<ItemStack>,
) -> Result<(), &'static str> {
    let hand = crate::held_slot(host, player, Hand::Main).ok_or("failed")?;
    let mut one = held.clone();
    one.set_count(1).map_err(|_| "failed")?;
    // As with any item, a creative player keeps it.
    let rest = if player.has_infinite_materials(host) == Some(true) {
        Some(held.clone())
    } else {
        held.clone().shrink(1)
    };
    // The old one goes to the hand if that is empty now, or else to the inventory.
    let (in_hand, given) = match rest {
        None => (old, None),
        rest => (rest, old),
    };
    host.transaction(|host, tx| {
        if entity.set_item_slot(host, tx, slot, Some(one)) != Ok(true) {
            return Err("failed");
        }
        player
            .set_inventory_slot(host, hand, in_hand)
            .map_err(|_| "failed")?;
        match given {
            Some(old) => player.give_stack(host, old).map_err(|_| "failed"),
            None => Ok(()),
        }
    })
}

/// The ticks that `work` ticks of work take.
pub fn wait(work: i64, pace: i32) -> i64 {
    let pace = i64::from(pace);
    (work * PERIOD + pace - 1) / pace
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faster_work_takes_less_time() {
        assert_eq!(wait(800, PLAIN_PACE), 800);
        let waits = SPEEDS.map(|(_, pace)| wait(800, pace));
        assert_eq!(waits, [534, 400, 267, 200]);
        assert_eq!(wait(0, 30), 0);
        assert_eq!(wait(1, 80), 1);
    }
}
