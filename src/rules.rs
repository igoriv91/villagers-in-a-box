//! Rules that need no running game: what a boxed villager keeps, and which trades match.
use mod_api::MerchantOffer;

use crate::nbt::{Compound, Tag, field, text};
use crate::stock::int;

/// Where the villager sits inside the item's `minecraft:custom_data`.
pub const DATA_KEY: &str = "villagers_in_a_box";

/// State tied to the place or the moment the villager was picked up. `Brain` holds the old bed
/// and workstation; `UUID` must be new so a copied item can't make two entities with one id.
const LEFT_BEHIND: [&str; 17] = [
    "id",
    "UUID",
    "Pos",
    "Motion",
    "Rotation",
    "OnGround",
    "Fire",
    "Air",
    "fall_distance",
    "FallDistance",
    "PortalCooldown",
    "Passengers",
    "leash",
    "Brain",
    "sleeping_pos",
    "HurtTime",
    "ConversionTime",
];

/// The part of a villager's saved data that travels in the item.
pub fn portable(nbt: Compound) -> Compound {
    let mut nbt = crate::housing::unhoused(nbt);
    for key in LEFT_BEHIND {
        nbt.remove(&key.into());
    }
    nbt
}

/// Experience that marks a villager as settled, though it never traded.
const SETTLED_XP: i32 = 1;

/// Keeps the profession of a villager let out of its box.
///
/// The game takes the profession from a level 1 villager with no experience the moment it has no
/// workstation, before it can claim one nearby. One point of experience is what stops that.
pub fn settled(mut villager: Compound) -> Compound {
    if is_employed(&villager) && matches!(field(&villager, "Xp"), None | Some(Tag::Int(0))) {
        villager.insert("Xp".into(), Tag::Int(SETTLED_XP));
    }
    villager
}

/// The id of the villager's profession.
pub fn profession(villager: &Compound) -> Option<String> {
    let Tag::Compound(data) = field(villager, "VillagerData")? else {
        return None;
    };
    match field(data, "profession")? {
        Tag::String(id) => Some(id.to_string_lossy()),
        _ => None,
    }
}

/// Whether the villager has a profession with trades.
pub fn is_employed(villager: &Compound) -> bool {
    profession(villager).is_some_and(|id| id != "minecraft:none" && !is_nitwit(villager))
}

/// Whether the villager can never have a profession.
pub fn is_nitwit(villager: &Compound) -> bool {
    profession(villager).as_deref() == Some("minecraft:nitwit")
}

/// Whether the villager keeps its profession for good: it has one, and has traded. The same as
/// `untraded` says of its live offers.
pub fn is_locked(villager: &Compound) -> bool {
    let level = match field(villager, "VillagerData") {
        Some(Tag::Compound(data)) => int(data, "level", 1),
        _ => 1,
    };
    let sold = match field(villager, "Offers") {
        Some(Tag::Compound(offers)) => matches!(
            field(offers, "Recipes"),
            Some(Tag::List(recipes)) if recipes.iter().any(
                |recipe| matches!(recipe, Tag::Compound(recipe) if int(recipe, "uses", 0) > 0)
            )
        ),
        _ => false,
    };
    is_employed(villager) && (level > 1 || int(villager, "Xp", 0) > SETTLED_XP || sold)
}

/// Whether a villager's trades may still be rolled: nothing sold, and no experience but what
/// `settled` gives.
pub fn untraded(level: i32, xp: i32, offers: &[MerchantOffer]) -> bool {
    level == 1 && (0..=SETTLED_XP).contains(&xp) && offers.iter().all(|offer| offer.uses == 0)
}

/// The components that turn a plain item into one carrying `villager`.
pub fn components(villager: Compound) -> Compound {
    let lore = lore(&villager);
    let look = look(&villager);
    let data = Compound::from([(DATA_KEY.into(), Tag::Compound(villager))]);
    Compound::from([
        ("minecraft:custom_data".into(), Tag::Compound(data)),
        ("minecraft:lore".into(), Tag::List(lore)),
        (
            "minecraft:custom_model_data".into(),
            Tag::Compound(Compound::from([("strings".into(), Tag::List(look))])),
        ),
    ])
}

/// The components that turn a plain block into one with `captive` in it. The message `line` says what
/// it is.
pub fn captive_components(line: &str, captive: Compound) -> Compound {
    let mut lines = vec![translate(&format!("item.villagers_in_a_box.{line}"))];
    // The game has no other names for the colours alone.
    lines.extend(
        crate::ranch::color(&captive)
            .map(|color| translate(&format!("item.minecraft.firework_star.{color}"))),
    );
    lines.extend(lore(&captive));
    let data = Compound::from([(DATA_KEY.into(), Tag::Compound(captive))]);
    Compound::from([
        ("minecraft:custom_data".into(), Tag::Compound(data)),
        ("minecraft:lore".into(), Tag::List(lines)),
    ])
}

/// What the item's model picks the head by: the village type, then the profession.
fn look(villager: &Compound) -> Vec<Tag> {
    ["type", "profession"]
        .map(|key| match field(villager, "VillagerData") {
            Some(Tag::Compound(data)) => match field(data, key) {
                Some(Tag::String(id)) => Tag::String(id.clone()),
                _ => text(""),
            },
            _ => text(""),
        })
        .into()
}

/// The villager, zombie or sheep an item's components carry.
pub fn stored(components: &Compound) -> Option<Compound> {
    let Tag::Compound(data) = field(components, "minecraft:custom_data")? else {
        return None;
    };
    match field(data, DATA_KEY)? {
        Tag::Compound(villager) => Some(villager.clone()),
        _ => None,
    }
}

/// Tooltip lines: custom name, profession, and level (or "baby").
fn lore(villager: &Compound) -> Vec<Tag> {
    let mut lines = Vec::new();
    if let Some(name) = field(villager, "CustomName") {
        // Wrapped, so that every line is a compound whatever form the name has.
        lines.push(Tag::Compound(Compound::from([
            ("text".into(), text("")),
            ("extra".into(), Tag::List(vec![as_component(name)])),
        ])));
    }
    if is_baby(villager) {
        lines.push(translate("item.villagers_in_a_box.baby"));
        return lines;
    }
    let Some(Tag::Compound(data)) = field(villager, "VillagerData") else {
        return lines;
    };
    if let Some(Tag::String(profession)) = field(data, "profession") {
        let id = profession.to_string_lossy();
        let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", &id));
        let key = if namespace == "minecraft" {
            format!("entity.minecraft.villager.{path}")
        } else {
            format!("entity.minecraft.villager.{namespace}.{path}")
        };
        lines.push(translate(&key));
    }
    if let Some(Tag::Int(level @ 1..=5)) = field(data, "level") {
        lines.push(translate(&format!("merchant.level.{level}")));
    }
    lines
}

pub fn is_baby(villager: &Compound) -> bool {
    matches!(field(villager, "Age"), Some(Tag::Int(age)) if *age < 0)
        // How zombies say it.
        || field(villager, "IsBaby") == Some(&Tag::Byte(1))
}

fn as_component(name: &Tag) -> Tag {
    match name {
        Tag::Compound(_) => name.clone(),
        other => Tag::Compound(Compound::from([("text".into(), other.clone())])),
    }
}

fn translate(key: &str) -> Tag {
    Tag::Compound(Compound::from([("translate".into(), text(key))]))
}

/// `mending` and `minecraft:mending` name the same thing. None when it is no identifier.
pub fn full_id(input: &str) -> Option<String> {
    let id = if input.contains(':') {
        input.to_owned()
    } else {
        format!("minecraft:{input}")
    };
    mod_api::Identifier::parse(&id)
        .ok()
        .map(|id| id.to_string())
}

/// Whether the offer sells `enchantment` at `min_level` or better, on a book or on gear.
pub fn sells_enchantment(offer: &MerchantOffer, enchantment: &str, min_level: u32) -> bool {
    let stored = offer.result.stored_enchantments();
    let applied = offer.result.enchantments();
    stored
        .iter()
        .chain(&applied)
        .any(|(id, level)| *level >= min_level && full_id(id).as_deref() == Some(enchantment))
}

/// The level of an enchantment on a tool. 0 without it.
pub fn level_of(tool: &mod_api::ItemStack, enchantment: &str) -> u32 {
    tool.enchantments()
        .iter()
        .find(|(id, _)| full_id(id).as_deref() == Some(enchantment))
        .map_or(0, |&(_, level)| level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn librarian() -> Compound {
        Compound::from([
            (
                "VillagerData".into(),
                Tag::Compound(Compound::from([
                    ("profession".into(), text("minecraft:librarian")),
                    ("level".into(), Tag::Int(3)),
                ])),
            ),
            ("Offers".into(), Tag::Compound(Compound::new())),
            ("Xp".into(), Tag::Int(70)),
            ("Pos".into(), Tag::List(vec![])),
            ("UUID".into(), Tag::IntArray(vec![1, 2, 3, 4])),
            ("Brain".into(), Tag::Compound(Compound::new())),
        ])
    }

    #[test]
    fn trades_travel_and_the_old_place_does_not() {
        let kept = portable(librarian());
        for key in ["VillagerData", "Offers", "Xp"] {
            assert!(field(&kept, key).is_some(), "{key} was lost");
        }
        for key in ["Pos", "UUID", "Brain"] {
            assert!(field(&kept, key).is_none(), "{key} was kept");
        }
    }

    #[test]
    fn an_item_gives_back_the_villager_it_was_given() {
        let villager = portable(librarian());
        assert_eq!(stored(&components(villager.clone())), Some(villager));
        assert_eq!(stored(&Compound::new()), None);
    }

    #[test]
    fn the_head_shows_village_and_profession() {
        let data = Compound::from([
            ("type".into(), text("minecraft:snow")),
            ("profession".into(), text("minecraft:farmer")),
        ]);
        let villager = Compound::from([("VillagerData".into(), Tag::Compound(data))]);
        assert_eq!(
            look(&villager),
            [text("minecraft:snow"), text("minecraft:farmer")]
        );
        // The positions hold when one is missing.
        assert_eq!(look(&librarian()), [text(""), text("minecraft:librarian")]);
    }

    fn xp_after(profession: &str, xp: Option<i32>) -> Option<Tag> {
        let data = Compound::from([("profession".into(), text(profession))]);
        let mut villager = Compound::from([("VillagerData".into(), Tag::Compound(data))]);
        if let Some(xp) = xp {
            villager.insert("Xp".into(), Tag::Int(xp));
        }
        field(&settled(villager), "Xp").cloned()
    }

    #[test]
    fn an_untraded_villager_keeps_its_profession() {
        let librarian = "minecraft:librarian";
        assert_eq!(xp_after(librarian, None), Some(Tag::Int(1)));
        assert_eq!(xp_after(librarian, Some(0)), Some(Tag::Int(1)));
        assert_eq!(xp_after(librarian, Some(70)), Some(Tag::Int(70)));
        assert_eq!(xp_after("minecraft:none", Some(0)), Some(Tag::Int(0)));
        assert_eq!(xp_after("minecraft:nitwit", None), None);
    }

    #[test]
    fn trading_locks_a_profession() {
        assert!(is_locked(&librarian()));
        let villager = |profession: &str, uses: i32| {
            let data = Compound::from([("profession".into(), text(profession))]);
            let recipe = Compound::from([("uses".into(), Tag::Int(uses))]);
            let recipes = Tag::List(vec![Tag::Compound(recipe)]);
            Compound::from([
                ("VillagerData".into(), Tag::Compound(data)),
                ("Xp".into(), Tag::Int(SETTLED_XP)),
                (
                    "Offers".into(),
                    Tag::Compound(Compound::from([("Recipes".into(), recipes)])),
                ),
            ])
        };
        assert!(!is_locked(&villager("minecraft:librarian", 0)));
        assert!(is_locked(&villager("minecraft:librarian", 1)));
        assert!(!is_locked(&villager("minecraft:none", 1)));
        assert!(is_nitwit(&villager("minecraft:nitwit", 0)));
        assert!(!is_employed(&villager("minecraft:nitwit", 0)));
    }

    #[test]
    fn a_settled_villager_can_still_be_searched() {
        assert!(untraded(1, 0, &[]));
        assert!(untraded(1, SETTLED_XP, &[]));
        assert!(!untraded(1, 2, &[]));
        assert!(!untraded(2, 0, &[]));
    }

    #[test]
    fn the_tooltip_names_profession_and_level() {
        assert_eq!(
            lore(&librarian()),
            [
                translate("entity.minecraft.villager.librarian"),
                translate("merchant.level.3")
            ]
        );
    }

    #[test]
    fn a_baby_shows_as_a_baby() {
        let mut baby = librarian();
        baby.insert("Age".into(), Tag::Int(-24000));
        assert_eq!(lore(&baby), [translate("item.villagers_in_a_box.baby")]);
    }

    #[test]
    fn short_ids_are_vanillas() {
        assert_eq!(full_id("mending").as_deref(), Some("minecraft:mending"));
        assert_eq!(full_id("a:b").as_deref(), Some("a:b"));
        assert_eq!(full_id("Not An Id"), None);
    }

    #[test]
    fn a_farm_carries_its_zombie() {
        let zombie = Compound::from([("IsBaby".into(), Tag::Byte(1))]);
        let farm = captive_components("with_zombie", zombie.clone());
        assert_eq!(stored(&farm), Some(zombie));
        assert!(
            matches!(field(&farm, "minecraft:lore"), Some(Tag::List(lines)) if lines.len() == 2)
        );
        let sheep = Compound::from([("Color".into(), Tag::Byte(14))]);
        let ranch = captive_components("with_sheep", sheep);
        let red = translate("item.minecraft.firework_star.red");
        assert!(
            matches!(field(&ranch, "minecraft:lore"), Some(Tag::List(lines)) if lines[1] == red)
        );
        // An empty farm looks like any other item.
        assert_eq!(stored(&Compound::new()), None);
    }
}
