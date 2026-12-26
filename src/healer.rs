//! The healer: a zombie bites the villager facing it, and a potion and an apple cure it again.
//!
//! As in the open, a cured villager gives a discount for good to whoever had it cured: here, the
//! player who moved it in. While it is ill a zombie villager stands in its place, only to be seen:
//! the block keeps the villager itself, so that nothing of it gets lost.
//!
//! It holds splash potions of weakness in five slots and golden apples in five more. Hoppers put
//! both in through the top and the sides. Two more slots are for upgrades.
use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    CanPlaceItemEvent, ClientHost, EntityRef, Host, ItemKey, ItemStack, LevelRef, MenuContainer,
    MenuPart, MenuSlotRulesEvent, ModContainer, PlayerRef, Registrar, Screen, ScreenDrawEvent,
    ScreenEvent, ScreenTooltipEvent, ServerHost,
};

use crate::guest::Guest;
use crate::housing::{self, Home, hush};
use crate::nbt::{Compound, Tag, field, text};
use crate::screen::{self, ROW};
use crate::slots::shrink;
use crate::stock::int;
use crate::upgrades::{Installed, Kind, PERIOD, PLAIN_PACE, Upgrades, wait};

const MENU: &str = "villagers_in_a_box:healer";
/// A cure takes 3 to 5 minutes, as in the open.
const CURE: i32 = 3600;
const CURE_SPREAD: u64 = 2401;
/// How long past the end of a cure the block waits for a zombie villager it can't find. Its chunk
/// may have only just loaded.
const PATIENCE: i32 = 200;
/// Longer than any cure, so that the game never ends one by itself.
const GAME_CURE: i32 = 1_000_000;

/// What a cured villager thinks of who cured it: the game's kinds of gossip, with what a cure adds
/// and the most there can be.
const MAJOR: &str = "major_positive";
const MINOR: &str = "minor_positive";
const GRATITUDE: [(&str, i32, i32); 2] = [(MAJOR, 20, 20), (MINOR, 25, 25)];

/// Saved: the villager being cured, the ticks left, those of the whole cure, and who moved it in.
const PATIENT: &str = "Patient";
const LEFT: &str = "Left";
const WHOLE: &str = "Whole";
const CURER: &str = "Curer";

/// The entity event that plays the sound of a cure starting.
const CURE_STARTS: u8 = 16;
/// The entity event that shows green sparks over a villager.
pub const HAPPY: u8 = 14;

pub fn register(r: &mut dyn Registrar) {
    let villager_box = r.item_key(crate::ITEM);
    let block = r.block_key(Home::Healer.block());
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    crate::captive::register(r, Home::Healer);
    let kind = r.block_entity_type("healer").blocks(&["healer"]).build();
    let supplies = Supplies {
        potions: ["minecraft:splash_potion", "minecraft:lingering_potion"].map(|id| r.item_key(id)),
        apple: r.item_key("minecraft:golden_apple"),
    };
    let upgrades = Upgrades::register(r, MENU, 2 * ROW, &[Kind::Silence, Kind::Speed]);
    r.block_entity_part(&kind, Healer { supplies, upgrades })
        .expect("the healer is this mod's block entity type");
    r.menu_part(MENU, SuppliesOnly { supplies, upgrades });
    let all: Vec<usize> = (0..2 * ROW).collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| if face == 0 { Vec::new() } else { all.clone() });
    r.block_container(
        &block,
        ModContainer {
            slots: upgrades.slots(),
            faces,
            inputs: all,
            outputs: Vec::new(),
            menu: Some(MENU.into()),
        },
    );
}

/// What a cure takes, one of each: potions in the first row, apples in the second.
#[derive(Clone, Copy)]
struct Supplies {
    potions: [ItemKey; 2],
    apple: ItemKey,
}

impl Supplies {
    fn belongs(&self, slot: usize, stack: &ItemStack) -> bool {
        if slot < ROW {
            self.potions.contains(&stack.item())
                && stack
                    .components()
                    .is_some_and(|components| is_weakness(components.as_nbt()))
        } else {
            stack.item() == self.apple
        }
    }

    /// The first slot from `slots` with something that belongs there.
    fn find(
        &self,
        items: &[Option<ItemStack>],
        mut slots: std::ops::Range<usize>,
    ) -> Option<usize> {
        slots.find(|&slot| {
            items
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|stack| self.belongs(slot, stack))
        })
    }
}

/// Whether a potion with these components gives weakness.
fn is_weakness(components: &Compound) -> bool {
    let potion = match field(components, "minecraft:potion_contents") {
        Some(Tag::Compound(contents)) => field(contents, "potion"),
        short => short,
    };
    matches!(potion, Some(Tag::String(id)) if ["minecraft:weakness", "minecraft:long_weakness"]
        .contains(&id.to_string_lossy().as_str()))
}

struct SuppliesOnly {
    supplies: Supplies,
    upgrades: Upgrades,
}

#[mod_api::horizon_part]
impl MenuPart for SuppliesOnly {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && !self.upgrades.rule(event) {
            event.may_place &= self.supplies.belongs(event.slot, event.stack);
        }
    }
}

struct Healer {
    supplies: Supplies,
    upgrades: Upgrades,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for Healer {}

#[mod_api::horizon_part]
impl BlockEntityPart for Healer {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(self.supplies.belongs(event.slot as usize, event.stack))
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
        let mut nbt = event.entity.nbt.clone();
        let mut items = event.entity.items.clone();
        let upgrades = self.upgrades.installed(&items);
        let status = if field(&nbt, PATIENT).is_some() {
            cure(host, level, event.pos, &mut nbt, upgrades)
        } else {
            self.infect(host, level, event.pos, &mut nbt, &mut items, now)
        };
        let status = match status {
            Status::Curing(work) => Status::Curing(wait(i64::from(work), upgrades.pace) as i32),
            status => status,
        };
        // After it, for whoever has just come in.
        hush(host, level, event.pos, upgrades.silent);
        let mut data = status.data();
        // Cures from before 0.13.1 did not save how long they take.
        let whole = int(&nbt, WHOLE, CURE + CURE_SPREAD as i32 - 1);
        data.push(screen::seconds(wait(i64::from(whole), upgrades.pace)));
        if event.entity.data == data && event.entity.nbt == nbt {
            return;
        }
        event.entity.nbt = nbt;
        event.entity.items = items;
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
        let rows = [self.supplies.potions[0], self.supplies.apple];
        screen::draw(host, event, rows, status);
    }

    /// The pictures beside the rows say what goes in them.
    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        screen::time(host, event, screen::BETWEEN, Status::read(event.data));
        let [x, y] = event.at;
        for (key, top) in ["potion_row", "apple_row"].into_iter().zip(screen::ROWS) {
            if (20.0..36.0).contains(&x) && (top..top + 16.0).contains(&y) {
                let line = host.translate(&format!("container.villagers_in_a_box.{key}"));
                event.lines.extend(line);
            }
        }
    }
}

impl Healer {
    /// Has the zombie bite the villager and starts the cure, if everything is there for it.
    /// Nothing is used up otherwise.
    fn infect(
        &self,
        host: &mut dyn ServerHost,
        level: LevelRef,
        pos: [i32; 3],
        nbt: &mut Compound,
        items: &mut [Option<ItemStack>],
        now: i64,
    ) -> Status {
        let villager = housing::residents(host, level, pos).first().copied();
        let (Some(villager), Some(curer)) = (villager, curer(nbt)) else {
            return Status::NeedsVillager;
        };
        if villager
            .nbt(host)
            .is_some_and(|villager| gossip(&villager, curer, MAJOR) >= GRATITUDE[0].1)
        {
            return Status::Cured;
        }
        if housing::zombie(host, level, pos).is_none() {
            return Status::NeedsZombie;
        }
        let Some(potion) = self.supplies.find(items, 0..ROW) else {
            return Status::NeedsPotion;
        };
        let Some(apple) = self.supplies.find(items, ROW..2 * ROW) else {
            return Status::NeedsApple;
        };
        let Ok(taken) = crate::take(host, villager) else {
            return Status::NeedsVillager;
        };
        let look = ill(&taken.data);
        let Ok(patient) = housing::move_caller_in(host, level, pos, Guest::Patient, look) else {
            taken.put_back(host);
            return Status::NeedsZombie;
        };
        // Both are only sounds.
        if !self.upgrades.installed(items).silent {
            patient.broadcast_event(host, CURE_STARTS);
            crate::play(host, level, "minecraft:entity.zombie.infect", taken.pos);
        }
        let dice = crate::iron_farm::dice(host, level, pos, now);
        let left = CURE + (dice % CURE_SPREAD) as i32;
        nbt.insert(PATIENT.into(), Tag::Compound(taken.data));
        nbt.insert(LEFT.into(), Tag::Int(left));
        nbt.insert(WHOLE.into(), Tag::Int(left));
        let mut used = vec![0; items.len()];
        used[potion] = 1;
        used[apple] = 1;
        shrink(items, &used);
        Status::Curing(left)
    }
}

/// Goes on with a cure. At its end the villager is back.
fn cure(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    nbt: &mut Compound,
    Installed { silent, pace, .. }: Installed,
) -> Status {
    let left = int(nbt, LEFT, 0);
    // Past the end it is only waiting, which an upgrade doesn't change.
    let left = left.saturating_sub(if left > 0 { pace } else { PLAIN_PACE });
    nbt.insert(LEFT.into(), Tag::Int(left));
    let patient = housing::patient(host, level, pos);
    if left > 0 || (patient.is_none() && left > -PATIENCE) {
        return Status::Curing(left.max(0));
    }
    let Some(Tag::Compound(villager)) = field(nbt, PATIENT).cloned() else {
        nbt.remove(&PATIENT.into());
        return Status::NeedsVillager;
    };
    let villager = match curer(nbt) {
        Some(curer) => grateful(villager, curer),
        None => villager,
    };
    // On an error the next look tries again.
    let Ok(cured) = housing::move_caller_in(host, level, pos, Guest::Villager, villager) else {
        return Status::Curing(0);
    };
    if !patient.is_none_or(|patient: EntityRef| patient.discard(host)) {
        cured.discard(host);
        return Status::Curing(0);
    }
    nbt.remove(&PATIENT.into());
    nbt.remove(&LEFT.into());
    nbt.remove(&WHOLE.into());
    cured.broadcast_event(host, HAPPY);
    if let Some(at) = cured.position(host).filter(|_| !silent) {
        crate::play(
            host,
            level,
            "minecraft:entity.zombie_villager.converted",
            at,
        );
    }
    Status::Cured
}

/// Notes who moved a villager in: the one a cure is for.
pub fn remember_curer(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
) {
    if let Some(healer) = host.block_entity(level, pos) {
        let curer = Tag::IntArray(ints(player.uuid()).to_vec());
        let _ = healer.merge_data(host, Compound::from([(CURER.into(), curer)]));
    }
}

/// Drops the villager a broken healer was curing, in a box and as it was before.
pub fn drop_patient(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Result<(), &'static str> {
    let healer = host
        .block_entity(level, pos)
        .and_then(|healer| healer.data(host));
    let Some(Tag::Compound(villager)) = healer.as_ref().and_then(|nbt| field(nbt, PATIENT)) else {
        return Ok(());
    };
    let stack = crate::boxed(host, villager.clone())?;
    if !matches!(level.pop_resource(host, pos, stack), Ok(Some(_))) {
        return Err("failed");
    }
    if let Some(patient) = housing::patient(host, level, pos) {
        patient.discard(host);
    }
    Ok(())
}

/// The zombie villager that stands in for `villager`: its looks and its name.
fn ill(villager: &Compound) -> Compound {
    let mut patient: Compound = ["VillagerData", "CustomName", "CustomNameVisible"]
        .into_iter()
        .filter_map(|key| Some((key.into(), field(villager, key)?.clone())))
        .collect();
    patient.insert("ConversionTime".into(), Tag::Int(GAME_CURE));
    patient
}

/// A player's id as the game saves it.
fn ints(uuid: u128) -> [i32; 4] {
    [96, 64, 32, 0].map(|shift| (uuid >> shift) as u32 as i32)
}

fn curer(nbt: &Compound) -> Option<[i32; 4]> {
    match field(nbt, CURER)? {
        Tag::IntArray(id) => id.as_slice().try_into().ok(),
        _ => None,
    }
}

fn is_gossip(entry: &Tag, about: [i32; 4], kind: &str) -> bool {
    let Tag::Compound(entry) = entry else {
        return false;
    };
    field(entry, "Target") == Some(&Tag::IntArray(about.to_vec()))
        && field(entry, "Type") == Some(&text(kind))
}

/// How much `villager` has of a kind of gossip about a player.
pub fn gossip(villager: &Compound, about: [i32; 4], kind: &str) -> i32 {
    let Some(Tag::List(gossips)) = field(villager, "Gossips") else {
        return 0;
    };
    gossips
        .iter()
        .find(|entry| is_gossip(entry, about, kind))
        .map_or(0, |entry| match entry {
            Tag::Compound(entry) => int(entry, "Value", 0),
            _ => 0,
        })
}

/// `villager` once `curer` has cured it.
fn grateful(mut villager: Compound, curer: [i32; 4]) -> Compound {
    for (kind, more, most) in GRATITUDE {
        let value = (gossip(&villager, curer, kind) + more).min(most);
        let entry = Tag::Compound(Compound::from([
            ("Target".into(), Tag::IntArray(curer.to_vec())),
            ("Type".into(), text(kind)),
            ("Value".into(), Tag::Int(value)),
        ]));
        match villager.get_mut(&"Gossips".into()) {
            Some(Tag::List(gossips)) => {
                gossips.retain(|entry| !is_gossip(entry, curer, kind));
                gossips.push(entry);
            }
            _ => {
                villager.insert("Gossips".into(), Tag::List(vec![entry]));
            }
        }
    }
    villager
}

/// What the healer is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NeedsVillager,
    NeedsZombie,
    NeedsPotion,
    NeedsApple,
    /// Ticks until the villager is well: of work, then as its screen shows them.
    Curing(i32),
    /// Another cure would change nothing.
    Cured,
}

impl Status {
    /// The menu's data slots: which status, and the seconds left.
    fn data(self) -> Vec<i32> {
        match self {
            Self::NeedsVillager => vec![1, 0],
            Self::NeedsZombie => vec![2, 0],
            Self::NeedsPotion => vec![3, 0],
            Self::NeedsApple => vec![4, 0],
            Self::Curing(ticks) => vec![5, (ticks + 19) / 20],
            Self::Cured => vec![6, 0],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_villager",
            2 => "needs_zombie",
            3 => "needs_potion",
            4 => "needs_apple",
            5 => "curing",
            6 => "cured",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: [i32; 4] = [1, -2, 3, -4];
    const OTHER: [i32; 4] = [5, 6, 7, 8];

    #[test]
    fn a_cure_earns_what_the_game_gives_and_no_more() {
        let villager = Compound::from([("Xp".into(), Tag::Int(70))]);
        let once = grateful(villager, ME);
        assert_eq!(gossip(&once, ME, MAJOR), 20);
        assert_eq!(gossip(&once, ME, MINOR), 25);
        assert_eq!(gossip(&once, OTHER, MAJOR), 0);
        assert_eq!(field(&once, "Xp"), Some(&Tag::Int(70)));
        assert_eq!(grateful(once.clone(), ME), once);
        let both = grateful(once, OTHER);
        assert_eq!(gossip(&both, ME, MAJOR), 20);
        assert_eq!(gossip(&both, OTHER, MAJOR), 20);
    }

    #[test]
    fn only_weakness_will_do() {
        let holding = |contents: Tag| {
            is_weakness(&Compound::from([(
                "minecraft:potion_contents".into(),
                contents,
            )]))
        };
        let potion = |id: &str| Tag::Compound(Compound::from([("potion".into(), text(id))]));
        assert!(holding(potion("minecraft:weakness")));
        assert!(holding(potion("minecraft:long_weakness")));
        assert!(holding(text("minecraft:weakness")));
        assert!(!holding(potion("minecraft:poison")));
        assert!(!is_weakness(&Compound::new()));
    }

    #[test]
    fn ids_are_saved_as_the_game_does() {
        let uuid = 0x0000_0001_FFFF_FFFE_0000_0003_FFFF_FFFC;
        assert_eq!(ints(uuid), ME);
        let saved = Compound::from([(CURER.into(), Tag::IntArray(ME.to_vec()))]);
        assert_eq!(curer(&saved), Some(ME));
        assert_eq!(curer(&Compound::new()), None);
    }

    #[test]
    fn the_stand_in_has_the_looks_only() {
        let villager = Compound::from([
            ("VillagerData".into(), Tag::Compound(Compound::new())),
            ("Offers".into(), Tag::Compound(Compound::new())),
        ]);
        let patient = ill(&villager);
        assert!(field(&patient, "VillagerData").is_some());
        assert_eq!(field(&patient, "Offers"), None);
        assert_eq!(
            field(&patient, "ConversionTime"),
            Some(&Tag::Int(GAME_CURE))
        );
    }

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::NeedsVillager), Some(("needs_villager", 0)));
        assert_eq!(read(Status::Curing(3601)), Some(("curing", 181)));
        assert_eq!(read(Status::Cured), Some(("cured", 0)));
        assert_eq!(Status::read(&[]), None);
    }
}
