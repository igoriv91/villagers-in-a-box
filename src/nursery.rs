//! The nursery: two adult villagers who have a baby whenever there is food and room.
//!
//! It holds food in five slots and babies, in boxes, in five more. Hoppers put food in through the
//! top and the sides, and take babies out through the bottom. Two more slots are for upgrades.
use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    CanPlaceItemEvent, ClientHost, Host, InteractionResult, ItemKey, ItemStack, LevelRef,
    MenuContainer, MenuPart, MenuSlotRulesEvent, ModContainer, Registrar, Screen, ScreenDrawEvent,
    ScreenEvent, ScreenTooltipEvent, ServerHost, UseItemOnEvent,
};

use crate::housing::{Home, hush, residents};
use crate::nbt::{Compound, Tag, field, text};
use crate::screen::{self, ROW};
use crate::slots::{shrink, take};
use crate::stock::int;
use crate::upgrades::{Installed, Kind, PERIOD, PLAIN_PACE, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:nursery";
/// Slots 0 to 4 hold food, 5 to 9 babies. The upgrades come after them.
const FOOD_SLOTS: usize = ROW;
const SLOTS: usize = 2 * ROW;

/// Vanilla's numbers: each parent eats 12 food points, then rests 5 minutes; a baby grows up in 20.
const MEAL: u32 = 24;
const REST: i32 = 6000;
const NEWBORN: i32 = -24000;
const FOODS: [(&str, u32); 4] = [
    ("minecraft:bread", 4),
    ("minecraft:carrot", 1),
    ("minecraft:potato", 1),
    ("minecraft:beetroot", 1),
];
/// The entity event that shows hearts over a villager.
const HEARTS: u8 = 12;

/// Food by item, with its points.
#[derive(Clone, Copy)]
struct Foods([(ItemKey, u32); 4]);

impl Foods {
    /// 0 for what villagers don't eat.
    fn points(&self, item: ItemKey) -> u32 {
        self.0
            .iter()
            .find_map(|&(food, points)| (food == item).then_some(points))
            .unwrap_or(0)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let foods = Foods(FOODS.map(|(id, points)| (r.item_key(id), points)));
    let villager_box = r.item_key(crate::ITEM);
    let block = r.block_key(Home::Nursery.block());
    r.block_part(block, MoveIn { villager_box });
    let kind = r.block_entity_type("nursery").blocks(&["nursery"]).build();
    let upgrades = Upgrades::register(r, MENU, SLOTS, &[Kind::Silence, Kind::Speed]);
    let nursery = Nursery {
        foods,
        villager_box,
        upgrades,
    };
    r.block_entity_part(&kind, nursery)
        .expect("the nursery is this mod's block entity type");
    r.menu_part(MENU, FoodOnly { foods, upgrades });
    let food: Vec<usize> = (0..FOOD_SLOTS).collect();
    let babies: Vec<usize> = (FOOD_SLOTS..SLOTS).collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| if face == 0 { &babies } else { &food }.clone());
    r.block_container(
        &block,
        ModContainer {
            slots: upgrades.slots(),
            faces,
            inputs: food,
            outputs: babies,
            menu: Some(MENU.into()),
        },
    );
}

/// Opens the nursery, market stall or iron farm at `pos` for a player who clicked a villager in it.
pub fn open(host: &mut dyn ServerHost, player: mod_api::PlayerRef, level: LevelRef, pos: [i32; 3]) {
    let opened = host
        .block_entity(level, pos)
        .map(|nursery| player.open_menu(host, nursery));
    if !matches!(opened, Some(Ok(true))) {
        let _ = player.tell(host, crate::message("replace_nursery"));
    }
}

/// A click with a boxed villager moves it in; any other click opens the menu.
pub struct MoveIn {
    pub villager_box: ItemKey,
}

#[mod_api::horizon_part]
impl BlockPart for MoveIn {
    fn use_item_on(
        &self,
        _: &mut dyn ServerHost,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        // On to the item's own use, before the block would open its menu.
        (event.click.stack?.item() == self.villager_box).then_some(InteractionResult::Pass)
    }
}

struct FoodOnly {
    foods: Foods,
    upgrades: Upgrades,
}

#[mod_api::horizon_part]
impl MenuPart for FoodOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && !self.upgrades.rule(event) {
            event.may_place &= event.slot < FOOD_SLOTS && self.foods.points(event.stack.item()) > 0;
        }
    }
}

struct Nursery {
    foods: Foods,
    villager_box: ItemKey,
    upgrades: Upgrades,
}

/// Asked for by `BlockEntityPart`; [`MoveIn`] answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for Nursery {}

#[mod_api::horizon_part]
impl BlockEntityPart for Nursery {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(self.foods.points(event.stack.item()) > 0)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = BlockEntityTickReply::Unchanged;
        let dimension = host.dimension();
        let Some(level) = host.level(dimension) else {
            return;
        };
        if level.game_time(host).is_none_or(|now| now % PERIOD != 0) {
            return;
        }
        let mut items = event.entity.items.clone();
        let upgrades = self.upgrades.installed(&items);
        hush(host, level, event.pos, upgrades.silent);
        let status = self.breed(host, level, event.pos, &mut items, upgrades);
        let mut data = status.data();
        data.push(screen::seconds(wait(i64::from(REST), upgrades.pace)));
        if matches!(status, Status::Bred(_)) {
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
        screen::draw(host, event, [self.foods.0[0].0, self.villager_box], status);
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
    }
}

/// What the nursery is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsTwo,
    Full,
    /// Ticks until the parents have rested.
    Resting(i32),
    Hungry,
    /// The same, right after a baby.
    Bred(i32),
}

impl Status {
    /// The menu's data slots: which status, and the seconds of rest left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsTwo => vec![1, 0],
            Self::Full => vec![2, 0],
            Self::Resting(ticks) | Self::Bred(ticks) => vec![3, (ticks + 19) / 20],
            Self::Hungry => vec![4, 0],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_two",
            2 => "full",
            3 => "resting",
            4 => "hungry",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

impl Nursery {
    /// Has a baby if everything is ready, changing `items` for it.
    fn breed(
        &self,
        host: &mut dyn ServerHost,
        level: LevelRef,
        pos: [i32; 3],
        items: &mut [Option<ItemStack>],
        Installed { silent, pace, .. }: Installed,
    ) -> Status {
        let rested = |rest: i32| wait(i64::from(rest), pace) as i32;
        let [first, second] = residents(host, level, pos)[..] else {
            return Status::NeedsTwo;
        };
        let (Some(one), Some(other)) = (first.nbt(host), second.nbt(host)) else {
            return Status::NeedsTwo;
        };
        // The game counts one tick of rest a tick by itself.
        let ages = [&one, &other].map(|parent| {
            let age = int(parent, "Age", 0);
            (age, sooner(age, pace - PLAIN_PACE))
        });
        for (parent, (age, sooner)) in [first, second].into_iter().zip(ages) {
            if sooner != age {
                parent.merge_nbt(host, Compound::from([("Age".into(), Tag::Int(sooner))]));
            }
        }
        let rest = ages[0].1.max(ages[1].1);
        if rest > 0 {
            return Status::Resting(rested(rest));
        }
        let Some(room) = (FOOD_SLOTS..SLOTS).find(|&slot| items[slot].is_none()) else {
            return Status::Full;
        };
        let larder: Vec<(u32, u32)> = items[..FOOD_SLOTS]
            .iter()
            .map(|slot| match slot {
                Some(stack) => (self.foods.points(stack.item()), stack.count()),
                None => (0, 0),
            })
            .collect();
        let Some(eaten) = take(&larder, MEAL) else {
            return Status::Hungry;
        };
        // The level's own dice, only looked at.
        let dice = level.random(host).map_or(0, |dice| dice.state());
        let parent = if (dice >> 40) & 1 == 0 { &one } else { &other };
        let Ok(baby) = crate::boxed(host, newborn(parent)) else {
            return Status::Full;
        };
        items[room] = Some(baby);
        shrink(items, &eaten);
        for parent in [first, second] {
            parent.merge_nbt(host, Compound::from([("Age".into(), Tag::Int(REST))]));
            parent.broadcast_event(host, HEARTS);
        }
        if let Some(at) = first.position(host).filter(|_| !silent) {
            crate::play(host, level, "minecraft:entity.villager.celebrate", at);
        }
        Status::Bred(rested(REST))
    }
}

/// A parent's age after `ticks` more of rest. A baby's stays.
fn sooner(age: i32, ticks: i32) -> i32 {
    if age > 0 { (age - ticks).max(0) } else { age }
}

/// A baby from the same kind of village as `parent`.
fn newborn(parent: &Compound) -> Compound {
    let village = match field(parent, "VillagerData") {
        Some(Tag::Compound(data)) => field(data, "type").cloned(),
        _ => None,
    };
    let data = Compound::from([
        (
            "type".into(),
            village.unwrap_or_else(|| text("minecraft:plains")),
        ),
        ("profession".into(), text("minecraft:none")),
        ("level".into(), Tag::Int(1)),
    ]);
    Compound::from([
        ("VillagerData".into(), Tag::Compound(data)),
        ("Age".into(), Tag::Int(NEWBORN)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::NeedsTwo), Some(("needs_two", 0)));
        assert_eq!(read(Status::Resting(21)), Some(("resting", 2)));
        assert_eq!(read(Status::Bred(REST)), Some(("resting", 300)));
        assert_eq!(Status::read(&[]), None);
    }

    #[test]
    fn rest_ends_at_zero() {
        assert_eq!(sooner(6000, 60), 5940);
        assert_eq!(sooner(30, 60), 0);
        assert_eq!(sooner(0, 60), 0);
        assert_eq!(sooner(-100, 60), -100);
    }

    #[test]
    fn a_newborn_takes_the_village_and_nothing_else() {
        let data = Compound::from([
            ("type".into(), text("minecraft:snow")),
            ("profession".into(), text("minecraft:farmer")),
            ("level".into(), Tag::Int(5)),
        ]);
        let parent = Compound::from([
            ("VillagerData".into(), Tag::Compound(data)),
            ("Offers".into(), Tag::Compound(Compound::new())),
        ]);
        let baby = newborn(&parent);
        assert!(crate::rules::is_baby(&baby));
        assert!(!crate::rules::is_employed(&baby));
        assert_eq!(field(&baby, "Offers"), None);
        let Some(Tag::Compound(data)) = field(&baby, "VillagerData") else {
            panic!("no villager data");
        };
        assert_eq!(field(data, "type"), Some(&text("minecraft:snow")));
    }
}
