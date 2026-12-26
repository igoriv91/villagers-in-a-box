//! What the player's own game has to know about clicks on the mod's blocks.
//!
//! A click anywhere on a trading post is a click on the villager in it.
//!
//! Only a click on a villager can open its trades. So the player's game sends the server that click
//! in place of the one on the block, and the server checks the reach and answers as always.
use mod_api::{
    BlockClick, ClientHost, CrosshairTarget, Hand, Identifier, InteractionAttempt, InteractionKey,
    InteractionKeyMappingTriggeredEvent, InteractionResult, ServerboundPlayPacket,
};

use crate::housing::Home;

/// Whether this click on a block is one the server answers: it opens one of the mod's screens, or
/// changes the workstation of a trading post.
pub fn opens(host: &dyn ClientHost, click: &BlockClick<'_>) -> bool {
    if click.hand != Hand::Main {
        return false;
    }
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    match Home::at(host, level, click.pos) {
        // A boxed villager moves in instead.
        // The workstation goes in with a click, and out with an empty hand and sneaking.
        Some(Home::TradingPost) => match click.stack {
            Some(stack) => crate::workplace::takes(&stack.item().id(host)),
            None => host
                .local_player()
                .is_some_and(|player| player.is_secondary_use_active(host) == Some(true)),
        },
        Some(home) => {
            home.has_screen()
                && click
                    .stack
                    .is_none_or(|stack| stack.item().id(host) != crate::ITEM)
        }
        None => level
            .block(host, click.pos)
            .is_some_and(|block| block.id(host) == crate::daycare::BLOCK),
    }
}

/// The answer to a click on a mob that lives in a block with a screen: the server opens it.
pub fn opens_from(host: &dyn ClientHost, entity: i32) -> Option<InteractionResult> {
    let entity = host.entity(u32::try_from(entity).ok()?)?;
    let level = host.level(host.dimension())?;
    let pos = entity.position(host)?.map(|at| at.floor() as i32);
    Home::at(host, level, pos)
        .is_some_and(Home::has_screen)
        .then_some(InteractionResult::Success)
}

/// Sends the click on. None when it isn't one for a villager in a trading post.
pub fn pass_on(
    host: &mut dyn ClientHost,
    event: &InteractionKeyMappingTriggeredEvent,
) -> Option<()> {
    if event.key != InteractionKey::Use
        || event.hand != Hand::Main
        || event.attempt != InteractionAttempt::Press
    {
        return None;
    }
    let Some(CrosshairTarget::Block { pos, .. }) = host.crosshair_target() else {
        return None;
    };
    let level = host.level(host.dimension())?;
    let pos = [pos.x, pos.y, pos.z];
    if Home::at(host, level, pos) != Some(Home::TradingPost) {
        return None;
    }
    // Sneaking is for placing blocks against the post.
    let player = host.local_player()?;
    if player.is_secondary_use_active(host) != Some(false) {
        return None;
    }
    let min = pos.map(f64::from);
    let villager = level
        .entities_in(host, min, min.map(|at| at + 1.0))?
        .into_iter()
        .find(|&entity| crate::is_villager(host, entity))?;
    let id = Identifier::parse("minecraft:interact").ok()?;
    let packet = ServerboundPlayPacket::new(id, interact(villager.id()));
    host.send_packet(packet).ok()
}

/// The body of vanilla's interact packet: the entity, the main hand, a point at the entity's feet,
/// not sneaking.
fn interact(entity: u32) -> Vec<u8> {
    let mut body = varint(entity);
    body.extend([0, 0, 0]);
    body
}

/// A number as the game's packets write it.
pub fn varint(number: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8);
    let mut rest = number;
    while rest >= 0x80 {
        bytes.push((rest & 0x7F) as u8 | 0x80);
        rest >>= 7;
    }
    bytes.push(rest as u8);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packet_starts_with_the_entity_as_a_varint() {
        assert_eq!(interact(5), [5, 0, 0, 0]);
        assert_eq!(interact(300), [0xAC, 0x02, 0, 0, 0]);
        assert_eq!(interact(u32::MAX), [255, 255, 255, 255, 15, 0, 0, 0]);
    }
}
