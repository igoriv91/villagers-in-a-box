//! The crop farm: a farmer who tends one kind of crop, harvests it and plants it again.
//!
//! The seed in its first slot says which crop, and is never used up: the farmer keeps one of every
//! harvest to plant. The harvest goes to five slots, and hoppers take it out through the bottom.
//! Three more slots are for upgrades.
use mod_api::{
    BlockEntityPart, BlockEntitySubmitEvent, BlockEntityTickEvent, BlockEntityTickReply,
    BlockEntityTicksEvent, BlockEntityUpdateTagEvent, BlockKey, BlockPart, CanPlaceItemEvent,
    ClientHost, Host, ItemKey, ItemStack, LevelRef, MenuContainer, MenuPart, MenuSlotRulesEvent,
    ModContainer, PlayerRef, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ScreenTooltipEvent,
    ServerHost,
};

use crate::housing::{self, Home, hush, residents};
use crate::iron_farm::dice;
use crate::nbt::{Compound, Tag, field, text};
use crate::pay::{self, PAID, Pay};
use crate::screen::{self, ROW};
use crate::slots::store;
use crate::stock::int;
use crate::upgrades::{Kind, PERIOD, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:crop_farm";
/// The slot of the seed. The harvest comes after it.
const SEED: usize = 0;
const HARVEST: std::ops::Range<usize> = 1..1 + ROW;
/// The slot of the hoe, after the upgrades and the pay, so that farms placed without one keep theirs.
pub const HOE: usize = HARVEST.end + 4;
/// The game's hoes. All work alike, and some last longer.
const HOES: [&str; 7] = [
    "minecraft:wooden_hoe",
    "minecraft:stone_hoe",
    "minecraft:copper_hoe",
    "minecraft:iron_hoe",
    "minecraft:golden_hoe",
    "minecraft:diamond_hoe",
    "minecraft:netherite_hoe",
];
/// How many times a harvest with an efficiency upgrade.
const EFFICIENT: u32 = 2;

/// Ticks from one harvest to the next, as in a field of 9 by 9 with one crop and water in the
/// middle, always lit, whose farmer never rests.
///
/// A block gets a random tick every 4096 / 3 ticks. In such a field a crop then grows with a chance
/// of 1 in 6 (48 of the 80 plants), 1 in 7 (28, along the edges) or 1 in 9 (4, in the corners): 12.44
/// of them each time. Wheat, carrots and potatoes grow 7 times until they are ripe. Beetroots grow 3
/// times, but let one in three chances pass.
const FIELD: i32 = 768;
const BEETROOTS: i32 = 494;

/// A harvest gives one, and as many more as three tries at 4 in 7 make. The game gives one seed
/// more, which is the one planted again. Each level of Fortune is one more try.
const TRIES: u32 = 3;
/// One potato harvest in this many has a poisonous one too.
const POISONOUS: u64 = 50;

struct Crop {
    seed: &'static str,
    /// What the harvest is: the seed itself, for some.
    produce: &'static str,
    block: &'static str,
    ticks: i32,
    /// The age it is ripe at.
    ripe: i32,
}

const CROPS: [Crop; 4] = [
    Crop {
        seed: "minecraft:wheat_seeds",
        produce: "minecraft:wheat",
        block: "minecraft:wheat",
        ticks: FIELD,
        ripe: 7,
    },
    Crop {
        seed: "minecraft:beetroot_seeds",
        produce: "minecraft:beetroot",
        block: "minecraft:beetroots",
        ticks: BEETROOTS,
        ripe: 3,
    },
    Crop {
        seed: "minecraft:carrot",
        produce: "minecraft:carrot",
        block: "minecraft:carrots",
        ticks: FIELD,
        ripe: 7,
    },
    Crop {
        seed: "minecraft:potato",
        produce: "minecraft:potato",
        block: "minecraft:potatoes",
        ticks: FIELD,
        ripe: 7,
    },
];

/// Saved: the seed that is growing, and the ticks it has grown.
const SOWN: &str = "Sown";
const GROWTH: &str = "Growth";
/// Saved and sent to the players' games with the seed, to draw the crop: its age, and which way the
/// farmer looks, in degrees.
const AGE: &str = "Age";
const FACING: &str = "Facing";

/// The crops are as much smaller as the farmer, and stand before it, two side by side.
const SIZE: f32 = housing::HOUSED_SCALE as f32;
const AHEAD: f32 = 0.1215;
/// The game's crop models start a pixel below their block, in the farmland.
const SUNK: f32 = 1.0 / 16.0;

pub fn register(r: &mut dyn Registrar) {
    let kinds = &[Kind::Silence, Kind::Speed, Kind::Efficiency];
    let (upgrades, pay) = crate::pay::register_with(r, MENU, HARVEST.end, kinds, &["pay", "hoe"]);
    let seeds = CROPS.map(|crop| r.item_key(crop.seed));
    let hoes = HOES.map(|hoe| r.item_key(hoe));
    let farm = CropFarm {
        upgrades,
        pay,
        seeds,
        hoes,
        produce: CROPS.map(|crop| r.item_key(crop.produce)),
        poisonous: r.item_key("minecraft:poisonous_potato"),
        models: CROPS.map(|crop| r.block_key(crop.block)),
    };
    let block = r.block_key(Home::CropFarm.block());
    let villager_box = r.item_key(crate::ITEM);
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    r.block_part(block, crate::workplace::FacesPlacer);
    let kind = r
        .block_entity_type("crop_farm")
        .blocks(&["crop_farm"])
        .build();
    r.block_entity_part(&kind, farm)
        .expect("the crop farm is this mod's block entity type");
    r.menu_part(
        MENU,
        SeedOnly {
            upgrades,
            pay,
            seeds,
            hoes,
        },
    );
    let harvest: Vec<usize> = HARVEST.collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| {
        if face == 0 {
            harvest.clone()
        } else {
            vec![pay.slot(), HOE]
        }
    });
    r.block_container(
        &block,
        ModContainer {
            slots: HOE + 1,
            faces,
            inputs: vec![pay.slot(), HOE],
            outputs: harvest,
            menu: Some(MENU.into()),
        },
    );
}

struct SeedOnly {
    upgrades: Upgrades,
    pay: Pay,
    seeds: [ItemKey; 4],
    hoes: [ItemKey; 7],
}

#[mod_api::horizon_part]
impl MenuPart for SeedOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && event.slot == HOE {
            event.may_place &= self.hoes.contains(&event.stack.item());
            event.max_stack = 1;
            return;
        }
        if event.container != MenuContainer::Main
            || self.pay.rule(event)
            || self.upgrades.rule(event)
        {
            return;
        }
        if event.slot == SEED {
            event.may_place &= self.seeds.contains(&event.stack.item());
            event.max_stack = 1;
        } else {
            event.may_place = false;
        }
    }
}

struct CropFarm {
    upgrades: Upgrades,
    pay: Pay,
    /// All in the order of `CROPS`.
    seeds: [ItemKey; 4],
    hoes: [ItemKey; 7],
    produce: [ItemKey; 4],
    models: [BlockKey; 4],
    poisonous: ItemKey,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for CropFarm {}

#[mod_api::horizon_part]
impl BlockEntityPart for CropFarm {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        let is_hoe = event.slot as usize == HOE && self.hoes.contains(&event.stack.item());
        Some(is_hoe || self.pay.takes(event))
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
        hush(host, level, event.pos, upgrades.silent);
        let farmer = residents(host, level, event.pos).first().copied();
        let more = if upgrades.efficient { EFFICIENT } else { 1 };
        let old = &event.entity.nbt;
        let mut items = event.entity.items.clone();
        let sown = self.sown(&items);
        let seed = sown.map_or("", |nth| CROPS[nth].seed);
        let mut growth = if field(old, SOWN) == Some(&text(seed)) {
            int(old, GROWTH, 0)
        } else {
            0
        };
        let mut paid = pay::paid(old);
        let status = match (farmer, sown) {
            (None, _) => Status::NeedsFarmer,
            (_, None) => Status::NeedsSeed,
            _ if !has_hoe(&items) => Status::NeedsHoe,
            (Some(farmer), Some(nth)) => {
                let ticks = CROPS[nth].ticks;
                // A ripe crop without room has its work done, and needs no more pay.
                let silent = upgrades.silent;
                let works = growth >= ticks
                    || self
                        .pay
                        .works(host, level, farmer, &mut items, &mut paid, silent);
                if works {
                    growth = (growth + upgrades.pace).min(ticks + upgrades.pace);
                }
                if growth >= ticks {
                    let dice = dice(host, level, event.pos, now);
                    if self.reap(host, level, &mut items, nth, dice, more) {
                        growth -= ticks;
                        if !upgrades.silent {
                            let middle = event.pos.map(|at| f64::from(at) + 0.5);
                            crate::play(host, level, "minecraft:block.crop.break", middle);
                            if !has_hoe(&items) {
                                crate::play(host, level, "minecraft:entity.item.break", middle);
                            }
                        }
                    }
                }
                if growth >= ticks {
                    growth = ticks;
                    Status::Full
                } else if !has_hoe(&items) {
                    Status::NeedsHoe
                } else if !works {
                    Status::NeedsPay
                } else {
                    let left = wait(i64::from(ticks - growth), upgrades.pace);
                    Status::Growing(left as i32)
                }
            }
        };
        let yaw = farmer
            .and_then(|farmer| farmer.rotation(host))
            .map_or(int(old, FACING, 180), |[yaw, _]| yaw.round() as i32);
        let age = sown.map_or(0, |nth| age(&CROPS[nth], growth));
        let mut nbt = old.clone();
        for (key, value) in [
            (SOWN, text(seed)),
            (GROWTH, Tag::Int(growth)),
            (PAID, Tag::Int(pay::spent(paid))),
            (AGE, Tag::Int(age)),
            (FACING, Tag::Int(yaw)),
        ] {
            nbt.insert(key.into(), value);
        }
        let mut data = status.data();
        let whole = sown.map_or(0, |nth| i64::from(CROPS[nth].ticks));
        data.push(screen::seconds(wait(whole, upgrades.pace)));
        data.push(screen::seconds(i64::from(paid)));
        if event.entity.data == data && nbt == *old {
            return;
        }
        let looks_same = [SOWN, AGE, FACING]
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
        let sent = [SOWN, AGE, FACING]
            .into_iter()
            .filter_map(|key| Some((key.into(), field(&event.entity.nbt, key)?.clone())));
        Some(sent.collect())
    }

    fn block_entity_submit(&self, _: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let nbt = &event.entity.nbt;
        let Some(nth) = CROPS
            .iter()
            .position(|crop| field(nbt, SOWN) == Some(&text(crop.seed)))
        else {
            return;
        };
        let age = int(nbt, AGE, 0).clamp(0, CROPS[nth].ripe).to_string();
        let yaw = int(nbt, FACING, 180) as f32;
        let floor = housing::FLOOR as f32 + SUNK * SIZE;
        event.draw.push();
        event.draw.translate([0.5, floor, 0.5]);
        // Turned so that the farmer looks north, which is yaw 180.
        event
            .draw
            .rotate_about([0.0, 1.0, 0.0], 180.0 - yaw, [0.0; 3]);
        for left in [-SIZE, 0.0] {
            event.draw.push();
            event.draw.translate([left, 0.0, -AHEAD - SIZE / 2.0]);
            event.draw.scale([SIZE; 3]);
            event.draw.block(self.models[nth], &[("age", &age)]);
            event.draw.pop();
        }
        event.draw.pop();
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        let mut screen =
            screen::layout(&[screen::ROWS[1]], self.upgrades.count(), screen::INVENTORY);
        screen.slots.insert(SEED, Some(SEED_AT));
        self.pay.place(&mut screen);
        screen.slots.push(Some(HOE_AT));
        Some(screen)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let status = Status::read(event.data);
        screen::draw(host, event, [self.seeds[0], self.produce[0]], status);
        self.pay.draw(event);
    }

    /// The picture beside the seed's slot says what goes in it.
    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        self.pay.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
        let [x, y] = event.at;
        let top = screen::ROWS[0];
        if (20.0..36.0).contains(&x) && (top..top + 16.0).contains(&y) {
            let line = host.translate("container.villagers_in_a_box.seed_row");
            event.lines.extend(line);
        }
    }
}

/// The corners of the slots of the seed and the hoe: the first two of their row.
const SEED_AT: [f32; 2] = [44.0, screen::ROWS[0]];
const HOE_AT: [f32; 2] = [62.0, screen::ROWS[0]];

impl CropFarm {
    /// Which of `CROPS` the seed in its slot is of.
    fn sown(&self, items: &[Option<ItemStack>]) -> Option<usize> {
        let seed = items.get(SEED)?.as_ref()?.item();
        self.seeds.iter().position(|&of| of == seed)
    }

    /// Harvests crop `nth`, `more` times over, and wears the hoe by one. False, and nothing changes, if
    /// the produce does not fit.
    fn reap(
        &self,
        host: &mut dyn ServerHost,
        level: LevelRef,
        items: &mut [Option<ItemStack>],
        nth: usize,
        dice: u64,
        more: u32,
    ) -> bool {
        let Some(hoe) = items.get(HOE).cloned().flatten() else {
            return false;
        };
        let tries = TRIES + crate::rules::level_of(&hoe, "minecraft:fortune");
        let mut reaped = items.to_vec();
        if !self.harvest(host, &mut reaped, nth, extra(dice, tries), dice, more) {
            return false;
        }
        let Ok(worn) = hoe.hurt_and_break(host, level, 1, None) else {
            return false;
        };
        reaped[HOE] = worn;
        items.clone_from_slice(&reaped);
        true
    }

    /// Puts a harvest of crop `nth`, with `extra` seeds, `more` times over, in the slots. Whether the produce fit: if
    /// not nothing changes, and seeds or a poisonous potato that don't fit are lost.
    fn harvest(
        &self,
        host: &dyn ServerHost,
        items: &mut [Option<ItemStack>],
        nth: usize,
        extra: u32,
        dice: u64,
        more: u32,
    ) -> bool {
        let is_seed = self.produce[nth] == self.seeds[nth];
        let produce = if is_seed { 1 + extra } else { 1 };
        let slots = &mut items[HARVEST];
        // No stack holds zero items, and those always fit.
        let mut put = |item: ItemKey, count: u32| {
            ItemStack::new(item, count * more).is_none_or(|stack| store(host, slots, &stack))
        };
        if !put(self.produce[nth], produce) {
            return false;
        }
        if !is_seed {
            put(self.seeds[nth], extra);
        }
        if CROPS[nth].block == "minecraft:potatoes" && (dice >> 32).is_multiple_of(POISONOUS) {
            put(self.poisonous, 1);
        }
        true
    }
}

fn has_hoe(items: &[Option<ItemStack>]) -> bool {
    items.get(HOE).is_some_and(Option::is_some)
}

pub fn is_hoe(item: &str) -> bool {
    HOES.contains(&item)
}

/// How many of so many tries at 4 in 7 succeed. The dice have enough for eleven.
fn extra(dice: u64, tries: u32) -> u32 {
    (0..tries.min(11))
        .filter(|&nth| dice / 7u64.pow(nth) % 7 < 4)
        .count() as u32
}

/// How old a crop looks after `growth` ticks.
fn age(crop: &Crop, growth: i32) -> i32 {
    (growth * crop.ripe / crop.ticks).min(crop.ripe)
}

/// Sows the seed `player` clicked with in the farm at `pos`, and gives back the one it takes the place
/// of. None when the click is for something else.
pub fn sow(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    let id = held.item().id(host);
    if !CROPS.iter().any(|crop| crop.seed == id)
        || Home::at(host, level, pos) != Some(Home::CropFarm)
        || !crate::may_act(host, player)
    {
        return None;
    }
    let farm = host.block_entity(level, pos)?;
    let old = farm.item_slot(host, SEED as u32).ok()?;
    if old.as_ref().is_some_and(|old| old.item() == held.item()) {
        return None;
    }
    let done = crate::upgrades::swap(host, player, held, farm, SEED as u32, old);
    if done.is_ok() {
        let _ = farm.set_changed(host);
        let middle = pos.map(|at| f64::from(at) + 0.5);
        crate::play(host, level, "minecraft:item.crop.plant", middle);
    }
    Some(done)
}

/// What the farm is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsFarmer,
    NeedsSeed,
    NeedsHoe,
    NeedsPay,
    Full,
    /// Ticks until the next harvest.
    Growing(i32),
}

impl Status {
    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsFarmer => vec![1, 0],
            Self::NeedsSeed => vec![2, 0],
            Self::Full => vec![3, 0],
            Self::NeedsPay => vec![5, 0],
            Self::NeedsHoe => vec![6, 0],
            Self::Growing(ticks) => vec![4, (ticks + 19) / 20],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_farmer",
            2 => "needs_seed",
            3 => "harvest_full",
            4 => "next_harvest",
            5 => "needs_pay",
            6 => "needs_hoe",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harvests_come_as_often_as_in_the_field() {
        let grown_a_tick = (48.0 / 6.0 + 28.0 / 7.0 + 4.0 / 9.0) * 3.0 / 4096.0;
        let ticks = |stages: f64, chance: f64| (stages / chance / grown_a_tick).round() as i32;
        assert_eq!(ticks(7.0, 1.0), FIELD);
        assert_eq!(ticks(3.0, 2.0 / 3.0), BEETROOTS);
    }

    #[test]
    fn a_harvest_gives_what_the_game_does() {
        let mut total = 0;
        for dice in 0..343 {
            assert!(extra(dice, TRIES) <= TRIES);
            total += extra(dice, TRIES);
        }
        // 3 tries at 4 in 7 make 12 in 7.
        assert_eq!(total * 7, 343 * 12);
        // Fortune III makes them 6 tries: 24 in 7.
        let lucky: u32 = (0..7u64.pow(6)).map(|dice| extra(dice, 6)).sum();
        assert_eq!(lucky * 7, 7u32.pow(6) * 24);
    }

    #[test]
    fn a_crop_is_ripe_at_the_end() {
        for crop in &CROPS {
            assert_eq!(age(crop, 0), 0);
            assert_eq!(age(crop, crop.ticks - 1), crop.ripe - 1);
            assert_eq!(age(crop, crop.ticks), crop.ripe);
        }
    }

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::NeedsFarmer), Some(("needs_farmer", 0)));
        assert_eq!(read(Status::Growing(768)), Some(("next_harvest", 39)));
        assert_eq!(read(Status::Full), Some(("harvest_full", 0)));
        assert_eq!(read(Status::NeedsHoe), Some(("needs_hoe", 0)));
        assert_eq!(read(Status::NeedsPay), Some(("needs_pay", 0)));
        assert_eq!(Status::read(&[]), None);
    }
}
