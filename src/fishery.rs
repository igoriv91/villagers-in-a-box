//! The fishery: a fisherman who fishes with a rod, as a player does in a small pond.
//!
//! The first slot holds the rod, which wears out as in a player's hand; hoppers bring new ones through
//! the top and the sides. Five more hold the catch, and hoppers take it out through the bottom.
use mod_api::{
    BlockEntityPart, BlockEntitySubmitEvent, BlockEntityTickEvent, BlockEntityTickReply,
    BlockEntityTicksEvent, BlockEntityUpdateTagEvent, BlockKey, BlockPart, CanPlaceItemEvent,
    ClientHost, Host, ItemKey, ItemStack, LevelRef, MenuContainer, MenuPart, MenuSlotRulesEvent,
    ModContainer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ScreenTooltipEvent, ServerHost,
};

use crate::housing::{self, Home, hush, residents};
use crate::nbt::{Compound, Tag, field};
use crate::pay::{self, PAID, Pay};
use crate::screen::{self, ROW};
use crate::slots::store;
use crate::stock::int;
use crate::upgrades::{Kind, PERIOD, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:fishery";
const ROD: usize = 0;
const CATCH: std::ops::Range<usize> = 1..1 + ROW;
pub const ROD_ID: &str = "minecraft:fishing_rod";
/// Ticks from one catch to the next, by the level of Lure on the rod. The game waits 100 to 600
/// ticks for a fish, 100 less a level, and draws again while that leaves none; then the fish takes 20
/// to 80 to bite. These are the means.
const BITES: [i32; 4] = [400, 300, 250, 200];
/// How likely fish and junk are, and how much less with each level of Luck of the Sea, as the game's
/// table has them. The third kind, treasure, only comes from open water, which a block is not.
const FISH: (&str, u64, u64) = ("minecraft:gameplay/fishing/fish", 85, 1);
const JUNK: (&str, u64, u64) = ("minecraft:gameplay/fishing/junk", 10, 2);
/// How many catches at once with an efficiency upgrade.
const EFFICIENT: u64 = 2;

/// Saved: the ticks the line has been in the water.
const WAITED: &str = "Waited";
/// Saved and sent to the players' games, to draw the barrel: whether it is open, and which way the
/// fisherman looks, in degrees.
const OPEN: &str = "Open";
const FACING: &str = "Facing";

pub fn register(r: &mut dyn Registrar) {
    let kinds = &[Kind::Silence, Kind::Speed, Kind::Efficiency];
    let (upgrades, pay) = pay::register(r, MENU, CATCH.end, kinds);
    let rod = r.item_key(ROD_ID);
    let fishery = Fishery {
        upgrades,
        pay,
        rod,
        cod: r.item_key("minecraft:cod"),
        barrel: r.block_key("minecraft:barrel"),
        planks: r.block_key("minecraft:oak_planks"),
    };
    let block = r.block_key(Home::Fishery.block());
    let villager_box = r.item_key(crate::ITEM);
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    r.block_part(block, crate::workplace::FacesPlacer);
    let kind = r.block_entity_type("fishery").blocks(&["fishery"]).build();
    r.block_entity_part(&kind, fishery)
        .expect("the fishery is this mod's block entity type");
    r.menu_part(MENU, RodOnly { upgrades, pay, rod });
    let catch: Vec<usize> = CATCH.collect();
    let inputs = vec![ROD, pay.slot()];
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| if face == 0 { &catch } else { &inputs }.clone());
    r.block_container(
        &block,
        ModContainer {
            slots: pay.slots(),
            faces,
            inputs,
            outputs: catch,
            menu: Some(MENU.into()),
        },
    );
}

struct RodOnly {
    upgrades: Upgrades,
    pay: Pay,
    rod: ItemKey,
}

#[mod_api::horizon_part]
impl MenuPart for RodOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main
            || self.pay.rule(event)
            || self.upgrades.rule(event)
        {
            return;
        }
        if event.slot == ROD {
            event.may_place &= event.stack.item() == self.rod;
            event.max_stack = 1;
        } else {
            event.may_place = false;
        }
    }
}

struct Fishery {
    upgrades: Upgrades,
    pay: Pay,
    rod: ItemKey,
    /// Only for the picture beside its row.
    cod: ItemKey,
    barrel: BlockKey,
    planks: BlockKey,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for Fishery {}

#[mod_api::horizon_part]
impl BlockEntityPart for Fishery {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        let is_rod = event.slot as usize == ROD && event.stack.item() == self.rod;
        Some(is_rod || self.pay.takes(event))
    }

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
        let silent = upgrades.silent;
        hush(host, level, event.pos, silent);
        let fisherman = residents(host, level, event.pos).first().copied();
        let old = &event.entity.nbt;
        let mut items = event.entity.items.clone();
        let mut waited = int(old, WAITED, 0);
        let mut paid = pay::paid(old);
        let bite = items[ROD].as_ref().map_or(BITES[0], bite);
        let status = match fisherman {
            None => Status::NeedsFisherman,
            Some(_) if items[ROD].is_none() => Status::NeedsRod,
            Some(fisherman) => {
                // A catch without room is made, and needs no more pay.
                let works = waited >= bite
                    || self
                        .pay
                        .works(host, level, fisherman, &mut items, &mut paid, silent);
                if works {
                    waited = (waited + upgrades.pace).min(bite + upgrades.pace);
                }
                let more = if upgrades.efficient { EFFICIENT } else { 1 };
                let dice = crate::iron_farm::dice(host, level, event.pos, now);
                if waited >= bite && catch(host, level, event.pos, &mut items, dice, more) {
                    waited -= bite;
                    if !silent {
                        let middle = event.pos.map(|at| f64::from(at) + 0.5);
                        let splash = "minecraft:entity.fishing_bobber.splash";
                        crate::play(host, level, splash, middle);
                        if items[ROD].is_none() {
                            crate::play(host, level, "minecraft:entity.item.break", middle);
                        }
                    }
                }
                if waited >= bite {
                    waited = bite;
                    Status::Full
                } else if items[ROD].is_none() {
                    Status::NeedsRod
                } else if !works {
                    Status::NeedsPay
                } else {
                    Status::Fishing(wait(i64::from(bite - waited), upgrades.pace))
                }
            }
        };
        let yaw = fisherman
            .and_then(|fisherman| fisherman.rotation(host))
            .map_or(int(old, FACING, 180), |[yaw, _]| yaw.round() as i32);
        let open = i32::from(matches!(status, Status::Fishing(_)));
        let mut nbt = old.clone();
        for (key, value) in [
            (WAITED, waited),
            (PAID, pay::spent(paid)),
            (OPEN, open),
            (FACING, yaw),
        ] {
            nbt.insert(key.into(), Tag::Int(value));
        }
        let mut data = status.data();
        data.push(screen::seconds(wait(i64::from(bite), upgrades.pace)));
        data.push(screen::seconds(i64::from(paid)));
        if event.entity.data == data && nbt == *old {
            return;
        }
        let looks_same = [OPEN, FACING]
            .iter()
            .all(|key| field(old, key) == field(&nbt, key));
        event.entity.nbt = nbt;
        event.entity.items = items;
        event.entity.data = data;
        *event.reply = BlockEntityTickReply::Changed;
        if !looks_same {
            host.block_entity_sync(event.pos);
        }
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        let sent = [OPEN, FACING]
            .into_iter()
            .filter_map(|key| Some((key.into(), field(&event.entity.nbt, key)?.clone())));
        Some(sent.collect())
    }

    fn block_entity_submit(&self, _: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let nbt = &event.entity.nbt;
        let yaw = int(nbt, FACING, 180) as f32;
        let open = if int(nbt, OPEN, 0) != 0 {
            "true"
        } else {
            "false"
        };
        let properties = [("facing", "up"), ("open", open)];
        crate::workplace::draw_counter(event, yaw, self.barrel, &properties);
        self.draw_dock(event, yaw);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        let mut screen =
            screen::layout(&[screen::ROWS[1]], self.upgrades.count(), screen::INVENTORY);
        screen.slots.insert(ROD, Some(ROD_AT));
        self.pay.place(&mut screen);
        Some(screen)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let status = Status::read(event.data);
        screen::draw(host, event, [self.rod, self.cod], status);
        self.pay.draw(event);
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        self.pay.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
    }
}

/// The dock covers the half of the pond the fisherman stands on: two squares of planks this wide,
/// side by side, so little over the water that the feet show.
const PLANKS: f32 = 6.0 / 16.0;
const DOCK_HIGH: f32 = 0.1 / 16.0;

impl Fishery {
    fn draw_dock(&self, event: &mut BlockEntitySubmitEvent<'_>, yaw: f32) {
        event.draw.push();
        event.draw.translate([0.5, housing::FLOOR as f32, 0.5]);
        // Turned so that the fisherman looks north, which is yaw 180, with the dock south.
        event
            .draw
            .rotate_about([0.0, 1.0, 0.0], 180.0 - yaw, [0.0; 3]);
        for left in [-PLANKS, 0.0] {
            event.draw.push();
            event.draw.translate([left, 0.0, 0.0]);
            event.draw.scale([PLANKS, DOCK_HIGH, PLANKS]);
            event.draw.block(self.planks, &[]);
            event.draw.pop();
        }
        event.draw.pop();
    }
}

/// The corner of the rod's slot: the first of its row.
const ROD_AT: [f32; 2] = [44.0, screen::ROWS[0]];

/// The ticks a catch takes with this rod.
fn bite(rod: &ItemStack) -> i32 {
    let lure = crate::rules::level_of(rod, "minecraft:lure") as usize;
    BITES[lure.min(BITES.len() - 1)]
}

/// Which of the game's tables a catch comes from, with this much luck.
fn table(dice: u64, luck: u64) -> &'static str {
    let [fish, junk] = [FISH, JUNK].map(|(_, weight, less)| weight.saturating_sub(luck * less));
    if fish + junk == 0 || dice % (fish + junk) < fish {
        FISH.0
    } else {
        JUNK.0
    }
}

/// Puts what the game gives for `more` catches in the slots, and wears the rod by one. False, and
/// nothing changes, if it does not fit.
fn catch(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    items: &mut [Option<ItemStack>],
    dice: u64,
    more: u64,
) -> bool {
    let Some(rod) = items[ROD].clone() else {
        return false;
    };
    let luck = u64::from(crate::rules::level_of(&rod, "minecraft:luck_of_the_sea"));
    let middle = pos.map(|at| f64::from(at) + 0.5);
    let mut with_catch = items.to_vec();
    for nth in 0..more {
        let table = table(dice >> (16 * nth), luck);
        let Ok(Some(caught)) = level.roll_loot(host, table, middle, Some(&rod), None) else {
            return false;
        };
        if !caught
            .iter()
            .all(|stack| store(host, &mut with_catch[CATCH], stack))
        {
            return false;
        }
    }
    let Ok(worn) = rod.hurt_and_break(host, level, 1, None) else {
        return false;
    };
    with_catch[ROD] = worn;
    items.clone_from_slice(&with_catch);
    true
}

/// What the fishery is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsFisherman,
    NeedsRod,
    NeedsPay,
    Full,
    /// Ticks until the next catch.
    Fishing(i64),
}

impl Status {
    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsFisherman => vec![1, 0],
            Self::NeedsRod => vec![2, 0],
            Self::NeedsPay => vec![3, 0],
            Self::Full => vec![4, 0],
            Self::Fishing(ticks) => vec![5, screen::seconds(ticks)],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_fisherman",
            2 => "needs_rod",
            3 => "needs_pay",
            4 => "catch_full",
            5 => "next_catch",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fish_bite_as_often_as_in_the_game() {
        for (lure, bite) in BITES.into_iter().enumerate() {
            let waits = (100..=600)
                .map(|wait| wait - 100 * lure as i32)
                .filter(|&wait| wait > 0);
            let mean = |waits: Vec<i32>| waits.iter().sum::<i32>() / waits.len() as i32;
            let whole = mean(waits.collect()) + mean((20..=80).collect());
            assert!((whole - bite).abs() <= 1, "Lure {lure}: {whole}");
        }
    }

    #[test]
    fn luck_leaves_less_junk() {
        let junk = |luck: u64| {
            let all = 95 - 3 * luck;
            (0..all).filter(|&dice| table(dice, luck) == JUNK.0).count()
        };
        assert_eq!([0, 1, 2, 3].map(junk), [10, 8, 6, 4]);
        assert_eq!(table(0, 1000), FISH.0);
    }

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::NeedsFisherman), Some(("needs_fisherman", 0)));
        assert_eq!(read(Status::NeedsRod), Some(("needs_rod", 0)));
        assert_eq!(read(Status::NeedsPay), Some(("needs_pay", 0)));
        assert_eq!(read(Status::Full), Some(("catch_full", 0)));
        assert_eq!(read(Status::Fishing(400)), Some(("next_catch", 20)));
        assert_eq!(Status::read(&[]), None);
    }
}
