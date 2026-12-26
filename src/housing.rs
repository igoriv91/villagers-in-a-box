//! Blocks a boxed villager can live in.
//!
//! The villager inside (or the zombie of an iron farm) is a real one, shrunk and without AI, so a click on it does what the game
//! does for any villager. The world saves it like any other mob; the block itself stores nothing.
use std::sync::{Mutex, PoisonError};

use mod_api::{
    BlockPart, CanEntityDestroyEvent, EntityRef, Host, LevelRef, OnDestroyedByPlayerEvent,
    PistonPushReactionEvent, PlayerRef, PushReaction, ServerHost, Text,
};

use crate::guest::Guest;
use crate::nbt::{Compound, Tag, field, text};

/// Marks a villager that lives in one of the mod's blocks.
const HOUSED: &str = "villagers_in_a_box.housed";
/// Marks one of them that a silence upgrade keeps from making sounds.
const HUSHED: &str = "villagers_in_a_box.hushed";
const SCALE: &str = "minecraft:scale";
/// How long a mob burns, as a part of the usual time. The undead catch fire in daylight.
const BURNING: &str = "minecraft:burning_time";
/// 1.95 blocks tall times this fits between the block's base and roof.
pub const HOUSED_SCALE: f64 = 0.38;
/// The game draws villagers at 15/16 of their model, but zombie villagers at all of it.
const PATIENT_SCALE: f64 = HOUSED_SCALE * 0.9375;
/// Top of the block's base.
pub const FLOOR: f64 = 0.1875;

const TICKS_A_MINUTE: i64 = 1200;
/// Villagers closer than this stand in the same spot.
const SAME_SPOT: f64 = 0.1;
/// How far from the middle a villager and a zombie face each other: the zombie's arms, some 0.27
/// long, end short of the villager's nose, and both backs stay inside the block.
const FACE_TO_FACE: f64 = 0.27;
/// How far behind the middle a trader or farmer stands, to leave room for its workstation or crops:
/// the arms, some 0.15 long, end short of it, and the widest hat stays inside the block.
const BEHIND_COUNTER: f64 = 0.2225;
/// Where a sheep stands, along x and z: across, before the shepherd, looking north. It is longer than
/// a zombie, and its nose is further from its middle than its tail.
const SHEEP_ACROSS: Spot = Spot {
    from_middle: [0.2, 0.05],
    yaw: 180.0,
};
/// Which way a villager and the captive with it look: east and west, in every block.
const CALLER_YAW: f32 = -90.0;
const CAPTIVE_YAW: f32 = 90.0;

/// A block villagers live in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Home {
    /// One adult, to trade with. Its workstation gives it a profession.
    TradingPost,
    /// Two adults, to feed.
    Nursery,
    /// One villager with a profession, to trade on its own.
    MarketStall,
    /// One adult, to call iron golems.
    IronFarm,
    /// One adult, to infect and cure.
    Healer,
    /// One farmer, to tend a crop.
    CropFarm,
    /// One shepherd, to shear a sheep.
    Ranch,
    /// One farmer, to bake bread.
    Bakery,
    /// One fisherman, to fish.
    Fishery,
}

impl Home {
    pub const ALL: [Self; 9] = [
        Self::TradingPost,
        Self::Nursery,
        Self::MarketStall,
        Self::IronFarm,
        Self::Healer,
        Self::CropFarm,
        Self::Ranch,
        Self::Bakery,
        Self::Fishery,
    ];

    pub fn block(self) -> &'static str {
        match self {
            Self::TradingPost => "villagers_in_a_box:trading_post",
            Self::Nursery => "villagers_in_a_box:nursery",
            Self::MarketStall => "villagers_in_a_box:market_stall",
            Self::IronFarm => "villagers_in_a_box:iron_farm",
            Self::Healer => "villagers_in_a_box:healer",
            Self::CropFarm => "villagers_in_a_box:crop_farm",
            Self::Ranch => "villagers_in_a_box:ranch",
            Self::Bakery => "villagers_in_a_box:bakery",
            Self::Fishery => "villagers_in_a_box:fishery",
        }
    }

    /// The mob it keeps with its villager, caught with the block's item.
    pub fn captive(self) -> Option<Guest> {
        match self {
            Self::IronFarm | Self::Healer => Some(Guest::Zombie),
            Self::Ranch => Some(Guest::Sheep),
            _ => None,
        }
    }

    /// Where its villagers stand and look, when the first one looks along `yaw`. As many as it
    /// has room for.
    fn spots(self, yaw: f32) -> Vec<Spot> {
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        let beside = |aside: f64| Spot {
            from_middle: [aside * cos, aside * sin],
            yaw,
        };
        match self {
            Self::TradingPost | Self::CropFarm | Self::Bakery | Self::Fishery => {
                vec![Spot::behind(BEHIND_COUNTER, yaw)]
            }
            Self::MarketStall => vec![beside(0.0)],
            Self::Nursery => vec![beside(0.22), beside(-0.22)],
            Self::IronFarm | Self::Healer | Self::Ranch => {
                vec![Spot::looking_in(CALLER_YAW)]
            }
        }
    }

    /// Whether a click on it, or on who lives in it, opens a screen of the mod's.
    pub fn has_screen(self) -> bool {
        self != Self::TradingPost
    }

    fn room(self) -> usize {
        self.spots(0.0).len()
    }

    pub fn at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Self> {
        let block = level.block(host, pos)?;
        let id = block.id(host);
        Self::ALL.into_iter().find(|home| home.block() == id)
    }

    /// Whether this villager may move in with `residents` others.
    fn admits(self, villager: &Compound, residents: usize) -> Result<(), &'static str> {
        match self {
            _ if residents < self.room() => self.accepts(villager),
            Self::Nursery => Err("nursery_full"),
            Self::IronFarm => Err("farm_full"),
            _ => Err("occupied"),
        }
    }

    fn accepts(self, villager: &Compound) -> Result<(), &'static str> {
        let baby = crate::rules::is_baby(villager);
        match self {
            Self::TradingPost if crate::rules::is_nitwit(villager) => Err("nitwit"),
            Self::MarketStall if baby || !crate::rules::is_employed(villager) => Err("no_trades"),
            Self::TradingPost | Self::Nursery | Self::IronFarm | Self::Healer if baby => {
                Err("adults_only")
            }
            Self::CropFarm | Self::Ranch | Self::Bakery | Self::Fishery if baby => {
                Err("adults_only")
            }
            Self::CropFarm | Self::Bakery
                if crate::rules::profession(villager).as_deref() != Some("minecraft:farmer") =>
            {
                Err("farmers_only")
            }
            Self::Ranch
                if crate::rules::profession(villager).as_deref() != Some("minecraft:shepherd") =>
            {
                Err("shepherds_only")
            }
            Self::Fishery
                if crate::rules::profession(villager).as_deref() != Some("minecraft:fisherman") =>
            {
                Err("fishermen_only")
            }
            _ => Ok(()),
        }
    }
}

/// Where a villager stands in its block, and which way it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    /// Steps along x and z.
    from_middle: [f64; 2],
    yaw: f32,
}

impl Spot {
    /// Off the middle, looking along `yaw` through it.
    fn looking_in(yaw: f32) -> Self {
        Self::behind(FACE_TO_FACE, yaw)
    }

    /// So far behind the middle, looking along `yaw` through it.
    fn behind(far: f64, yaw: f32) -> Self {
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        Self {
            from_middle: [far * sin, -far * cos],
            yaw,
        }
    }
}

/// What every home does as a block.
pub struct Housing;

#[mod_api::horizon_part]
impl BlockPart for Housing {
    /// The wither and the dragon leave a block alone while somebody lives in it. An empty one is no
    /// shield against them.
    fn can_entity_destroy(
        &self,
        host: &dyn Host,
        event: &mut CanEntityDestroyEvent,
    ) -> Option<bool> {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        is_lived_in(host, pos).then_some(false)
    }

    /// Breaking the block drops its villagers in boxes. It stays while someone is trading.
    fn on_destroyed_by_player(
        &self,
        host: &mut dyn ServerHost,
        event: &mut OnDestroyedByPlayerEvent<'_>,
    ) -> Option<bool> {
        let player = host.player(event.player)?;
        let level = player.entity().level(host)?;
        let residents = residents(host, level, event.pos);
        let result = if residents.iter().any(|&villager| is_trading(host, villager)) {
            Err("busy")
        } else {
            residents
                .into_iter()
                .try_for_each(|villager| drop_boxed(host, level, event.pos, villager))
                .and_then(|()| crate::captive::drop_with_captive(host, level, event.pos))
                // Last: once it has dropped, the block must go.
                .and_then(|()| crate::healer::drop_patient(host, level, event.pos))
        };
        if let Err(reason) = result {
            let _ = player.tell(host, crate::message(reason));
            return Some(false);
        }
        None
    }

    /// A piston would leave the villagers behind.
    fn piston_push_reaction(&self, _: &mut PistonPushReactionEvent) -> Option<PushReaction> {
        Some(PushReaction::Immoveable)
    }
}

/// Lets out whoever still stands where a player's break has just taken a block away. Without AI
/// they would hang in the air.
pub fn let_out_left_behind(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    for guest in Guest::ALL {
        for entity in guests(host, level, pos, guest) {
            let Ok(taken) = crate::take(host, entity) else {
                continue;
            };
            let out = guest.spawn(host, level, taken.pos, taken.data.clone());
            if out.is_none() {
                taken.put_back(host);
            }
        }
    }
}

fn drop_boxed(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    villager: EntityRef,
) -> Result<(), &'static str> {
    let taken = crate::take(host, villager)?;
    let dropped = crate::boxed(host, taken.data.clone())
        .is_ok_and(|stack| matches!(level.pop_resource(host, pos, stack), Ok(Some(_))));
    if !dropped {
        taken.put_back(host);
        return Err("failed");
    }
    Ok(())
}

pub fn is_housed(host: &dyn Host, villager: EntityRef) -> bool {
    villager
        .tags(host)
        .is_some_and(|tags| tags.iter().any(|tag| tag == HOUSED))
}

/// The size (width, height and eye height) of a mob that lives in a block, given the one the game
/// has for it. The server's game leaves `minecraft:scale` out, so there the mob would stick out of
/// the block and keep the one above from being built on. A size with the scale in it stays.
pub fn shrunk(size: [f32; 3]) -> [f32; 3] {
    let room = (1.0 - FLOOR) as f32;
    if size[1] > room {
        size.map(|side| side * HOUSED_SCALE as f32)
    } else {
        size
    }
}

/// Whether `entity` stands in one of the mod's blocks. While mobs tick, the game may know no more
/// of another mob than where it is, so this doesn't ask for the tag.
pub fn is_sheltered(host: &dyn Host, entity: EntityRef) -> bool {
    entity.position(host).is_some_and(|at| is_home(host, at))
}

/// Whether `at` is in one of the mod's blocks for mobs.
pub fn is_home(host: &dyn Host, at: [f64; 3]) -> bool {
    host.level(host.dimension())
        .is_some_and(|level| Home::at(host, level, at.map(|at| at.floor() as i32)).is_some())
}

/// How far from a bed the game looks for monsters.
const NEAR_BED: [f64; 3] = [8.0, 5.0, 8.0];
/// The game's `Enemy`s that are no `Monster`s: they keep nobody awake.
const HARMLESS_TO_SLEEP: [&str; 7] = [
    "minecraft:slime",
    "minecraft:magma_cube",
    "minecraft:ghast",
    "minecraft:phantom",
    "minecraft:shulker",
    "minecraft:hoglin",
    "minecraft:ender_dragon",
];

/// Whether the monsters near the bed at `pos` all live in the mod's blocks.
pub fn only_housed_near(host: &dyn Host, pos: [i32; 3]) -> bool {
    let [x, y, z] = pos.map(f64::from);
    let bed = [x + 0.5, y, z + 0.5];
    let corner = |side: f64| std::array::from_fn(|axis| bed[axis] + side * NEAR_BED[axis]);
    let Some(near) = host
        .level(host.dimension())
        .and_then(|level| level.entities_in(host, corner(-1.0), corner(1.0)))
    else {
        return false;
    };
    let mut housed = false;
    for entity in near {
        // One the game can't tell the kind of may be a monster.
        let Some(kind) = entity.kind(host).map(|kind| kind.id(host)) else {
            return false;
        };
        if !host.entity_type_is_enemy(&kind) || HARMLESS_TO_SLEEP.contains(&kind.as_str()) {
            continue;
        }
        if Guest::of_kind(&kind).is_none() || !is_sheltered(host, entity) {
            return false;
        }
        housed = true;
    }
    housed
}

/// The blocks somebody lives in, and the time of the last look at them. While a mob ticks the game
/// tells of no other, so `can_entity_destroy` can't look for itself.
static LIVED_IN: Mutex<Vec<(LevelRef, [i32; 3], i64)>> = Mutex::new(Vec::new());
/// Ticks between two looks, and how long what one saw holds.
const LOOK: i64 = 10;
const HOLDS: i64 = 2 * LOOK;

/// Whether what was seen at `seen` still holds. A world with another clock may have been opened since.
fn holds(seen: i64, now: i64) -> bool {
    (0..=HOLDS).contains(&(now - seen))
}

/// Remembers, now and then, that a mob at `at` lives in one of the mod's blocks.
pub fn remember(host: &dyn Host, at: [f64; 3]) {
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let Some(now) = level.game_time(host).filter(|now| now % LOOK == 0) else {
        return;
    };
    if !is_home(host, at) {
        return;
    }
    let pos = at.map(|at| at.floor() as i32);
    let mut lived_in = LIVED_IN.lock().unwrap_or_else(PoisonError::into_inner);
    lived_in.retain(|&(there, block, seen)| holds(seen, now) && (there, block) != (level, pos));
    lived_in.push((level, pos, now));
}

/// Whether somebody lives in the block at `pos`.
fn is_lived_in(host: &dyn Host, pos: [i32; 3]) -> bool {
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    let Some(now) = level.game_time(host) else {
        return false;
    };
    let lived_in = LIVED_IN.lock().unwrap_or_else(PoisonError::into_inner);
    lived_in
        .iter()
        .any(|&(there, block, seen)| (there, block) == (level, pos) && holds(seen, now))
}

/// The villagers in the home at `pos`.
pub fn residents(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Vec<EntityRef> {
    guests(host, level, pos, Guest::Villager)
}

/// The zombie in the block at `pos`.
pub fn zombie(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<EntityRef> {
    captive(host, level, pos, Guest::Zombie)
}

/// The mob of this kind in the block at `pos`.
pub fn captive(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    guest: Guest,
) -> Option<EntityRef> {
    guests(host, level, pos, guest).first().copied()
}

/// The villager being cured at `pos`, as the zombie villager it is meanwhile.
pub fn patient(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<EntityRef> {
    guests(host, level, pos, Guest::Patient).first().copied()
}

/// Silences the mobs in the block at `pos`, or gives them back their voice. One that was silent
/// before it moved in stays so.
pub fn hush(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], silent: bool) {
    for guest in Guest::ALL {
        for mob in guests(host, level, pos, guest) {
            if silent {
                if mob.is_silent(host) == Some(false) && mob.set_silent(host, true) {
                    mob.add_tag(host, HUSHED);
                }
            } else if mob.remove_tag(host, HUSHED) {
                mob.set_silent(host, false);
            }
        }
    }
}

fn guests(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3], guest: Guest) -> Vec<EntityRef> {
    let min = pos.map(f64::from);
    level
        .entities_in(host, min, min.map(|at| at + 1.0))
        .unwrap_or_default()
        .into_iter()
        .filter(|&entity| Guest::of(host, entity) == Some(guest) && is_housed(host, entity))
        .collect()
}

pub fn is_trading(host: &dyn ServerHost, villager: EntityRef) -> bool {
    host.merchant(villager)
        .is_some_and(|merchant| merchant.trading_player(host).is_some())
}

/// Tells `player` a wait of `ticks`, in whole minutes, in the message `key`.
pub fn tell_wait(host: &mut dyn ServerHost, player: PlayerRef, key: &str, ticks: i64) {
    let minutes = (ticks + TICKS_A_MINUTE - 1) / TICKS_A_MINUTE;
    let text = Text::translate(
        format!("item.villagers_in_a_box.{key}"),
        vec![Text::literal(minutes.to_string())],
    );
    let _ = player.tell(host, text);
}

/// Puts a villager in a free spot of the home at `pos`. The first one faces `player`, unless the
/// home has its own way to look.
pub fn move_in(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
    home: Home,
    data: Compound,
) -> Result<EntityRef, &'static str> {
    let [x, y, z] = pos.map(f64::from);
    let middle = [x + 0.5, y + FLOOR, z + 0.5];
    let residents = residents(host, level, pos);
    let patients = usize::from(patient(host, level, pos).is_some());
    home.admits(&data, residents.len() + patients)?;
    let yaw = match residents.first() {
        Some(first) => first.rotation(host),
        None => player.entity().rotation(host),
    };
    let yaw = yaw.ok_or("failed")?[0];
    let yaw = if residents.is_empty() {
        facing(yaw)
    } else {
        yaw
    };
    let taken: Vec<[f64; 3]> = residents
        .iter()
        .filter_map(|villager| villager.position(host))
        .collect();
    let Spot {
        from_middle: [aside, ahead],
        yaw,
    } = free_spot(home, middle, yaw, &taken).ok_or("failed")?;
    let at = [middle[0] + aside, middle[1], middle[2] + ahead];
    settle(host, level, at, yaw, Guest::Villager, data)
}

/// Puts a villager, or what it is while being cured, face to face with the zombie at `pos`.
pub fn move_caller_in(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    guest: Guest,
    data: Compound,
) -> Result<EntityRef, &'static str> {
    let spot = Spot::looking_in(CALLER_YAW);
    stand(host, level, pos, spot, guest, data)
}

/// Puts a zombie or a sheep in the block at `pos`, before the villager.
pub fn move_captive_in(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    guest: Guest,
    data: Compound,
) -> Result<EntityRef, &'static str> {
    stand(host, level, pos, captive_spot(guest), guest, data)
}

fn captive_spot(guest: Guest) -> Spot {
    match guest {
        Guest::Sheep => SHEEP_ACROSS,
        _ => Spot::looking_in(CAPTIVE_YAW),
    }
}

/// Has the sheep at `pos` stand across. One from before 0.16.1 faces the shepherd.
pub fn turn_across(host: &mut dyn ServerHost, pos: [i32; 3], sheep: EntityRef) {
    let Spot {
        from_middle: [aside, ahead],
        yaw,
    } = SHEEP_ACROSS;
    let [x, y, z] = pos.map(f64::from);
    let to = [x + 0.5 + aside, y + FLOOR, z + 0.5 + ahead];
    let near = |at: [f64; 3]| (at[0] - to[0]).hypot(at[2] - to[2]) < 1e-3;
    if !sheep.position(host).is_some_and(near) {
        sheep.teleport_to(host, to, None);
        turn(host, sheep, yaw);
    }
}

/// Without AI the body turns to the head, and the head stays where it spawned.
fn turn(host: &mut dyn ServerHost, mob: EntityRef, yaw: f32) {
    mob.set_rotation(host, yaw, 0.0);
    mob.set_head_yaw(host, yaw);
    let _ = mob.set_body_yaw(host, yaw);
}

fn stand(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    spot: Spot,
    guest: Guest,
    data: Compound,
) -> Result<EntityRef, &'static str> {
    let [x, y, z] = pos.map(f64::from);
    let Spot {
        from_middle: [aside, ahead],
        yaw,
    } = spot;
    let at = [x + 0.5 + aside, y + FLOOR, z + 0.5 + ahead];
    settle(host, level, at, yaw, guest, data)
}

fn settle(
    host: &mut dyn ServerHost,
    level: LevelRef,
    at: [f64; 3],
    yaw: f32,
    guest: Guest,
    data: Compound,
) -> Result<EntityRef, &'static str> {
    let villager = guest
        .spawn(host, level, at, housed(guest, data))
        .ok_or("failed")?;
    turn(host, villager, yaw);
    // The game may have asked for its size before it was marked as living here.
    villager.refresh_dimensions(host);
    Ok(villager)
}

/// The first spot in `home` that nobody stands in.
fn free_spot(home: Home, middle: [f64; 3], yaw: f32, taken: &[[f64; 3]]) -> Option<Spot> {
    home.spots(yaw).into_iter().find(|spot| {
        let [x, z] = spot.from_middle;
        let near = |at: &[f64; 3]| (at[0] - middle[0] - x).hypot(at[2] - middle[2] - z) < SAME_SPOT;
        !taken.iter().any(near)
    })
}

/// Has the trader at `pos` stand behind its workstation. One from before 0.12.1 stands in the middle.
pub fn step_back(host: &mut dyn ServerHost, pos: [i32; 3], trader: EntityRef, yaw: f32) {
    let [x, y, z] = pos.map(f64::from);
    let [aside, ahead] = Spot::behind(BEHIND_COUNTER, yaw).from_middle;
    let to = [x + 0.5 + aside, y + FLOOR, z + 0.5 + ahead];
    let near = |at: [f64; 3]| (at[0] - to[0]).hypot(at[2] - to[2]) < 1e-3;
    if !trader.position(host).is_some_and(near) {
        trader.teleport_to(host, to, None);
    }
}

/// The quarter turn that looks back at someone looking along `yaw`.
pub fn facing(yaw: f32) -> f32 {
    ((yaw + 180.0) / 90.0).round().rem_euclid(4.0) * 90.0
}

/// A villager's data with what keeps it standing in a post.
pub fn housed(guest: Guest, villager: Compound) -> Compound {
    let mut villager = unhoused(villager);
    for key in ["NoAI", "Invulnerable", "PersistenceRequired"] {
        villager.insert(key.into(), Tag::Byte(1));
    }
    push(&mut villager, "Tags", text(HOUSED));
    let attributes: &[(&str, f64)] = match guest {
        Guest::Villager | Guest::Sheep => &[(SCALE, HOUSED_SCALE)],
        Guest::Zombie => &[(SCALE, HOUSED_SCALE), (BURNING, 0.0)],
        Guest::Patient => &[(SCALE, PATIENT_SCALE), (BURNING, 0.0)],
    };
    remove(&mut villager, "attributes", is_changed);
    for (id, base) in attributes {
        let attribute = Compound::from([
            ("id".into(), text(id)),
            ("base".into(), Tag::Double(base.to_bits())),
        ]);
        push(&mut villager, "attributes", Tag::Compound(attribute));
    }
    villager
}

/// Undoes `housed`. Any other villager is returned as it is.
pub fn unhoused(mut villager: Compound) -> Compound {
    let is_mark = |tag: &Tag| *tag == text(HOUSED);
    if !matches!(field(&villager, "Tags"), Some(Tag::List(tags)) if tags.iter().any(is_mark)) {
        return villager;
    }
    for key in ["NoAI", "Invulnerable", "PersistenceRequired"] {
        villager.remove(&key.into());
    }
    remove(&mut villager, "Tags", is_mark);
    let is_hushed = |tag: &Tag| *tag == text(HUSHED);
    if matches!(field(&villager, "Tags"), Some(Tag::List(tags)) if tags.iter().any(is_hushed)) {
        villager.remove(&"Silent".into());
        remove(&mut villager, "Tags", is_hushed);
    }
    remove(&mut villager, "attributes", is_changed);
    villager
}

/// Whether `housed` sets this attribute.
fn is_changed(attribute: &Tag) -> bool {
    let Tag::Compound(entry) = attribute else {
        return false;
    };
    [SCALE, BURNING]
        .iter()
        .any(|id| field(entry, "id") == Some(&text(id)))
}

fn push(villager: &mut Compound, key: &str, value: Tag) {
    match villager.get_mut(&key.into()) {
        Some(Tag::List(list)) => list.push(value),
        _ => {
            villager.insert(key.into(), Tag::List(vec![value]));
        }
    }
}

fn remove(villager: &mut Compound, key: &str, unwanted: impl Fn(&Tag) -> bool) {
    if let Some(Tag::List(list)) = villager.get_mut(&key.into()) {
        list.retain(|value| !unwanted(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_look_saw_holds_until_after_the_next() {
        assert!(holds(100, 100) && holds(100, 100 + LOOK + 1));
        assert!(!holds(100, 100 + HOLDS + 1));
        assert!(!holds(100, 99));
    }

    #[test]
    fn leaving_a_block_undoes_entering_it() {
        let speed = Compound::from([("id".into(), text("minecraft:movement_speed"))]);
        let villager = Compound::from([
            ("Xp".into(), Tag::Int(70)),
            ("Tags".into(), Tag::List(vec![text("mine")])),
            ("attributes".into(), Tag::List(vec![Tag::Compound(speed)])),
        ]);
        for guest in Guest::ALL {
            let inside = housed(guest, villager.clone());
            assert_ne!(inside, villager);
            assert_eq!(housed(guest, inside.clone()), inside);
            assert_eq!(unhoused(inside.clone()), villager);
            let mut hushed = inside;
            hushed.insert("Silent".into(), Tag::Byte(1));
            assert_ne!(unhoused(hushed.clone()), villager, "silent on its own");
            push(&mut hushed, "Tags", text(HUSHED));
            assert_eq!(unhoused(hushed), villager);
        }
    }

    #[test]
    fn a_villager_outside_a_block_keeps_its_own_flags() {
        let statue = Compound::from([("NoAI".into(), Tag::Byte(1))]);
        assert_eq!(unhoused(statue.clone()), statue);
    }

    #[test]
    fn the_villager_faces_the_player() {
        assert_eq!(facing(0.0), 180.0);
        assert_eq!(facing(-170.0), 0.0);
        assert_eq!(facing(100.0), 270.0);
    }

    /// Fills a home, the first villager looking along `yaw`.
    fn fill(home: Home, yaw: f32) -> Vec<([f64; 3], f32)> {
        let mut taken = Vec::new();
        let mut all = Vec::new();
        while let Some(spot) = free_spot(home, [0.5, FLOOR, 0.5], yaw, &taken) {
            let at = [0.5 + spot.from_middle[0], FLOOR, 0.5 + spot.from_middle[1]];
            taken.push(at);
            all.push((at, spot.yaw));
        }
        all
    }

    #[test]
    fn villagers_stand_side_by_side() {
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        // Looking south, side by side is east and west.
        let pair = fill(Home::Nursery, 0.0);
        assert_eq!(pair.len(), 2);
        assert!(near(pair[0].0, [0.72, FLOOR, 0.5]), "{pair:?}");
        assert!(near(pair[1].0, [0.28, FLOOR, 0.5]), "{pair:?}");
        assert!(near(fill(Home::Nursery, 90.0)[0].0, [0.5, FLOOR, 0.72]));
        // A pair turned around since keeps its places.
        let taken: Vec<_> = pair.iter().map(|(at, _)| *at).collect();
        let middle = [0.5, FLOOR, 0.5];
        assert_eq!(free_spot(Home::Nursery, middle, 180.0, &taken), None);
        assert_eq!(fill(Home::MarketStall, 90.0), [(middle, 90.0)]);
        // A trader stands behind the middle: yaw 90 looks along -x.
        let [(at, yaw)] = fill(Home::TradingPost, 90.0)[..] else {
            panic!("one trader");
        };
        assert!(near(at, [0.5 + BEHIND_COUNTER, FLOOR, 0.5]) && yaw == 90.0);
    }

    #[test]
    fn the_golem_caller_and_the_zombie_look_at_each_other() {
        let callers = fill(Home::IronFarm, 270.0);
        assert_eq!(callers.len(), crate::iron_farm::CALLERS);
        let zombie = captive_spot(Guest::Zombie);
        let [aside, ahead] = zombie.from_middle;
        let both = [callers[0], ([0.5 + aside, FLOOR, 0.5 + ahead], zombie.yaw)];
        for &([x, _, z], yaw) in &both {
            // The game's yaw 0 looks along +z, and 90 along -x.
            let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
            assert!((x - FACE_TO_FACE * sin - 0.5).abs() < 1e-6, "{both:?}");
            assert!((z + FACE_TO_FACE * cos - 0.5).abs() < 1e-6, "{both:?}");
        }
        let apart = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
        assert!(apart(both[0].0, both[1].0) > 0.5);
    }

    #[test]
    fn the_sheep_and_its_shepherd_stay_apart_and_inside() {
        let [shepherd] = fill(Home::Ranch, 0.0)[..] else {
            panic!("one shepherd");
        };
        let sheep = captive_spot(Guest::Sheep);
        let [x, z] = sheep.from_middle.map(|at| at + 0.5);
        assert_eq!(sheep.yaw, 180.0, "north, along -z");
        // The game's sheep: its nose 14 pixels before its middle, its wool 9.75 behind and 5.75 to
        // each side.
        let small = |pixels: f64| pixels / 16.0 * HOUSED_SCALE;
        let (nose, tail) = (z - small(14.0), z + small(9.75));
        let (near, far) = (x - small(5.75), x + small(5.75));
        assert!(near > shepherd.0[0] + 0.15, "{near}");
        // Between the posts at the corners, which are 2 pixels wide.
        assert!(nose > 0.125 && tail < 0.875 && far < 0.875);
    }

    #[test]
    fn who_lives_in_a_block_leaves_the_one_above_free() {
        // An adult, a baby zombie and a sheep, as the server has them.
        for size in [[0.6, 1.95, 1.74], [0.3, 0.975, 0.93], [0.9, 1.3, 1.235]] {
            let small = shrunk(size);
            assert!(FLOOR + f64::from(small[1]) < 1.0, "{small:?}");
            assert_eq!(shrunk(small), small, "only once");
        }
    }

    #[test]
    fn homes_choose_who_moves_in() {
        let villager = |profession: &str, age: i32| {
            let data = Compound::from([("profession".into(), text(profession))]);
            Compound::from([
                ("VillagerData".into(), Tag::Compound(data)),
                ("Age".into(), Tag::Int(age)),
            ])
        };
        let (worker, idle) = (
            villager("minecraft:mason", 0),
            villager("minecraft:none", 0),
        );
        let baby = villager("minecraft:none", -1);
        assert_eq!(Home::TradingPost.admits(&worker, 0), Ok(()));
        assert_eq!(Home::TradingPost.admits(&worker, 1), Err("occupied"));
        assert_eq!(Home::TradingPost.admits(&idle, 0), Ok(()));
        assert_eq!(Home::TradingPost.admits(&baby, 0), Err("adults_only"));
        let nitwit = villager("minecraft:nitwit", 0);
        assert_eq!(Home::TradingPost.admits(&nitwit, 0), Err("nitwit"));
        assert_eq!(Home::MarketStall.admits(&worker, 0), Ok(()));
        assert_eq!(Home::MarketStall.admits(&idle, 0), Err("no_trades"));
        let farmer = villager("minecraft:farmer", 0);
        assert_eq!(Home::CropFarm.admits(&farmer, 0), Ok(()));
        assert_eq!(Home::CropFarm.admits(&farmer, 1), Err("occupied"));
        assert_eq!(Home::Bakery.admits(&farmer, 0), Ok(()));
        assert_eq!(Home::Bakery.admits(&worker, 0), Err("farmers_only"));
        assert_eq!(Home::CropFarm.admits(&worker, 0), Err("farmers_only"));
        let fisherman = villager("minecraft:fisherman", 0);
        assert_eq!(Home::Fishery.admits(&fisherman, 0), Ok(()));
        assert_eq!(Home::Fishery.admits(&fisherman, 1), Err("occupied"));
        assert_eq!(Home::Fishery.admits(&farmer, 0), Err("fishermen_only"));
        let shepherd = villager("minecraft:shepherd", 0);
        assert_eq!(Home::Ranch.admits(&shepherd, 0), Ok(()));
        assert_eq!(Home::Ranch.admits(&shepherd, 1), Err("occupied"));
        assert_eq!(Home::Ranch.admits(&farmer, 0), Err("shepherds_only"));
        assert_eq!(Home::Ranch.admits(&baby, 0), Err("adults_only"));
        assert_eq!(Home::Nursery.admits(&idle, 1), Ok(()));
        assert_eq!(Home::Nursery.admits(&worker, 2), Err("nursery_full"));
        assert_eq!(Home::IronFarm.admits(&idle, 0), Ok(()));
        assert_eq!(Home::IronFarm.admits(&idle, 1), Err("farm_full"));
        assert_eq!(Home::IronFarm.admits(&baby, 0), Err("adults_only"));
        assert_eq!(Home::Nursery.admits(&baby, 0), Err("adults_only"));
    }
}
