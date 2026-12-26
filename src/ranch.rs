//! The ranch: a shepherd who shears a sheep whenever its wool has grown back.
//!
//! The sheep is caught with the block's item, comes with the block when it is placed, and goes with
//! the item again when it is broken. Its own data says whether it has wool, so that nothing is
//! gained by breaking the block, and wool that a dispenser's shears take is gone here too.
//!
//! The first slot holds shears, which wear out as in a player's hand; hoppers bring new ones through
//! the top and the sides. Five more hold the wool, and hoppers take it out through the bottom.
use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    CanPlaceItemEvent, ClientHost, EntityRef, Hand, Host, ItemKey, ItemStack, LevelRef,
    MenuContainer, MenuPart, MenuSlotRulesEvent, ModContainer, PlayerRef, Registrar, Screen,
    ScreenDrawEvent, ScreenEvent, ScreenTooltipEvent, ServerHost,
};

use crate::guest::Guest;
use crate::housing::{Home, captive, hush, residents, turn_across};
use crate::nbt::{Compound, Tag, field};
use crate::pay::{self, PAID, Pay};
use crate::screen::{self, ROW};
use crate::slots::store;
use crate::upgrades::{Kind, PERIOD, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:ranch";
const SHEARS: usize = 0;
const WOOL: std::ops::Range<usize> = 1..1 + ROW;
pub const SHEARS_ID: &str = "minecraft:shears";
/// Ticks a shorn sheep on grass takes to have wool again. The game has it start to eat with a chance
/// of 1 in 500 every second tick, 1000 ticks on average, and the meal takes 40.
const REGROWTH: i32 = 1000 + 40;
/// How many times the wool with an efficiency upgrade.
const EFFICIENT: usize = 2;
/// Saved: the ticks the wool has grown.
const GROWTH: &str = "Growth";
/// In the sheep's own data.
const SHEARED: &str = "Sheared";

/// The colours of sheep, in the order of their numbers in the game's data.
const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

pub fn register(r: &mut dyn Registrar) {
    let kinds = &[Kind::Silence, Kind::Speed, Kind::Efficiency];
    let (upgrades, pay) = crate::pay::register(r, MENU, WOOL.end, kinds);
    let shears = r.item_key(SHEARS_ID);
    let ranch = Ranch {
        upgrades,
        pay,
        shears,
        wool: r.item_key("minecraft:white_wool"),
    };
    let block = r.block_key(Home::Ranch.block());
    let villager_box = r.item_key(crate::ITEM);
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    crate::captive::register(r, Home::Ranch);
    let kind = r.block_entity_type("ranch").blocks(&["ranch"]).build();
    r.block_entity_part(&kind, ranch)
        .expect("the ranch is this mod's block entity type");
    r.menu_part(
        MENU,
        ShearsOnly {
            upgrades,
            pay,
            shears,
        },
    );
    let wool: Vec<usize> = WOOL.collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| {
        if face == 0 {
            wool.clone()
        } else {
            vec![SHEARS, pay.slot()]
        }
    });
    r.block_container(
        &block,
        ModContainer {
            slots: pay.slots(),
            faces,
            inputs: vec![SHEARS, pay.slot()],
            outputs: wool,
            menu: Some(MENU.into()),
        },
    );
}

struct ShearsOnly {
    upgrades: Upgrades,
    pay: Pay,
    shears: ItemKey,
}

#[mod_api::horizon_part]
impl MenuPart for ShearsOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main
            || self.pay.rule(event)
            || self.upgrades.rule(event)
        {
            return;
        }
        if event.slot == SHEARS {
            event.may_place &= event.stack.item() == self.shears;
            event.max_stack = 1;
        } else {
            event.may_place = false;
        }
    }
}

struct Ranch {
    upgrades: Upgrades,
    pay: Pay,
    shears: ItemKey,
    /// Only for the picture beside its row.
    wool: ItemKey,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for Ranch {}

#[mod_api::horizon_part]
impl BlockEntityPart for Ranch {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        let is_shears = event.slot as usize == SHEARS && event.stack.item() == self.shears;
        Some(is_shears || self.pay.takes(event))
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
        let shepherd = residents(host, level, event.pos).first().copied();
        let sheep = captive(host, level, event.pos, Guest::Sheep)
            .and_then(|sheep| Some((sheep, sheep.nbt(host)?)));
        let old = match field(&event.entity.nbt, GROWTH) {
            Some(Tag::Int(growth)) => *growth,
            _ => 0,
        };
        let mut items = event.entity.items.clone();
        let before = pay::paid(&event.entity.nbt);
        let mut paid = before;
        let mut works = false;
        let mut growth = 0;
        let mut full = false;
        if let Some((sheep, data)) = &sheep {
            turn_across(host, event.pos, *sheep);
            let shorn = is_shorn(data);
            growth = grown(old, shorn, upgrades.pace);
            // The wool grows for nothing. The shepherd is paid once there is a sheep and shears, but
            // not to wait for room.
            let ready = growth >= REGROWTH;
            let room = items[WOOL].iter().any(|slot| {
                slot.as_ref()
                    .is_none_or(|stack| Some(stack.count()) < host.max_stack_size(stack.item()))
            });
            full = ready && !room;
            if let Some(shepherd) = shepherd.filter(|_| items[SHEARS].is_some())
                && (paid > 0 || !full)
            {
                let silent = upgrades.silent;
                works = self
                    .pay
                    .works(host, level, shepherd, &mut items, &mut paid, silent);
            }
            if ready && works {
                let more = if upgrades.efficient { EFFICIENT } else { 1 };
                if shear(host, level, event.pos, *sheep, data, &mut items, more) {
                    growth -= REGROWTH;
                    if !upgrades.silent {
                        let middle = event.pos.map(|at| f64::from(at) + 0.5);
                        crate::play(host, level, "minecraft:entity.sheep.shear", middle);
                        if items[SHEARS].is_none() {
                            crate::play(host, level, "minecraft:entity.item.break", middle);
                        }
                    }
                } else {
                    full = true;
                }
            }
            growth = growth.min(REGROWTH);
            // Its looks follow: with wool only while nobody can shear it.
            if shorn != (growth < REGROWTH) {
                let looks = Tag::Byte(i8::from(!shorn));
                sheep.merge_nbt(host, Compound::from([(SHEARED.into(), looks)]));
            }
        }
        let status = if shepherd.is_none() {
            Status::NeedsShepherd
        } else if sheep.is_none() {
            Status::NeedsSheep
        } else if items[SHEARS].is_none() {
            Status::NeedsShears
        } else if full {
            Status::Full
        } else if !works {
            Status::NeedsPay
        } else {
            Status::Growing(wait(i64::from(REGROWTH - growth), upgrades.pace))
        };
        let mut data = status.data();
        data.push(screen::seconds(wait(i64::from(REGROWTH), upgrades.pace)));
        data.push(screen::seconds(i64::from(paid)));
        let left = pay::spent(paid);
        if event.entity.data == data && growth == old && left == before {
            return;
        }
        event.entity.nbt.insert(GROWTH.into(), Tag::Int(growth));
        event.entity.nbt.insert(PAID.into(), Tag::Int(left));
        event.entity.items = items;
        event.entity.data = data;
        *event.reply = BlockEntityTickReply::Changed;
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        let mut screen =
            screen::layout(&[screen::ROWS[1]], self.upgrades.count(), screen::INVENTORY);
        screen.slots.insert(SHEARS, Some(SHEARS_AT));
        self.pay.place(&mut screen);
        Some(screen)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let status = Status::read(event.data);
        screen::draw(host, event, [self.shears, self.wool], status);
        self.pay.draw(event);
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        self.pay.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
    }
}

/// The corner of the shears' slot: the first of its row.
const SHEARS_AT: [f32; 2] = [44.0, screen::ROWS[0]];

/// The growth of a sheep's wool after a look. One that has its wool needs no more, and one whose wool
/// was taken by others starts again.
fn grown(old: i32, shorn: bool, pace: i32) -> i32 {
    match (shorn, old >= REGROWTH) {
        (false, _) => REGROWTH,
        (true, true) => 0,
        (true, false) => old + pace,
    }
}

fn is_shorn(sheep: &Compound) -> bool {
    matches!(field(sheep, SHEARED), Some(Tag::Byte(shorn)) if *shorn != 0)
}

/// The colour of a sheep. None for what is no sheep.
pub fn color(sheep: &Compound) -> Option<&'static str> {
    match field(sheep, "Color")? {
        Tag::Byte(color) => COLORS.get(usize::try_from(*color).ok()?).copied(),
        _ => None,
    }
}

/// Puts what the game gives for shearing `sheep`, `more` times over, in the slots, and wears the
/// shears by one. False, and nothing changes, if it does not fit.
fn shear(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    sheep: EntityRef,
    data: &Compound,
    items: &mut [Option<ItemStack>],
    more: usize,
) -> bool {
    let Some(shears) = items[SHEARS].clone() else {
        return false;
    };
    let table = format!(
        "minecraft:shearing/sheep/{}",
        color(data).unwrap_or(COLORS[0])
    );
    let middle = pos.map(|at| f64::from(at) + 0.5);
    let mut with_wool = items.to_vec();
    for _ in 0..more {
        let Ok(Some(wool)) = level.roll_loot(host, &table, middle, Some(&shears), Some(sheep))
        else {
            return false;
        };
        if !wool
            .iter()
            .all(|stack| store(host, &mut with_wool[WOOL], stack))
        {
            return false;
        }
    }
    let Ok(worn) = shears.hurt_and_break(host, level, 1, None) else {
        return false;
    };
    with_wool[SHEARS] = worn;
    items.clone_from_slice(&with_wool);
    true
}

/// Dyes the sheep of the ranch at `pos` with the dye `player` clicked with. The game dyes no shorn
/// sheep, but one in here nearly always is. None when the click is for something else, or the sheep
/// has that colour.
pub fn dye(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    let number = dye_number(&held.item().id(host))?;
    if Home::at(host, level, pos) != Some(Home::Ranch) || !crate::may_act(host, player) {
        return None;
    }
    let sheep = captive(host, level, pos, Guest::Sheep)?;
    if color(&sheep.nbt(host)?) == Some(COLORS[number]) {
        return None;
    }
    let slot = crate::held_slot(host, player, Hand::Main)?;
    let dyed = Compound::from([("Color".into(), Tag::Byte(number as i8))]);
    if !sheep.merge_nbt(host, dyed) {
        return Some(Err("failed"));
    }
    // As with any item, a creative player keeps it.
    if player.has_infinite_materials(host) != Some(true) {
        let _ = player.set_inventory_slot(host, slot, held.clone().shrink(1));
    }
    let middle = pos.map(|at| f64::from(at) + 0.5);
    crate::play(host, level, "minecraft:item.dye.use", middle);
    Some(Ok(()))
}

/// The number of the colour a dye gives. None for what is no dye of the game's.
fn dye_number(id: &str) -> Option<usize> {
    let name = id.strip_prefix("minecraft:")?.strip_suffix("_dye")?;
    COLORS.iter().position(|&color| color == name)
}

/// What the ranch is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsShepherd,
    NeedsSheep,
    NeedsShears,
    NeedsPay,
    Full,
    /// Ticks until the wool has grown.
    Growing(i64),
}

impl Status {
    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsShepherd => vec![1, 0],
            Self::NeedsSheep => vec![2, 0],
            Self::NeedsShears => vec![3, 0],
            Self::Full => vec![4, 0],
            Self::NeedsPay => vec![6, 0],
            Self::Growing(ticks) => vec![5, screen::seconds(ticks)],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_shepherd",
            2 => "needs_sheep",
            3 => "needs_shears",
            4 => "wool_full",
            5 => "next_wool",
            6 => "needs_pay",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wool_grows_only_on_a_shorn_sheep() {
        assert_eq!(grown(0, false, 20), REGROWTH, "it came with its wool");
        assert_eq!(grown(0, true, 20), 20);
        assert_eq!(grown(REGROWTH, true, 20), 0, "a dispenser took it");
        let looks = (1..).scan(0, |growth, look| {
            *growth = grown(*growth, true, 20);
            Some((look, *growth))
        });
        let ready = looks
            .take(100)
            .find(|&(_, growth)| growth >= REGROWTH)
            .map(|(look, _)| look);
        assert_eq!(ready, Some(REGROWTH / 20));
    }

    #[test]
    fn a_sheep_tells_its_colour_and_wool() {
        let sheep = |color: i8, shorn: i8| {
            Compound::from([
                ("Color".into(), Tag::Byte(color)),
                (SHEARED.into(), Tag::Byte(shorn)),
            ])
        };
        assert_eq!(color(&sheep(0, 0)), Some("white"));
        assert_eq!(color(&sheep(15, 0)), Some("black"));
        assert_eq!(color(&sheep(16, 0)), None);
        assert_eq!(color(&Compound::new()), None);
        assert!(is_shorn(&sheep(0, 1)) && !is_shorn(&sheep(0, 0)));
        assert!(!is_shorn(&Compound::new()));
    }

    #[test]
    fn dyes_have_the_numbers_of_their_colours() {
        assert_eq!(dye_number("minecraft:white_dye"), Some(0));
        assert_eq!(dye_number("minecraft:light_gray_dye"), Some(8));
        assert_eq!(dye_number("minecraft:black_dye"), Some(15));
        assert_eq!(dye_number("minecraft:white_wool"), None);
        assert_eq!(dye_number("other:white_dye"), None);
    }

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::NeedsShepherd), Some(("needs_shepherd", 0)));
        assert_eq!(read(Status::NeedsSheep), Some(("needs_sheep", 0)));
        assert_eq!(read(Status::NeedsShears), Some(("needs_shears", 0)));
        assert_eq!(read(Status::Full), Some(("wool_full", 0)));
        assert_eq!(read(Status::NeedsPay), Some(("needs_pay", 0)));
        assert_eq!(read(Status::Growing(1040)), Some(("next_wool", 52)));
        assert_eq!(Status::read(&[]), None);
    }
}
