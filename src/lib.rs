//! Villagers in a Box: carry villagers as items, and search their trades.
use mod_api::{
    AttackEntityEvent, BlockDropsEvent, BlockHit, CanPlayerSleepEvent, ClientHost,
    ClientTickPostEvent, Despawn, EntityInteractEvent, EntityMountEvent, EntityRef,
    EntitySizeEvent, EntityStruckByLightningEvent, Flow, Hand, Hooks, Host, HostSide,
    InteractionKeyMappingTriggeredEvent, InteractionResult, ItemPart, ItemStack, LevelHost,
    LevelRandomHost, LevelRef, LevelTickPostEvent, LivingChangeTargetEvent,
    LivingIncomingDamageEvent, LivingVisibilityEvent, MobDespawnEvent, PlayerDestroyedBlockEvent,
    PlayerRef, RegisterCommandsEvent, Registrar, RegistrationContext, RunModCommandEvent,
    ScreenCharTypedPreEvent, ScreenExclusionAreasEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, ServerHost, SoundSource, Text,
    UseItemOnBlockEvent, UseOnEvent, UsePhase,
};

mod bakery;
mod captive;
mod click;
mod crop_farm;
mod daycare;
mod fishery;
mod guest;
mod healer;
mod housing;
mod iron_farm;
mod market;
mod nbt;
mod nursery;
mod pay;
mod ranch;
mod rules;
mod screen;
mod slots;
mod stock;
mod trade_screen;
mod trades;
mod upgrades;
mod workplace;

use guest::Guest;
use housing::Home;

const ITEM: &str = "villagers_in_a_box:villager_box";

const OFFHAND_SLOT: u32 = 40;

#[derive(Default)]
struct VillagersInABox;

#[mod_api::horizon_mod]
impl Hooks for VillagersInABox {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let item = r.item_key(ITEM);
        r.item_part(item, VillagerBox);
        for home in Home::ALL {
            let block = r.block_key(home.block());
            r.block_part(block, housing::Housing);
        }
        nursery::register(r);
        daycare::register(r);
        market::register(r);
        iron_farm::register(r);
        healer::register(r);
        workplace::register(r);
        crop_farm::register(r);
        ranch::register(r);
        bakery::register(r);
        fishery::register(r);
        trade_screen::register(r);
        r.register_command_argument("enchantment", trades::Enchantment);
    }

    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        event.commands.extend(trades::commands());
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut RunModCommandEvent<'_>,
    ) -> Flow {
        if trades::run(host, event.command) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        trade_screen::draw(host, event);
    }

    fn screen_exclusion_areas(
        &self,
        _: &dyn ClientHost,
        event: &mut ScreenExclusionAreasEvent<'_>,
    ) {
        event.areas.extend(trade_screen::covered(event.screen));
    }

    fn screen_key_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        cancel_if(trade_screen::key(host, event))
    }

    fn screen_char_typed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        cancel_if(trade_screen::typed(host, event))
    }

    fn screen_mouse_button_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        cancel_if(trade_screen::pressed(host, event))
    }

    fn screen_mouse_scrolled_pre(
        &self,
        _: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        cancel_if(trade_screen::scrolled(event.screen, event.scroll[1]))
    }

    fn screen_mouse_button_released_pre(
        &self,
        _: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        cancel_if(trade_screen::released(event.button))
    }

    fn level_tick_post(&self, host: HostSide<'_>, event: &mut LevelTickPostEvent) {
        if let HostSide::Server(host) = host {
            trade_screen::answer(host, event.level);
        }
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        trade_screen::tick(host);
    }

    /// Sneak and right-click with an empty main hand picks a villager up, and a click with a
    /// block that keeps a zombie or a sheep catches one in it. Any other click on one in a block with a screen of its own
    /// opens that.
    fn entity_interact(
        &self,
        host: HostSide,
        event: &mut EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        let guest = Guest::of_kind(event.kind)?;
        if event.hand != Hand::Main {
            return None;
        }
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return click::opens_from(host, event.entity),
        };
        let entity = host.entity(u32::try_from(event.entity).ok()?)?;
        let player = host.players().acting_player()?;
        let level = entity.level(host)?;
        let pos = entity.position(host)?.map(|at| at.floor() as i32);
        let housed = housing::is_housed(host, entity);
        let home = Home::at(host, level, pos).filter(|_| housed);
        // An empty hand is for the villager itself.
        if home.is_some()
            && event.stack.is_some()
            && let Some(answer) = install(host, player, event.stack, level, pos)
        {
            return Some(answer);
        }
        let taken = match (guest, event.stack) {
            (Guest::Villager, None) if player.is_secondary_use_active(host) == Some(true) => {
                may_act(host, player).then(|| pick_up(host, player, entity))
            }
            // One that lives in a block stays there.
            (_, Some(stack)) if !housed && captive::takes(host, stack, guest) => {
                may_act(host, player).then(|| captive::catch(host, player, stack, entity))
            }
            _ => None,
        };
        if let Some(taken) = taken {
            return Some(match taken {
                Ok(()) => InteractionResult::SuccessServer,
                Err(reason) => {
                    let _ = player.tell(host, message(reason));
                    InteractionResult::Consume
                }
            });
        }
        if home.is_some_and(Home::has_screen) {
            nursery::open(host, player, level, pos);
            return Some(InteractionResult::SuccessServer);
        }
        if home == Some(Home::TradingPost)
            && let Some(reason) = workplace::idle(host, level, pos, entity)
        {
            let _ = player.tell(host, reason);
            return Some(InteractionResult::Consume);
        }
        if housed && guest == Guest::Villager {
            stock::restock(host, player, entity);
        }
        None
    }

    /// A click with an upgrade, a workstation, a seed or a tool puts it in the block, and a dye
    /// colours the sheep in it. Sneaking with an
    /// empty hand takes a workstation out.  The player's game does not know that, nor that a click
    /// opens a screen, and would go on to use what is in the hand: eat, drink or throw it.
    fn use_item_on_block(&self, host: HostSide, event: &mut UseItemOnBlockEvent<'_>) -> Flow {
        if event.phase != UsePhase::Block {
            return Flow::Continue;
        }
        let click = event.click;
        let answer = match host {
            HostSide::Client(host) => {
                click::opens(host, click).then_some(InteractionResult::Success)
            }
            HostSide::Server(host) if click.hand == Hand::Main => {
                host.player(click.player).and_then(|player| {
                    let level = player.entity().level(host)?;
                    install(host, player, click.stack, level, click.pos)
                })
            }
            HostSide::Server(_) => None,
        };
        let Some(answer) = answer else {
            return Flow::Continue;
        };
        *event.cancellation_result = answer;
        Flow::Cancel
    }

    fn interaction_key_mapping_triggered(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        match click::pass_on(host, event) {
            Some(()) => Flow::Cancel,
            None => Flow::Continue,
        }
    }

    fn block_drops(&self, _: &dyn LevelHost, event: &mut BlockDropsEvent<'_>) -> Flow {
        captive::block_drops(event);
        Flow::Continue
    }

    fn player_destroyed_block(
        &self,
        host: &mut dyn ServerHost,
        event: &mut PlayerDestroyedBlockEvent,
    ) {
        housing::let_out_left_behind(host, event.pos);
    }

    /// No player hits who lives in one of the mod's blocks. The game lets creative ones hurt even
    /// what is invulnerable.
    fn attack_entity(&self, host: &mut dyn ServerHost, event: &mut AttackEntityEvent<'_>) -> Flow {
        let at_home = Guest::of_kind(event.kind).is_some()
            && u32::try_from(event.entity)
                .ok()
                .and_then(|id| host.entity(id))
                .is_some_and(|entity| {
                    housing::is_housed(host, entity) && housing::is_sheltered(host, entity)
                });
        if at_home {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    /// Nothing hurts who lives in one of the mod's blocks, a creative player included.
    fn living_incoming_damage(
        &self,
        level: &mut dyn LevelRandomHost,
        event: &mut LivingIncomingDamageEvent<'_>,
    ) -> Flow {
        // What `/kill` and the void do still works.
        let absolute = ["minecraft:generic_kill", "minecraft:out_of_world"]
            .contains(&event.source.damage_type);
        if Guest::of_kind(event.kind).is_none() || absolute {
            return Flow::Continue;
        }
        let pos = event.victim.position.map(|at| at.floor() as i32);
        let home = level
            .block_state(pos)
            .and_then(|state| level.state_block(state))
            .is_some_and(|block| Home::ALL.iter().any(|home| home.block() == block));
        if home { Flow::Cancel } else { Flow::Continue }
    }

    /// No cart or boat that comes by takes along who lives in one of the mod's blocks.
    fn entity_mount(&self, host: &mut dyn ServerHost, event: &mut EntityMountEvent<'_>) -> Flow {
        let at_home = event.mounting
            && Guest::of_kind(event.kind).is_some()
            && host
                .entity(event.entity)
                .is_some_and(|entity| housing::is_sheltered(host, entity));
        cancel_if(at_home)
    }

    /// Lightning would make a witch of a villager.
    fn entity_struck_by_lightning(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EntityStruckByLightningEvent,
    ) -> Flow {
        let at_home =
            Guest::of(host, event.entity).is_some() && housing::is_sheltered(host, event.entity);
        cancel_if(at_home)
    }

    /// The zombies in the mod's blocks stay when the game turns peaceful. Asked for every mob in
    /// every tick, it also tells which blocks somebody lives in.
    fn mob_despawn(&self, host: &dyn Host, event: &mut MobDespawnEvent<'_>) {
        let Some(guest) = Guest::of_kind(event.kind) else {
            return;
        };
        housing::remember(host, event.pos);
        if matches!(guest, Guest::Zombie | Guest::Patient) && housing::is_home(host, event.pos) {
            *event.result = Despawn::Deny;
        }
    }

    /// The zombies in the mod's blocks keep nobody from sleeping.
    fn can_player_sleep(&self, host: &mut dyn ServerHost, event: &mut CanPlayerSleepEvent<'_>) {
        if event.problem.as_deref() == Some("not_safe")
            && housing::only_housed_near(host, event.pos)
        {
            *event.problem = None;
        }
    }

    /// Monsters leave the villagers in the mod's blocks alone, wolves the sheep, and iron golems the zombie.
    fn living_change_target(
        &self,
        host: &dyn Host,
        event: &mut LivingChangeTargetEvent<'_>,
    ) -> Flow {
        if event
            .new_target
            .is_some_and(|target| housing::is_sheltered(host, target.entity()))
        {
            *event.new_target = None;
        }
        Flow::Continue
    }

    /// Who lives in the mod's blocks is as small as it looks.
    fn entity_size(&self, host: &dyn Host, event: &mut EntitySizeEvent<'_>) {
        if Guest::of(host, event.entity).is_some()
            && (housing::is_housed(host, event.entity) || housing::is_sheltered(host, event.entity))
        {
            *event.size = housing::shrunk(*event.size);
        }
    }

    /// Nobody notices who lives in the mod's blocks, so villagers don't run from the zombie in one.
    /// The game still lets a mob notice what is within 2 blocks and in sight.
    fn living_visibility(&self, host: &dyn Host, event: &mut LivingVisibilityEvent) {
        if housing::is_sheltered(host, event.entity.entity()) {
            event.visibility = 0.0;
        }
    }
}

/// The item's own behaviour: right-click a block to let the villager out.
struct VillagerBox;

#[mod_api::horizon_part]
impl ItemPart for VillagerBox {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        if !may_act(host, player) {
            return Some(InteractionResult::Fail);
        }
        Some(match let_out(host, player, event) {
            Ok(()) => InteractionResult::SuccessServer,
            Err(reason) => {
                let _ = player.tell(host, message(reason));
                InteractionResult::Fail
            }
        })
    }
}

/// The answer to a click with an upgrade, a workstation, a seed, a tool or a dye on the block at `pos`, or to one
/// that takes a workstation out. None when it is neither.
fn install(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: Option<&ItemStack>,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<InteractionResult> {
    let done = match held {
        Some(held) => upgrades::install(host, player, held, level, pos)
            .or_else(|| workplace::install(host, player, held, level, pos))
            .or_else(|| workplace::install_find(host, player, held, level, pos))
            .or_else(|| crop_farm::sow(host, player, held, level, pos))
            .or_else(|| upgrades::give_tool(host, player, held, level, pos))
            .or_else(|| ranch::dye(host, player, held, level, pos))
            .or_else(|| pay::give(host, player, held, level, pos)),
        None if player.is_secondary_use_active(host) == Some(true) => {
            workplace::take_out(host, player, level, pos)
        }
        None => None,
    };
    Some(match done? {
        Ok(()) => InteractionResult::SuccessServer,
        Err(reason) => {
            let _ = player.tell(host, message(reason));
            InteractionResult::Consume
        }
    })
}

fn cancel_if(taken: bool) -> Flow {
    if taken { Flow::Cancel } else { Flow::Continue }
}

fn may_act(host: &dyn ServerHost, player: PlayerRef) -> bool {
    player.may_build(host) == Some(true) && player.is_spectator(host) == Some(false)
}

pub(crate) fn is_villager(host: &dyn Host, entity: EntityRef) -> bool {
    Guest::of(host, entity) == Some(Guest::Villager)
}

/// A villager, zombie or sheep taken out of the world, with what it takes to put it back.
struct Taken {
    guest: Guest,
    level: LevelRef,
    pos: [f64; 3],
    data: nbt::Compound,
    housed: bool,
}

impl Taken {
    fn put_back(self, host: &mut dyn ServerHost) {
        let data = if self.housed {
            housing::housed(self.guest, self.data)
        } else {
            self.data
        };
        self.guest.spawn(host, self.level, self.pos, data);
    }
}

/// The item that carries the villager `data` describes.
fn boxed(host: &dyn ServerHost, data: nbt::Compound) -> Result<ItemStack, &'static str> {
    carrying(host, ITEM, &rules::components(data))
}

/// A new `item` with these components.
fn carrying(
    host: &dyn ServerHost,
    item: &str,
    components: &nbt::Compound,
) -> Result<ItemStack, &'static str> {
    let id = mod_api::Identifier::parse(item).map_err(|_| "failed")?;
    let mut stack = ItemStack::of(host.item_key(&id).ok_or("failed")?);
    stack.apply_components(components).map_err(|_| "failed")?;
    Ok(stack)
}

/// The inventory slot of what `player` holds in `hand`.
fn held_slot(host: &dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<u32> {
    match hand {
        Hand::Main => u32::try_from(player.selected_slot(host)?).ok(),
        _ => Some(OFFHAND_SLOT),
    }
}

/// Takes a villager, zombie or sheep out of the world. A lead on it drops. On an error it is still there.
fn take(host: &mut dyn ServerHost, entity: EntityRef) -> Result<Taken, &'static str> {
    let guest = Guest::of(host, entity).ok_or("failed")?;
    if entity.is_alive(host) != Some(true) {
        return Err("failed");
    }
    if housing::is_trading(host, entity) {
        return Err("busy");
    }
    let taken = Taken {
        guest,
        level: entity.level(host).ok_or("failed")?,
        pos: entity.position(host).ok_or("failed")?,
        data: rules::portable(entity.nbt(host).ok_or("failed")?),
        housed: housing::is_housed(host, entity),
    };
    entity.detach_leash(host, true);
    if !entity.discard(host) {
        return Err("failed");
    }
    Ok(taken)
}

fn pick_up(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    villager: EntityRef,
) -> Result<(), &'static str> {
    let taken = take(host, villager)?;
    let given =
        boxed(host, taken.data.clone()).is_ok_and(|stack| player.give_stack(host, stack).is_ok());
    if !given {
        taken.put_back(host);
        return Err("failed");
    }
    play(host, taken.level, "minecraft:item.bundle.insert", taken.pos);
    Ok(())
}

fn let_out(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    event: &UseOnEvent<'_>,
) -> Result<(), &'static str> {
    let data = event
        .stack
        .components()
        .and_then(|components| rules::stored(components.as_nbt()))
        .ok_or("empty")?;
    let slot = held_slot(host, player, event.hand).ok_or("failed")?;
    let level = player.entity().level(host).ok_or("failed")?;
    let data = rules::settled(data);
    let entity = if let Some(home) = Home::at(host, level, event.pos) {
        if home == Home::TradingPost {
            workplace::admits(host, level, event.pos, &data)?;
        }
        let entity = housing::move_in(host, player, level, event.pos, home, data)?;
        if home == Home::Healer {
            healer::remember_curer(host, player, level, event.pos);
        }
        entity
    } else {
        let pos = beside(event.hit);
        let [x, y, z] = pos;
        let body = [x - 0.3, y, z - 0.3, x + 0.3, y + 1.95, z + 0.3];
        if level.has_collisions(host, body) != Some(false) {
            return Err("no_room");
        }
        Guest::Villager
            .spawn(host, level, pos, data)
            .ok_or("failed")?
    };
    // Taken in creative too: this is that one villager, not a spawn egg.
    if player.set_inventory_slot(host, slot, None).is_err() {
        entity.discard(host);
        return Err("failed");
    }
    if let Some(pos) = entity.position(host) {
        play(host, level, "minecraft:item.bundle.remove_one", pos);
    }
    if Home::at(host, level, event.pos) == Some(Home::TradingPost) {
        workplace::start(host, level, event.pos, entity);
    }
    Ok(())
}

fn play(host: &mut dyn ServerHost, level: LevelRef, sound: &str, pos: [f64; 3]) {
    level.play_sound(host, sound, pos, SoundSource::Neutral, 1.0, 1.0);
}

/// Where a mob stands after a click: on top of the block, or clear of its side.
fn beside(hit: BlockHit) -> [f64; 3] {
    let [x, y, z] = hit.point;
    let [fx, fy, fz] = hit.face.map(f64::from);
    let below = if fy < 0.0 { 1.96 } else { 0.0 };
    let y = if fy == 0.0 { y.floor() } else { y - below };
    [x + fx * 0.31, y, z + fz * 0.31]
}

fn message(key: &str) -> Text {
    Text::translate(format!("item.villagers_in_a_box.{key}"), vec![])
}
