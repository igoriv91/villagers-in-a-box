//! The daycare: boxed babies grow up in it without being let out.
//!
//! It holds five babies and five adults, all in boxes. Hoppers put babies in through the top and the
//! sides, and take adults out through the bottom. One more slot is for a speed upgrade.
use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    CanPlaceItemEvent, ClientHost, Host, ItemKey, ItemStack, MenuContainer, MenuPart,
    MenuSlotRulesEvent, ModContainer, Registrar, Screen, ScreenDrawEvent, ScreenEvent,
    ScreenTooltipEvent, ServerHost,
};

use crate::nbt::{Compound, Tag};
use crate::screen::{self, ROW};
use crate::stock::int;
use crate::upgrades::{Kind, PERIOD, Upgrades, wait};

pub const BLOCK: &str = "villagers_in_a_box:daycare";
const MENU: &str = "villagers_in_a_box:daycare";
/// Ticks between two writes of their age. Each one makes new items, so it is not done every look.
const GROWTH: i32 = 200;
/// How long a newborn takes to grow up, in ticks.
const CHILDHOOD: i64 = 24000;

pub fn register(r: &mut dyn Registrar) {
    let villager_box = r.item_key(crate::ITEM);
    let upgrades = Upgrades::register(r, MENU, 2 * ROW, &[Kind::Speed]);
    let block = r.block_key(BLOCK);
    let kind = r.block_entity_type("daycare").blocks(&["daycare"]).build();
    let daycare = Daycare {
        villager_box,
        upgrades,
    };
    r.block_entity_part(&kind, daycare)
        .expect("the daycare is this mod's block entity type");
    let rules = BabiesOnly {
        villager_box,
        upgrades,
    };
    r.menu_part(MENU, rules);
    let babies: Vec<usize> = (0..ROW).collect();
    let adults: Vec<usize> = (ROW..2 * ROW).collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| if face == 0 { &adults } else { &babies }.clone());
    r.block_container(
        &block,
        ModContainer {
            slots: upgrades.slots(),
            faces,
            inputs: babies,
            outputs: adults,
            menu: Some(MENU.into()),
        },
    );
}

/// The villager in a box.
fn villager(stack: &ItemStack) -> Option<Compound> {
    crate::rules::stored(stack.components()?.as_nbt())
}

fn is_boxed_baby(stack: &ItemStack, villager_box: ItemKey) -> bool {
    stack.item() == villager_box
        && villager(stack).is_some_and(|villager| crate::rules::is_baby(&villager))
}

struct BabiesOnly {
    villager_box: ItemKey,
    upgrades: Upgrades,
}

#[mod_api::horizon_part]
impl MenuPart for BabiesOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && !self.upgrades.rule(event) {
            event.may_place &= event.slot < ROW && is_boxed_baby(event.stack, self.villager_box);
        }
    }
}

struct Daycare {
    villager_box: ItemKey,
    upgrades: Upgrades,
}

/// Asked for by `BlockEntityPart`. A click opens the menu, which is what a container does.
#[mod_api::horizon_part]
impl BlockPart for Daycare {}

#[mod_api::horizon_part]
impl BlockEntityPart for Daycare {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(is_boxed_baby(event.stack, self.villager_box))
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = BlockEntityTickReply::Unchanged;
        let now = host
            .level(host.dimension())
            .and_then(|level| level.game_time(host));
        let Some(now) = now.filter(|now| now % PERIOD == 0) else {
            return;
        };
        let mut items = event.entity.items.clone();
        let pace = self.upgrades.installed(&items).pace;
        let work = |ticks: i32| ticks / PERIOD as i32 * pace;
        let since = now.rem_euclid(i64::from(GROWTH)) as i32;
        let grew = since == 0 && grow(host, &mut items, work(GROWTH));
        let moved = move_out(&mut items);
        let changed = grew || moved;
        let mut data = status(&items, work(since), pace).data();
        data.push(screen::seconds(wait(CHILDHOOD, pace)));
        if changed {
            event.entity.items = items;
        } else if event.entity.data == data {
            return;
        }
        event.entity.data = data;
        *event.reply = BlockEntityTickReply::Changed;
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen::layout(
            &screen::ROWS,
            self.upgrades.count(),
            screen::INVENTORY,
        ))
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let status = Status::read(event.data);
        screen::draw(host, event, [self.villager_box; 2], status);
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
    }
}

/// Makes every baby `growth` ticks older. Whether there was one.
fn grow(host: &dyn ServerHost, items: &mut [Option<ItemStack>], growth: i32) -> bool {
    let mut grew = false;
    for slot in items.iter_mut().take(ROW) {
        let Some(baby) = slot.as_ref().and_then(villager) else {
            continue;
        };
        if !crate::rules::is_baby(&baby) {
            continue;
        }
        if let Ok(older) = crate::boxed(host, older(baby, growth)) {
            *slot = Some(older);
            grew = true;
        }
    }
    grew
}

fn older(mut baby: Compound, growth: i32) -> Compound {
    let age = int(&baby, "Age", 0).saturating_add(growth).min(0);
    baby.insert("Age".into(), Tag::Int(age));
    baby
}

/// Moves grown villagers to the bottom row while there is room. Whether one moved.
fn move_out(items: &mut [Option<ItemStack>]) -> bool {
    let mut moved = false;
    for from in 0..ROW {
        let grown = items[from]
            .as_ref()
            .and_then(villager)
            .is_some_and(|villager| !crate::rules::is_baby(&villager));
        if !grown {
            continue;
        }
        let Some(to) = (ROW..2 * ROW).find(|&slot| items[slot].is_none()) else {
            break;
        };
        items.swap(from, to);
        moved = true;
    }
    moved
}

/// What the daycare is doing, `since` ticks of work after the last growth.
fn status(items: &[Option<ItemStack>], since: i32, pace: i32) -> Status {
    let ages = items[..ROW]
        .iter()
        .flatten()
        .filter_map(villager)
        .map(|villager| int(&villager, "Age", 0));
    Status::of(ages, since, pace)
}

/// What the daycare is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Empty,
    /// Ticks until the next one is an adult.
    Growing(i32),
    /// A grown villager has no room in the bottom row.
    Full,
}

impl Status {
    fn of(ages: impl Iterator<Item = i32>, since: i32, pace: i32) -> Self {
        match ages.max() {
            None => Self::Empty,
            Some(age) if age >= 0 => Self::Full,
            Some(age) => Self::Growing(wait(i64::from((-age - since).max(0)), pace) as i32),
        }
    }

    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::Empty => vec![1, 0],
            Self::Growing(ticks) => vec![2, (ticks + 19) / 20],
            Self::Full => vec![3, 0],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_baby",
            2 => "growing",
            3 => "adults_full",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aged(age: i32) -> Compound {
        Compound::from([
            ("Age".into(), Tag::Int(age)),
            ("CustomName".into(), crate::nbt::text("Bob")),
        ])
    }

    #[test]
    fn a_newborn_is_an_adult_after_twenty_minutes() {
        let mut baby = aged(-24000);
        let mut ticks = 0;
        while crate::rules::is_baby(&baby) {
            baby = older(baby, GROWTH);
            ticks += GROWTH;
        }
        assert_eq!(ticks, 20 * 60 * 20);
        assert_eq!(baby, aged(0));
    }

    #[test]
    fn growing_stops_at_adult() {
        assert_eq!(older(aged(-1), GROWTH), aged(0));
    }

    #[test]
    fn the_status_is_about_the_oldest_baby() {
        let of = |ages: &[i32], since| Status::of(ages.iter().copied(), since, 20);
        assert_eq!(of(&[], 0), Status::Empty);
        assert_eq!(of(&[-24000, -400], 60), Status::Growing(340));
        assert_eq!(of(&[-100], 180), Status::Growing(0));
        assert_eq!(of(&[-400, 0], 0), Status::Full);
        let fast = Status::of([-24000].into_iter(), 0, 80);
        assert_eq!(fast, Status::Growing(6000));
        assert_eq!(
            Status::read(&Status::Growing(340).data()),
            Some(("growing", 17))
        );
        assert_eq!(Status::read(&[]), None);
    }
}
