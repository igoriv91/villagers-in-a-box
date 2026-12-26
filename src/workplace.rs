//! The trading post's workstation: it gives the villager its profession, and without one the
//! villager does not trade.
//!
//! A villager that has traded keeps its profession for good, so it only takes the workstation of
//! that one. Any other takes the profession of the workstation, as in the open.
//!
//! The post also takes a find upgrade, which lets who trades there search for a trade.
use mod_api::{
    BlockEntityPart, BlockEntityRef, BlockEntityShapes, BlockEntitySubmitEvent,
    BlockEntityUpdateTagEvent, BlockKey, BlockPart, ClientHost, EntityRef, Host, HostBlockStates,
    HostTransaction, ItemKey, ItemStack, LevelRef, ModContainer, PlayerRef, Registrar, ServerHost,
    SetPlacedByEvent, Text,
};

use crate::healer::HAPPY;
use crate::housing::{self, Home};
use crate::nbt::{Compound, Tag, field, text};
use crate::rules;
use crate::stock::int;

/// The game's workstations and their professions.
const WORKSTATIONS: [(&str, &str); 13] = [
    ("minecraft:blast_furnace", "minecraft:armorer"),
    ("minecraft:smoker", "minecraft:butcher"),
    ("minecraft:cartography_table", "minecraft:cartographer"),
    ("minecraft:brewing_stand", "minecraft:cleric"),
    ("minecraft:composter", "minecraft:farmer"),
    ("minecraft:barrel", "minecraft:fisherman"),
    ("minecraft:fletching_table", "minecraft:fletcher"),
    ("minecraft:cauldron", "minecraft:leatherworker"),
    ("minecraft:lectern", "minecraft:librarian"),
    ("minecraft:stonecutter", "minecraft:mason"),
    ("minecraft:loom", "minecraft:shepherd"),
    ("minecraft:smithing_table", "minecraft:toolsmith"),
    ("minecraft:grindstone", "minecraft:weaponsmith"),
];
/// The game's list of professions, other mods' included.
const PROFESSIONS: &str = "minecraft:villager_profession";
const NONE: &str = "minecraft:none";

/// The slot of the workstation, and the one of the find upgrade.
const SLOT: u32 = 0;
const FIND_SLOT: u32 = 1;
const FIND: &str = "villagers_in_a_box:find_upgrade";
/// Saved and sent to the players' games, which don't get the slot: the id of the workstation, to
/// draw it. Empty when there is none.
const SHOWN: &str = "Workstation";

/// Saved and sent with it: which way the villager behind it looks, in degrees.
const FACING: &str = "Facing";

/// The workstation is as much smaller as the villager, so the two look as they do in the open.
const SIZE: f64 = housing::HOUSED_SCALE;
/// How far from the middle of the block its own middle is, on the side the villager looks to.
const AHEAD: f64 = 0.1215;

/// The post's own shapes, as its block file has them: the base and the roof, then the walls, which
/// only stop what moves.
const BASE_AND_ROOF: [[f64; 6]; 2] = [
    [0.0, 0.0, 0.0, 1.0, 0.1875, 1.0],
    [0.0, 0.9375, 0.0, 1.0, 1.0, 1.0],
];
const WALLS: [[f64; 6]; 4] = [
    [0.0, 0.1875, 0.0, 1.0, 0.9375, 0.0625],
    [0.0, 0.1875, 0.9375, 1.0, 0.9375, 1.0],
    [0.0, 0.1875, 0.0, 0.0625, 0.9375, 1.0],
    [0.9375, 0.1875, 0.0, 1.0, 0.9375, 1.0],
];

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(Home::TradingPost.block());
    let kind = r
        .block_entity_type("trading_post")
        .blocks(&["trading_post"])
        .build();
    let models = WORKSTATIONS.map(|(workstation, _)| r.block_key(workstation));
    r.block_entity_part(&kind, Workplace { models })
        .expect("the trading post is this mod's block entity type");
    // Hoppers neither bring nor take what is in it. Breaking the post drops that.
    r.block_container(
        &block,
        ModContainer {
            slots: 2,
            ..ModContainer::default()
        },
    );
}

struct Workplace {
    /// The blocks to draw, in the order of `WORKSTATIONS`.
    models: [BlockKey; 13],
}

/// Asked for by `BlockEntityPart`; the mod's hooks answer the clicks.
#[mod_api::horizon_part]
impl BlockPart for Workplace {}

#[mod_api::horizon_part]
impl BlockEntityPart for Workplace {
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        let sent = [SHOWN, FACING]
            .into_iter()
            .filter_map(|key| Some((key.into(), field(&event.entity.nbt, key)?.clone())));
        Some(sent.collect())
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(Tag::String(shown)) = field(&event.entity.nbt, SHOWN) else {
            return;
        };
        let shown = shown.to_string_lossy();
        let nth = WORKSTATIONS.iter().position(|&(id, _)| id == shown);
        let Some(model) = nth.map_or_else(|| host.block_key(&shown), |nth| Some(self.models[nth]))
        else {
            return;
        };
        let yaw = int(&event.entity.nbt, FACING, 180) as f32;
        draw_counter(event, yaw, model, stands(&shown));
    }
}

/// Draws `block`, as small as the villager, before the one who looks along `yaw`.
pub fn draw_counter(
    event: &mut BlockEntitySubmitEvent<'_>,
    yaw: f32,
    block: BlockKey,
    properties: &[(&str, &str)],
) {
    let size = SIZE as f32;
    event.draw.push();
    event.draw.translate([0.5, housing::FLOOR as f32, 0.5]);
    // The models' fronts look north, which is yaw 180. The front is for who comes to trade.
    event
        .draw
        .rotate_about([0.0, 1.0, 0.0], 180.0 - yaw, [0.0; 3]);
    event
        .draw
        .translate([-size / 2.0, 0.0, -(AHEAD as f32) - size / 2.0]);
    event.draw.scale([size; 3]);
    event.draw.block(block, properties);
    event.draw.pop();
}

/// A block whose counter faces whoever places it, until a villager moves in behind it.
pub struct FacesPlacer;

#[mod_api::horizon_part]
impl BlockPart for FacesPlacer {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let yaw = event.placer.and_then(|placer| placer.rotation(host));
        let entity = host.block_entity(event.level, event.pos);
        if let (Some([yaw, _]), Some(entity)) = (yaw, entity) {
            let yaw = Tag::Int(housing::facing(yaw).round() as i32);
            show(host, entity, Compound::from([(FACING.into(), yaw)]));
            host.block_entity_sync(event.pos);
        }
    }
}

/// Whether a click with `item` puts it in a trading post.
pub fn takes(host: &dyn Host, item: ItemKey) -> bool {
    item.id(host) == FIND || profession_of(host, item).is_some()
}

/// Whether `villager` stands in a trading post with a find upgrade.
pub fn finds(host: &dyn ServerHost, villager: EntityRef) -> bool {
    let post = || {
        let level = villager.level(host)?;
        let pos = villager.position(host)?.map(|at| at.floor() as i32);
        let home = Home::at(host, level, pos).filter(|_| housing::is_housed(host, villager));
        if home != Some(Home::TradingPost) {
            return None;
        }
        host.block_entity(level, pos)?
            .item_slot(host, FIND_SLOT)
            .ok()?
    };
    post().is_some_and(|upgrade| upgrade.item().id(host) == FIND)
}

/// Puts the find upgrade `player` clicked with in the post at `pos`. None when the click is for
/// something else, or there is one in it already.
pub fn install_find(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    if held.item().id(host) != FIND
        || Home::at(host, level, pos) != Some(Home::TradingPost)
        || !crate::may_act(host, player)
    {
        return None;
    }
    let there = host
        .block_entity(level, pos)
        .map(|post| (post, post.item_slot(host, FIND_SLOT)));
    // One placed before 0.12.0 has nowhere to keep it.
    let Some((post, Ok(there))) = there else {
        return Some(Err("replace_post"));
    };
    if there.is_some() {
        return None;
    }
    let done = crate::upgrades::swap(host, player, held, post, FIND_SLOT, None);
    if done.is_ok() {
        let _ = post.set_changed(host);
        let middle = pos.map(|at| f64::from(at) + 0.5);
        crate::play(host, level, "minecraft:block.end_portal_frame.fill", middle);
    }
    Some(done)
}

/// The properties of a workstation that doesn't stand on the floor by default.
fn stands(workstation: &str) -> &'static [(&'static str, &'static str)] {
    match workstation {
        "minecraft:barrel" => &[("facing", "up")],
        "minecraft:grindstone" => &[("face", "floor")],
        _ => &[],
    }
}

/// The room the workstation takes in the block, before a villager looking along `yaw`.
fn counter(yaw: f32) -> [f64; 6] {
    let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
    let [x, z] = [0.5 - AHEAD * sin, 0.5 + AHEAD * cos];
    let half = SIZE / 2.0;
    let floor = housing::FLOOR;
    [x - half, floor, z - half, x + half, floor + SIZE, z + half]
}

/// The profession a workstation gives, one of another mod's too. None for any other item.
fn profession_of(host: &dyn Host, item: ItemKey) -> Option<String> {
    let id = item.id(host);
    if let Some(profession) = games_profession_of(&id) {
        return Some(profession.to_owned());
    }
    profession_at(host, host.item_block(item)?)
}

fn games_profession_of(item: &str) -> Option<&'static str> {
    WORKSTATIONS
        .iter()
        .find_map(|&(workstation, profession)| (workstation == item).then_some(profession))
}

/// The profession villagers find at `block`. As for the game's own, the place has its name.
fn profession_at(host: &dyn Host, block: BlockKey) -> Option<String> {
    let state = host.block_state_default(block)?;
    let place = host.block_states().poi_type(state)?.to_string();
    let is_known = || {
        host.registry_entries(PROFESSIONS)
            .is_none_or(|all| all.iter().any(|known| known.to_string() == place))
    };
    // Beds, bells and beehives are places too.
    let is_job = if place.starts_with("minecraft:") {
        games_workstation_of(&place).is_some()
    } else {
        is_known()
    };
    is_job.then_some(place)
}

/// The workstation of a profession. None for one of another mod's without a block of its own.
fn workstation_of(host: &dyn Host, profession: &str) -> Option<String> {
    if let Some(workstation) = games_workstation_of(profession) {
        return Some(workstation.to_owned());
    }
    if profession.starts_with("minecraft:") {
        return None;
    }
    host.block_keys()
        .into_iter()
        .find(|&block| {
            host.block_item(block).is_some()
                && profession_at(host, block).as_deref() == Some(profession)
        })
        .map(|block| block.id(host))
}

fn games_workstation_of(profession: &str) -> Option<&'static str> {
    WORKSTATIONS
        .iter()
        .find_map(|&(workstation, of)| (of == profession).then_some(workstation))
}

/// Whether `villager` can work at the workstation of `profession`.
fn suits(villager: &Compound, profession: &str) -> bool {
    !rules::is_locked(villager) || rules::profession(villager).as_deref() == Some(profession)
}

/// The post at `pos` and its workstation. One placed before 0.12.0 has nowhere to keep it.
fn workstation(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Result<(BlockEntityRef, Option<ItemStack>), &'static str> {
    let post = host.block_entity(level, pos).ok_or("replace_post")?;
    let there = post.item_slot(host, SLOT).map_err(|_| "replace_post")?;
    Ok((post, there))
}

/// Refuses a villager that can't work at the workstation of the post it is to move in to.
pub fn admits(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    villager: &Compound,
) -> Result<(), &'static str> {
    let (_, there) = workstation(host, level, pos)?;
    let given = there.and_then(|there| profession_of(host, there.item()));
    match given {
        Some(profession) if !suits(villager, &profession) => Err("other_workstation"),
        _ => Ok(()),
    }
}

/// Gives a villager that has just moved in the profession of the workstation, if there is one.
pub fn start(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], villager: EntityRef) {
    let Ok((post, Some(there))) = workstation(host, level, pos) else {
        return;
    };
    let id = there.item().id(host);
    // It turns to the villager, who faces the player.
    set_up(host, level, pos, post, &id, None);
    if let Some(profession) = profession_of(host, there.item()) {
        employ(host, level, villager, &profession);
    }
}

fn employ(host: &mut dyn ServerHost, level: LevelRef, villager: EntityRef, profession: &str) {
    let Some(merchant) = host.merchant(villager) else {
        return;
    };
    // The same one again would be no change, but this keeps the trades whatever the game does.
    if merchant.profession(host).as_deref() == Some(profession)
        || !merchant.set_profession(host, profession)
    {
        return;
    }
    villager.broadcast_event(host, HAPPY);
    // The sound another mod's has is not told.
    if let Some(name) = profession.strip_prefix("minecraft:")
        && let Some(at) = villager.position(host)
    {
        let sound = format!("minecraft:entity.villager.work_{name}");
        crate::play(host, level, &sound, at);
    }
}

/// Puts the workstation `player` clicked with in the post at `pos`, and gives back the one it takes
/// the place of. None when the click is for something else.
pub fn install(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: &ItemStack,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    let id = held.item().id(host);
    let profession = profession_of(host, held.item())?;
    if Home::at(host, level, pos) != Some(Home::TradingPost) || !crate::may_act(host, player) {
        return None;
    }
    let villager = housing::residents(host, level, pos).first().copied();
    let (post, old) = match workstation(host, level, pos) {
        Ok(found) => found,
        Err(reason) => return Some(Err(reason)),
    };
    if old.as_ref().is_some_and(|old| old.item() == held.item()) {
        // On to the trades, if there is someone to trade with.
        return villager.is_none().then_some(Err("has_workstation"));
    }
    if let Some(villager) = villager {
        if housing::is_trading(host, villager) {
            return Some(Err("busy"));
        }
        if !villager
            .nbt(host)
            .is_some_and(|nbt| suits(&nbt, &profession))
        {
            return Some(Err("locked_profession"));
        }
    }
    let done = crate::upgrades::swap(host, player, held, post, SLOT, old);
    if done.is_ok() {
        set_up(host, level, pos, post, &id, Some(player));
        let middle = pos.map(|at| f64::from(at) + 0.5);
        crate::play(host, level, "minecraft:block.wood.place", middle);
        if let Some(villager) = villager {
            employ(host, level, villager, &profession);
        }
    }
    Some(done)
}

/// Gives `player` the find upgrade of the post at `pos`, or else its workstation. As in the open, a
/// villager that hasn't traded loses its profession with that. None when there is nothing to take.
pub fn take_out(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Result<(), &'static str>> {
    if Home::at(host, level, pos) != Some(Home::TradingPost) || !crate::may_act(host, player) {
        return None;
    }
    let (post, there) = workstation(host, level, pos).ok()?;
    // The upgrade first: taking it must not cost a villager its trades.
    let (slot, there) = match post.item_slot(host, FIND_SLOT) {
        Ok(Some(upgrade)) => (FIND_SLOT, upgrade),
        _ => (SLOT, there?),
    };
    let villager = housing::residents(host, level, pos).first().copied();
    if villager.is_some_and(|villager| housing::is_trading(host, villager)) {
        return Some(Err("busy"));
    }
    let done = host.transaction(|host, tx| {
        if post.set_item_slot(host, tx, slot, None) != Ok(true) {
            return Err("failed");
        }
        player.give_stack(host, there).map_err(|_| "failed")
    });
    if done.is_ok() && slot == FIND_SLOT {
        let _ = post.set_changed(host);
    } else if done.is_ok() {
        show(host, post, Compound::from([(SHOWN.into(), text(""))]));
        let _ = post.set_shapes(host, None);
        if let Some(villager) = villager {
            dismiss(host, villager);
        }
    }
    Some(done)
}

fn dismiss(host: &mut dyn ServerHost, villager: EntityRef) {
    let locked = villager.nbt(host).is_none_or(|nbt| rules::is_locked(&nbt));
    let Some(merchant) = host.merchant(villager).filter(|_| !locked) else {
        return;
    };
    if merchant.set_profession(host, NONE) {
        // Without the point that kept its profession.
        villager.merge_nbt(host, Compound::from([("Xp".into(), Tag::Int(0))]));
    }
}

/// Stands the workstation `id` before the villager in the post at `pos`, or facing `player` when there
/// is none.
fn set_up(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    post: BlockEntityRef,
    id: &str,
    player: Option<PlayerRef>,
) {
    let villager = housing::residents(host, level, pos).first().copied();
    let yaw = match villager {
        Some(villager) => villager.rotation(host).map(|[yaw, _]| yaw),
        None => player
            .and_then(|player| player.entity().rotation(host))
            .map(|[yaw, _]| housing::facing(yaw)),
    };
    let yaw = yaw.unwrap_or(180.0);
    if let Some(villager) = villager {
        housing::step_back(host, pos, villager, yaw);
    }
    let shown = [
        (SHOWN.into(), text(id)),
        (FACING.into(), Tag::Int(yaw.round() as i32)),
    ];
    show(host, post, Compound::from(shown));
    // A click on it is a click on the post.
    let outline = [&BASE_AND_ROOF[..], &[counter(yaw)]].concat();
    let collision = [&BASE_AND_ROOF[..], &WALLS].concat();
    let _ = post.set_shapes(host, Some(BlockEntityShapes::new(outline, collision)));
}

/// Tells the players' games what to draw. It also has the post saved.
fn show(host: &mut dyn ServerHost, post: BlockEntityRef, shown: Compound) {
    let _ = post.merge_data(host, shown);
    let _ = post.set_changed(host);
}

/// Why the villager in the post at `pos` does not work. None when it does.
pub fn idle(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    villager: EntityRef,
) -> Option<Text> {
    match workstation(host, level, pos) {
        Err(reason) => return Some(crate::message(reason)),
        Ok((post, Some(there))) => {
            // Put in with 0.12.0, which had it in a corner.
            if post
                .data(host)
                .is_some_and(|nbt| field(&nbt, FACING).is_none())
            {
                let id = there.item().id(host);
                set_up(host, level, pos, post, &id, None);
            }
            return None;
        }
        Ok((_, None)) => {}
    }
    let nbt = villager.nbt(host)?;
    if !rules::is_employed(&nbt) {
        return Some(crate::message("needs_any_workstation"));
    }
    // A profession of another mod's may have none to ask for.
    let needed = workstation_of(host, &rules::profession(&nbt)?)?;
    let name = format!("block.{}", needed.replace(':', "."));
    Some(Text::translate(
        "item.villagers_in_a_box.needs_workstation",
        vec![Text::translate(name, vec![])],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn villager(profession: &str, xp: i32) -> Compound {
        let data = Compound::from([
            ("profession".into(), text(profession)),
            ("level".into(), Tag::Int(1)),
        ]);
        Compound::from([
            ("VillagerData".into(), Tag::Compound(data)),
            ("Xp".into(), Tag::Int(xp)),
        ])
    }

    #[test]
    fn every_workstation_has_its_own_profession() {
        for (workstation, profession) in WORKSTATIONS {
            assert_eq!(games_profession_of(workstation), Some(profession));
            assert_eq!(games_workstation_of(profession), Some(workstation));
        }
        for other in ["minecraft:bread", "minecraft:ender_eye", FIND] {
            assert_eq!(games_profession_of(other), None);
        }
        assert_eq!(games_workstation_of(NONE), None);
    }

    #[test]
    fn the_workstation_stands_before_the_villager() {
        for (yaw, look) in [
            (0.0, [0.0, 1.0]),
            (90.0, [-1.0, 0.0]),
            (180.0, [0.0, -1.0]),
            (270.0, [1.0, 0.0]),
        ] {
            let [x0, y0, z0, x1, y1, z1] = counter(yaw);
            let middle = [(x0 + x1) / 2.0 - 0.5, (z0 + z1) / 2.0 - 0.5];
            for (middle, look) in middle.into_iter().zip(look) {
                assert!((middle - AHEAD * look).abs() < 1e-6, "yaw {yaw}");
            }
            // Clear of the corner posts, 2 pixels wide, and under the roof.
            assert!([x0, z0].iter().all(|&at| at > 0.125));
            assert!([x1, z1].iter().all(|&at| at < 0.875));
            assert!(y0 == housing::FLOOR && y1 < 0.9375);
        }
    }

    #[test]
    fn the_shapes_are_those_of_the_block_file() {
        let file = include_str!("../data/villagers_in_a_box/horizon/block/trading_post.json");
        let numbers: Vec<f64> = file
            .split("\"shapes\"")
            .nth(1)
            .expect("shapes")
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|number| number.parse().ok())
            .collect();
        let ours = [&BASE_AND_ROOF[..], &BASE_AND_ROOF, &WALLS]
            .concat()
            .concat();
        assert_eq!(numbers, ours);
    }

    #[test]
    fn only_a_locked_villager_refuses_another_workstation() {
        let [farmer, librarian] = ["minecraft:farmer", "minecraft:librarian"];
        assert!(suits(&villager(NONE, 0), farmer));
        assert!(suits(&villager(librarian, 1), farmer));
        assert!(!suits(&villager(librarian, 2), farmer));
        assert!(suits(&villager(librarian, 2), librarian));
    }
}
