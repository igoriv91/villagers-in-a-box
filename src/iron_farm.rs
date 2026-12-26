//! The iron farm: an adult villager, scared by a zombie, who keeps calling an iron golem, which
//! leaves its iron.
//!
//! The zombie is caught with the block's item, comes with the block when it is placed, and goes
//! with the item again when it is broken.
//!
//! It holds what golems drop in five slots. Hoppers take it out through the bottom. Three more slots
//! are for upgrades.
use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    ClientHost, Host, ItemKey, ItemStack, LevelRef, MenuContainer, MenuPart, MenuSlotRulesEvent,
    ModContainer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ScreenTooltipEvent, ServerHost,
};

use crate::housing::{Home, hush, residents, zombie};
use crate::screen::{self, ROW};
use crate::slots::store;
use crate::upgrades::{Kind, PERIOD, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:iron_farm";
/// Ticks between two golems, about as long as three scared villagers take in the open. They try
/// every 100 ticks, but not for 599 ticks after they last noticed a golem, which they look for
/// every 200. A golem lives some 270 ticks in a lava farm: a fall, then 4 of its 100 health every
/// 10 ticks. That makes 700 to 900 ticks from one golem to the next.
const GOLEM: i64 = 800;
/// How many villagers it takes to call a golem. In the open it is three; here one stands for them,
/// so that it and the zombie have room to be seen.
pub const CALLERS: usize = 1;
/// The most iron one golem drops.
const MOST_IRON: u32 = 5;
/// How many times that iron with an efficiency upgrade.
const EFFICIENT: u32 = 2;

pub fn register(r: &mut dyn Registrar) {
    let kinds = &[Kind::Silence, Kind::Speed, Kind::Efficiency];
    let upgrades = Upgrades::register(r, MENU, ROW, kinds);
    let farm = IronFarm {
        upgrades,
        iron: r.item_key("minecraft:iron_ingot"),
        poppy: r.item_key("minecraft:poppy"),
    };
    let block = r.block_key(Home::IronFarm.block());
    let villager_box = r.item_key(crate::ITEM);
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    crate::captive::register(r, Home::IronFarm);
    let kind = r
        .block_entity_type("iron_farm")
        .blocks(&["iron_farm"])
        .build();
    r.block_entity_part(&kind, farm)
        .expect("the iron farm is this mod's block entity type");
    r.menu_part(MENU, TakeOnly { upgrades });
    let drops: Vec<usize> = (0..ROW).collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| if face == 0 { drops.clone() } else { Vec::new() });
    r.block_container(
        &block,
        ModContainer {
            slots: upgrades.slots(),
            faces,
            inputs: Vec::new(),
            outputs: drops,
            menu: Some(MENU.into()),
        },
    );
}

struct TakeOnly {
    upgrades: Upgrades,
}

#[mod_api::horizon_part]
impl MenuPart for TakeOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && !self.upgrades.rule(event) {
            event.may_place = false;
        }
    }
}

struct IronFarm {
    upgrades: Upgrades,
    iron: ItemKey,
    poppy: ItemKey,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for IronFarm {}

#[mod_api::horizon_part]
impl BlockEntityPart for IronFarm {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else {
            return;
        };
        let Some(now) = level.game_time(host).filter(|now| now % PERIOD == 0) else {
            return;
        };
        let upgrades = self.upgrades.installed(&event.entity.items);
        hush(host, level, event.pos, upgrades.silent);
        let pace = i64::from(upgrades.pace);
        let since = (now / PERIOD * pace).rem_euclid(GOLEM);
        let more = if upgrades.efficient { EFFICIENT } else { 1 };
        let callers = residents(host, level, event.pos).len();
        let scared = zombie(host, level, event.pos).is_some();
        let mut items = event.entity.items.clone();
        let mut dropped = false;
        if callers >= CALLERS && scared && since < pace {
            let (iron, poppies) = drops(dice(host, level, event.pos, now));
            dropped = self.put(host, &mut items, self.iron, iron * more);
            if dropped {
                self.put(host, &mut items, self.poppy, poppies);
            }
        }
        // Tried on a copy: whether the next golem's iron will fit.
        let room = self.put(host, &mut items.clone(), self.iron, MOST_IRON * more);
        let left = wait(GOLEM - since, upgrades.pace);
        let mut data = Status::of(callers, scared, room, left).data();
        data.push(screen::seconds(wait(GOLEM, upgrades.pace)));
        if dropped {
            event.entity.items = items;
        } else if event.entity.data == data {
            return;
        }
        event.entity.data = data;
        *event.reply = BlockEntityTickReply::Changed;
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen::layout(
            &[DROPS],
            self.upgrades.count(),
            screen::INVENTORY,
        ))
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [x, y] = event.origin;
        event.draw.item(self.iron, [x + 20.0, y + DROPS], 16.0);
        let status = Status::read(event.data);
        screen::message(host, event, STATUS, status, event.data.get(2).copied());
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        screen::time(host, event, STATUS, Status::read(event.data));
    }
}

/// Tops of the status line and of the row of slots.
const STATUS: f32 = 20.0;
const DROPS: f32 = 42.0;

impl IronFarm {
    /// Puts `count` of `item` in with the drops, all or nothing. Whether they fit.
    fn put(
        &self,
        host: &dyn ServerHost,
        items: &mut [Option<ItemStack>],
        item: ItemKey,
        count: u32,
    ) -> bool {
        // No stack holds zero items, and those always fit.
        ItemStack::new(item, count).is_none_or(|stack| store(host, &mut items[..ROW], &stack))
    }
}

/// The level's own dice, only looked at, and mixed so that blocks differ.
pub fn dice(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3], now: i64) -> u64 {
    let dice = level.random(host).map_or(0, |dice| dice.state());
    let [x, y, z] = pos.map(|at| u64::from(at as u32));
    let place = x ^ y.rotate_left(20) ^ z.rotate_left(40);
    mix(dice ^ mix(place ^ now as u64))
}

/// Spreads the bits of `value` (the finalizer of SplitMix64).
fn mix(value: u64) -> u64 {
    let value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

/// Iron and poppies of one golem, as the game's own loot table has them: 3 to 5 and 0 to 2.
fn drops(dice: u64) -> (u32, u32) {
    let iron = 3 + (dice % 3) as u32;
    let poppies = (dice / 3 % 3) as u32;
    (iron, poppies)
}

/// What the farm is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsVillager,
    NeedsZombie,
    Full,
    /// Ticks until the next golem.
    Waiting(i64),
}

impl Status {
    fn of(callers: usize, scared: bool, room: bool, left: i64) -> Self {
        if callers < CALLERS {
            Self::NeedsVillager
        } else if !scared {
            Self::NeedsZombie
        } else if !room {
            Self::Full
        } else {
            Self::Waiting(left)
        }
    }

    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsVillager => vec![1, 0],
            Self::Full => vec![2, 0],
            Self::NeedsZombie => vec![4, 0],
            Self::Waiting(ticks) => vec![3, ((ticks + 19) / 20) as i32],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_villager",
            2 => "iron_full",
            3 => "next_golem",
            4 => "needs_zombie",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_golem_drops_what_the_game_says() {
        let mut seen = std::collections::BTreeSet::new();
        for golem in 0..1000 {
            let (iron, poppies) = drops(mix(golem));
            assert!((3..=MOST_IRON).contains(&iron) && poppies <= 2);
            seen.insert((iron, poppies));
        }
        assert_eq!(seen.len(), 9, "every combination comes up");
    }

    #[test]
    fn the_status_counts_down_to_the_next_golem() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(
            read(Status::of(0, true, true, 0)),
            Some(("needs_villager", 0))
        );
        assert_eq!(read(Status::of(1, true, false, 0)), Some(("iron_full", 0)));
        assert_eq!(
            read(Status::of(1, false, true, 0)),
            Some(("needs_zombie", 0))
        );
        assert_eq!(
            read(Status::of(1, true, true, 800)),
            Some(("next_golem", 40))
        );
        assert_eq!(read(Status::of(1, true, true, 20)), Some(("next_golem", 1)));
        assert_eq!(Status::read(&[]), None);
    }
}
