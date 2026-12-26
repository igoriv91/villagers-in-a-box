//! The bakery: a farmer who bakes wheat into bread, as farmers do in the game at their composter.
//!
//! The first five slots hold wheat, which hoppers bring through the top and the sides. Five more hold
//! the bread, and hoppers take it out through the bottom, into a nursery for one.
use mod_api::{
    BlockEntityPart, BlockEntitySubmitEvent, BlockEntityTickEvent, BlockEntityTickReply,
    BlockEntityTicksEvent, BlockEntityUpdateTagEvent, BlockKey, BlockPart, CanPlaceItemEvent,
    ClientHost, Host, ItemKey, ItemStack, MenuContainer, MenuPart, MenuSlotRulesEvent,
    ModContainer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ScreenTooltipEvent, ServerHost,
};

use crate::housing::{Home, hush, residents};
use crate::nbt::{Compound, Tag, field};
use crate::pay::{self, PAID, Pay};
use crate::screen::{self, ROW};
use crate::slots::{shrink, store, take};
use crate::stock::int;
use crate::upgrades::{Kind, PERIOD, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:bakery";
const WHEAT: std::ops::Range<usize> = 0..ROW;
const BREAD: std::ops::Range<usize> = ROW..2 * ROW;
/// Ticks between two batches: the least a farmer waits between two turns at its composter.
const BATCH: i32 = 300;
/// The most wheat of one batch, and how much each loaf takes: as a rule, and with an efficiency
/// upgrade.
const MOST_WHEAT: u32 = 9;
const WHEAT_A_LOAF: u32 = 3;
const EFFICIENT: u32 = 1;

/// Saved: the ticks the batch has been in the oven.
const BAKED: &str = "Baked";
/// Saved and sent to the players' games, to draw the oven: whether it burns, and which way the farmer
/// looks, in degrees.
const LIT: &str = "Lit";
const FACING: &str = "Facing";

pub fn register(r: &mut dyn Registrar) {
    let kinds = &[Kind::Silence, Kind::Speed, Kind::Efficiency];
    let (upgrades, pay) = crate::pay::register(r, MENU, BREAD.end, kinds);
    let wheat = r.item_key("minecraft:wheat");
    let bakery = Bakery {
        upgrades,
        pay,
        wheat,
        bread: r.item_key("minecraft:bread"),
        oven: r.block_key("minecraft:furnace"),
    };
    let block = r.block_key(Home::Bakery.block());
    let villager_box = r.item_key(crate::ITEM);
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    r.block_part(block, crate::workplace::FacesPlacer);
    let kind = r.block_entity_type("bakery").blocks(&["bakery"]).build();
    r.block_entity_part(&kind, bakery)
        .expect("the bakery is this mod's block entity type");
    r.menu_part(
        MENU,
        WheatOnly {
            upgrades,
            pay,
            wheat,
        },
    );
    let (wheat, bread): (Vec<usize>, Vec<usize>) = (WHEAT.collect(), BREAD.collect());
    // By direction: down, up, north, south, west, east.
    let inputs = [wheat, vec![pay.slot()]].concat();
    let faces = std::array::from_fn(|face| if face == 0 { &bread } else { &inputs }.clone());
    r.block_container(
        &block,
        ModContainer {
            slots: pay.slots(),
            faces,
            inputs,
            outputs: bread,
            menu: Some(MENU.into()),
        },
    );
}

struct WheatOnly {
    upgrades: Upgrades,
    pay: Pay,
    wheat: ItemKey,
}

#[mod_api::horizon_part]
impl MenuPart for WheatOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main
            && !self.pay.rule(event)
            && !self.upgrades.rule(event)
        {
            event.may_place &= WHEAT.contains(&event.slot) && event.stack.item() == self.wheat;
        }
    }
}

struct Bakery {
    upgrades: Upgrades,
    pay: Pay,
    wheat: ItemKey,
    bread: ItemKey,
    oven: BlockKey,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for Bakery {}

#[mod_api::horizon_part]
impl BlockEntityPart for Bakery {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        let is_wheat = WHEAT.contains(&(event.slot as usize)) && event.stack.item() == self.wheat;
        Some(is_wheat || self.pay.takes(event))
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else {
            return;
        };
        if level.game_time(host).is_none_or(|now| now % PERIOD != 0) {
            return;
        }
        let upgrades = self.upgrades.installed(&event.entity.items);
        hush(host, level, event.pos, upgrades.silent);
        let farmer = residents(host, level, event.pos).first().copied();
        let each = if upgrades.efficient {
            EFFICIENT
        } else {
            WHEAT_A_LOAF
        };
        let old = &event.entity.nbt;
        let mut items = event.entity.items.clone();
        let mut baked = int(old, BAKED, 0);
        let mut paid = pay::paid(old);
        let status = if let Some(farmer) = farmer {
            if loaves(self.wheat_in(&items), each) == 0 {
                baked = 0;
                Status::NeedsWheat
            } else {
                // A batch without room is done, and needs no more pay.
                let silent = upgrades.silent;
                let works = baked >= BATCH
                    || self
                        .pay
                        .works(host, level, farmer, &mut items, &mut paid, silent);
                if works {
                    baked = (baked + upgrades.pace).min(BATCH + upgrades.pace);
                }
                if baked >= BATCH && self.bake(host, &mut items, each) {
                    baked -= BATCH;
                    if !upgrades.silent {
                        let middle = event.pos.map(|at| f64::from(at) + 0.5);
                        crate::play(host, level, "minecraft:entity.villager.work_farmer", middle);
                    }
                }
                if baked >= BATCH {
                    baked = BATCH;
                    Status::Full
                } else if loaves(self.wheat_in(&items), each) == 0 {
                    baked = 0;
                    Status::NeedsWheat
                } else if !works {
                    Status::NeedsPay
                } else {
                    Status::Baking(wait(i64::from(BATCH - baked), upgrades.pace))
                }
            }
        } else {
            Status::NeedsFarmer
        };
        let yaw = farmer
            .and_then(|farmer| farmer.rotation(host))
            .map_or(int(old, FACING, 180), |[yaw, _]| yaw.round() as i32);
        let lit = i32::from(matches!(status, Status::Baking(_)));
        let mut nbt = old.clone();
        for (key, value) in [
            (BAKED, baked),
            (PAID, pay::spent(paid)),
            (LIT, lit),
            (FACING, yaw),
        ] {
            nbt.insert(key.into(), Tag::Int(value));
        }
        let mut data = status.data();
        data.push(screen::seconds(wait(i64::from(BATCH), upgrades.pace)));
        data.push(screen::seconds(i64::from(paid)));
        if event.entity.data == data && nbt == *old {
            return;
        }
        let looks_same = [LIT, FACING]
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
        let sent = [LIT, FACING]
            .into_iter()
            .filter_map(|key| Some((key.into(), field(&event.entity.nbt, key)?.clone())));
        Some(sent.collect())
    }

    fn block_entity_submit(&self, _: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let nbt = &event.entity.nbt;
        let yaw = int(nbt, FACING, 180) as f32;
        let lit = if int(nbt, LIT, 0) != 0 {
            "true"
        } else {
            "false"
        };
        crate::workplace::draw_counter(event, yaw, self.oven, &[("lit", lit)]);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        let mut screen = screen::layout(&screen::ROWS, self.upgrades.count(), screen::INVENTORY);
        self.pay.place(&mut screen);
        Some(screen)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let status = Status::read(event.data);
        screen::draw(host, event, [self.wheat, self.bread], status);
        self.pay.draw(event);
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        self.pay.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
    }
}

impl Bakery {
    /// The wheat in each of its slots.
    fn wheat_in(&self, items: &[Option<ItemStack>]) -> [u32; ROW] {
        std::array::from_fn(|slot| {
            let stack = items.get(slot).and_then(Option::as_ref);
            stack
                .filter(|stack| stack.item() == self.wheat)
                .map_or(0, ItemStack::count)
        })
    }

    /// Bakes a batch, with `each` wheat a loaf. False, and nothing changes, if it does not fit.
    fn bake(&self, host: &dyn ServerHost, items: &mut [Option<ItemStack>], each: u32) -> bool {
        let wheat = self.wheat_in(items);
        let loaves = loaves(wheat, each);
        let slots = wheat.map(|count| (1, count));
        let (Some(taken), Some(bread)) = (
            take(&slots, loaves * each),
            ItemStack::new(self.bread, loaves),
        ) else {
            return false;
        };
        if !store(host, &mut items[BREAD], &bread) {
            return false;
        }
        shrink(&mut items[WHEAT], &taken);
        true
    }
}

/// How many loaves the next batch makes of the wheat in the slots, with `each` a loaf.
fn loaves(wheat: [u32; ROW], each: u32) -> u32 {
    wheat.iter().sum::<u32>().min(MOST_WHEAT) / each
}

/// What the bakery is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsFarmer,
    NeedsWheat,
    NeedsPay,
    Full,
    /// Ticks until the batch is done.
    Baking(i64),
}

impl Status {
    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsFarmer => vec![1, 0],
            Self::NeedsWheat => vec![2, 0],
            Self::Full => vec![3, 0],
            Self::NeedsPay => vec![5, 0],
            Self::Baking(ticks) => vec![4, screen::seconds(ticks)],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_farmer",
            2 => "needs_wheat",
            3 => "bread_full",
            4 => "next_bread",
            5 => "needs_pay",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_is_as_big_as_in_the_game() {
        let plain = |wheat| loaves(wheat, WHEAT_A_LOAF);
        assert_eq!(plain([0; ROW]), 0);
        assert_eq!(plain([1, 1, 0, 0, 0]), 0, "too little for one");
        assert_eq!(plain([1, 1, 1, 0, 0]), 1, "from any slots");
        assert_eq!(plain([8, 0, 0, 0, 0]), 2);
        assert_eq!(plain([64; ROW]), 3);
        // With the upgrade every wheat is a loaf, and a batch takes as much wheat as before.
        assert_eq!(loaves([1, 0, 0, 0, 0], EFFICIENT), 1);
        assert_eq!(loaves([64; ROW], EFFICIENT), 9);
    }

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::NeedsFarmer), Some(("needs_farmer", 0)));
        assert_eq!(read(Status::NeedsWheat), Some(("needs_wheat", 0)));
        assert_eq!(read(Status::Full), Some(("bread_full", 0)));
        assert_eq!(read(Status::NeedsPay), Some(("needs_pay", 0)));
        assert_eq!(read(Status::Baking(300)), Some(("next_bread", 15)));
        assert_eq!(Status::read(&[]), None);
    }
}
