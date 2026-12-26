//! Who lives in the mod's blocks: villagers, the zombie that scares or bites them, those bitten, and
//! the sheep they shear.
use mod_api::{EntityRef, EquipmentSlot, Host, LevelRef, ServerHost, SpawnReason};

use crate::nbt::{Compound, includes};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guest {
    Villager,
    Zombie,
    /// A villager while a healer cures it: a zombie villager.
    Patient,
    Sheep,
}

impl Guest {
    pub const ALL: [Self; 4] = [Self::Villager, Self::Zombie, Self::Patient, Self::Sheep];

    /// Its entity type.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Villager => "minecraft:villager",
            Self::Zombie => "minecraft:zombie",
            Self::Patient => "minecraft:zombie_villager",
            Self::Sheep => "minecraft:sheep",
        }
    }

    pub fn of_kind(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|guest| guest.kind() == kind)
    }

    pub fn of(host: &dyn Host, entity: EntityRef) -> Option<Self> {
        Self::of_kind(&entity.kind(host)?.id(host))
    }

    /// Puts one in the world, just as `data` describes it.
    pub fn spawn(
        self,
        host: &mut dyn ServerHost,
        level: LevelRef,
        pos: [f64; 3],
        data: Compound,
    ) -> Option<EntityRef> {
        let entity = match self {
            Self::Villager | Self::Sheep => {
                level.spawn_mob(host, self.kind(), pos, SpawnReason::SpawnItemUse)?
            }
            Self::Zombie | Self::Patient => plain_zombie(host, self.kind(), level, pos)?,
        };
        // A merge that changes nothing answers false too. It happens: a villager who grew up in a
        // daycare can be just like one the game spawns.
        if entity.merge_nbt(host, data.clone())
            || entity
                .nbt(host)
                .is_some_and(|spawned| includes(&spawned, &data))
        {
            return Some(entity);
        }
        entity.discard(host);
        None
    }
}

/// A zombie without what the game's dice may give a new one: gear, or a chicken to ride.
fn plain_zombie(
    host: &mut dyn ServerHost,
    kind: &str,
    level: LevelRef,
    pos: [f64; 3],
) -> Option<EntityRef> {
    // It may also climb on a chicken within 5 blocks that was already here, which must stay.
    let [min, max] = [-8.0, 8.0].map(|by| pos.map(|at| at + by));
    let before = level.entities_in(host, min, max).unwrap_or_default();
    // Converted zombies get no weapons or armour, except a pumpkin at Halloween.
    let zombie = level.spawn_mob(host, kind, pos, SpawnReason::Conversion)?;
    if let Some(living) = host.living(zombie) {
        let _ = living.set_equipment(host, EquipmentSlot::Head, None);
    }
    if let Some(mount) = zombie.vehicle(host) {
        zombie.stop_riding(host);
        if !before.contains(&mount) {
            mount.discard(host);
        }
        zombie.teleport_to(host, pos, None);
    }
    Some(zombie)
}
