//! Rolls an untraded villager's offers, once or until a wanted one shows up: `/findtrade`, and what
//! the trading screen asks for (`trade_screen`).
use std::collections::BTreeSet;

use mod_api::{
    Command, CommandArgumentError, CommandArgumentKind, CommandArgumentType, CommandArgumentValue,
    CommandInvocation, CommandSender, CommandSuggestion, EntityRef, Identifier, ItemCost, ItemKey,
    ItemStack, MerchantOffer, MerchantRef, PlayerRef, ServerHost, Text,
};

use crate::guest::Guest;
use crate::healer::gossip;
use crate::nbt::{Compound, Tag, field};
use crate::rules;

/// The permission level it takes to search, by command or on the trading screen.
const SEARCH_LEVEL: u8 = 2;
/// How far from the player the villager it trades with may be.
const REACH: f64 = 16.0;
/// The kinds of gossip and how much each counts for a villager's prices.
const GOSSIPS: [(&str, i32); 5] = [
    ("major_negative", -5),
    ("minor_negative", -1),
    ("minor_positive", 1),
    ("major_positive", 5),
    ("trading", 1),
];
/// Rolls that show what a profession may offer: with 2 of at most some ten trades in each, one that
/// is not seen would be very bad luck.
const SAMPLES: u32 = 80;
/// Rolls one command may make. All of them run inside one tick.
const MAX_ATTEMPTS: u32 = 1000;
const RANGE: f64 = 8.0;
/// Cosine of the aim cone's half angle.
const AIM_COS: f64 = 0.95;
/// A villager this close counts even when the player isn't aiming at it.
const NEAR: f64 = 3.0;

const ENCHANTMENTS: [&str; 40] = [
    "aqua_affinity",
    "bane_of_arthropods",
    "binding_curse",
    "blast_protection",
    "breach",
    "channeling",
    "density",
    "depth_strider",
    "efficiency",
    "feather_falling",
    "fire_aspect",
    "fire_protection",
    "flame",
    "fortune",
    "frost_walker",
    "impaling",
    "infinity",
    "knockback",
    "looting",
    "loyalty",
    "luck_of_the_sea",
    "lunge",
    "lure",
    "mending",
    "multishot",
    "piercing",
    "power",
    "projectile_protection",
    "protection",
    "punch",
    "quick_charge",
    "respiration",
    "riptide",
    "sharpness",
    "silk_touch",
    "smite",
    "sweeping_edge",
    "thorns",
    "unbreaking",
    "vanishing_curse",
];

/// The `<enchantment>` argument: any id, completing vanilla's.
pub struct Enchantment;

impl CommandArgumentType for Enchantment {
    fn kind(&self) -> CommandArgumentKind {
        CommandArgumentKind::Id
    }
    fn parse(&self, input: &str) -> Result<String, CommandArgumentError> {
        rules::full_id(input)
            .ok_or_else(|| CommandArgumentError::new(message("bad_enchantment", vec![])))
    }
    fn suggest(&self, _: Option<&CommandSender>, prefix: &str) -> Vec<CommandSuggestion> {
        let typed = prefix.strip_prefix("minecraft:").unwrap_or(prefix);
        ENCHANTMENTS
            .iter()
            .filter(|name| name.starts_with(typed))
            .map(|name| CommandSuggestion::new(format!("minecraft:{name}")))
            .collect()
    }
}

pub fn commands() -> [Command; 4] {
    [
        "findtrade enchant <enchantment:villagers_in_a_box:enchantment>",
        "findtrade enchant <enchantment:villagers_in_a_box:enchantment> <min_level:integer(1,255)>",
        "findtrade item <item:item>",
        "findtrade reroll",
    ]
    .map(|usage| Command::op(usage, SEARCH_LEVEL))
}

/// Runs a `/findtrade` line. False when the line is another command's.
pub fn run(host: &mut dyn ServerHost, command: &CommandInvocation) -> bool {
    if command.literals.first().map(String::as_str) != Some("findtrade") {
        return false;
    }
    if let Some(player) = command.player() {
        let answer = answer(host, player, command).unwrap_or_else(|reason| message(reason, vec![]));
        let _ = player.tell(host, answer);
    }
    true
}

fn answer(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    command: &CommandInvocation,
) -> Result<Text, &'static str> {
    let villager = target(host, player).ok_or("no_villager")?;
    check(host, villager)?;
    match command.literals.get(1).map(String::as_str) {
        Some("enchant") => {
            let Some(CommandArgumentValue::Custom { value, .. }) = command.argument("enchantment")
            else {
                return Err("bad_enchantment");
            };
            let min_level = match command.argument("min_level") {
                Some(CommandArgumentValue::Integer(level)) => (*level).max(1) as u32,
                _ => 1,
            };
            search(host, villager, |offer| {
                rules::sells_enchantment(offer, value, min_level)
            })
        }
        Some("item") => {
            let Some(CommandArgumentValue::Item(wanted)) = command.argument("item") else {
                return Err("failed");
            };
            search(host, villager, |offer| offer.result.same_item(wanted))
        }
        _ => {
            reroll(host, villager).ok_or("failed")?;
            Ok(message("rerolled", vec![]))
        }
    }
}

/// The villager under the crosshair, else the closest one within `NEAR`.
fn target(host: &dyn ServerHost, player: PlayerRef) -> Option<MerchantRef> {
    let eye = player.entity().eye_position(host)?;
    let [yaw, pitch] = player.entity().rotation(host)?;
    let (yaw, pitch) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
    let look = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let level = player.entity().level(host)?;
    let mut aimed: Option<(f64, EntityRef)> = None;
    let mut near: Option<(f64, EntityRef)> = None;
    for entity in level.entities_in(host, eye.map(|c| c - RANGE), eye.map(|c| c + RANGE))? {
        if !crate::is_villager(host, entity) || entity.is_alive(host) != Some(true) {
            continue;
        }
        let Some([min, max]) = entity.bounding_box(host) else {
            continue;
        };
        let to: [f64; 3] = std::array::from_fn(|i| (min[i] + max[i]) / 2.0 - eye[i]);
        let distance = to.iter().map(|c| c * c).sum::<f64>().sqrt();
        if !(1.0e-4..=RANGE).contains(&distance) {
            continue;
        }
        let dot = to.iter().zip(look).map(|(a, b)| a * b).sum::<f64>() / distance;
        if dot > aimed.map_or(AIM_COS, |(best, _)| best) {
            aimed = Some((dot, entity));
        }
        if distance < near.map_or(NEAR, |(best, _)| best) {
            near = Some((distance, entity));
        }
    }
    host.merchant(aimed.or(near)?.1)
}

/// Refuses villagers whose trades must not change, or who trade with someone, saying why.
fn check(host: &dyn ServerHost, villager: MerchantRef) -> Result<(), &'static str> {
    if villager.trading_player(host).is_some() {
        return Err("busy");
    }
    check_untraded(host, villager)
}

/// Refuses villagers whose trades must not change, saying why.
fn check_untraded(host: &dyn ServerHost, villager: MerchantRef) -> Result<(), &'static str> {
    let baby = host
        .living(villager.entity())
        .and_then(|living| living.baby(host))
        .unwrap_or(false);
    let profession = villager.profession(host).unwrap_or_default();
    if baby || ["", "minecraft:none", "minecraft:nitwit"].contains(&profession.as_str()) {
        return Err("no_profession");
    }
    let level = villager.level(host).ok_or("failed")?;
    let xp = villager.xp(host).ok_or("failed")?;
    let offers = villager.offers(host).ok_or("failed")?;
    if !rules::untraded(level, xp, &offers) {
        return Err("already_traded");
    }
    Ok(())
}

fn search(
    host: &mut dyn ServerHost,
    villager: MerchantRef,
    wanted: impl Fn(&MerchantOffer) -> bool,
) -> Result<Text, &'static str> {
    let mut offers = villager.offers(host).ok_or("failed")?;
    for attempt in 0..=MAX_ATTEMPTS {
        if attempt > 0 {
            offers = reroll(host, villager).ok_or("failed")?;
        }
        if let Some(offer) = offers.iter().find(|offer| wanted(offer)) {
            let offer = describe(host, offer);
            return Ok(message("found", vec![number(attempt), offer]));
        }
    }
    Ok(message("not_found", vec![number(MAX_ATTEMPTS)]))
}

/// Forgets the offers and rolls new ones, with the game's own roll.
///
/// The API has no call for this. A change of profession forgets the offers, and adding one to a
/// villager without any rolls the rest first; the added one is then taken off again.
fn reroll(host: &mut dyn ServerHost, villager: MerchantRef) -> Option<Vec<MerchantOffer>> {
    let profession = villager.profession(host)?;
    if !villager.set_profession(host, "minecraft:none") {
        return None;
    }
    if !villager.set_profession(host, &profession) {
        return None;
    }
    roll(host, villager)
}

/// The offers of a villager who has none yet, with the game's own roll. See `reroll`.
pub fn roll(host: &mut dyn ServerHost, villager: MerchantRef) -> Option<Vec<MerchantOffer>> {
    let emerald =
        ItemStack::of(host.item_key(&mod_api::Identifier::parse("minecraft:emerald").ok()?)?);
    let filler = MerchantOffer::new(ItemCost::new(emerald.clone()), None, emerald, 1, 0, 0.0);
    if villager.add_offer(host, filler) != Ok(true) {
        return None;
    }
    let mut offers = villager.offers(host)?;
    offers.pop()?;
    villager
        .remove_offer(host, offers.len() as u32)
        .then_some(offers)
}

/// Answers what the trading screen of `player` asks: a word, then what goes with it.
pub fn asked(host: &mut dyn ServerHost, player: PlayerRef, ask: &[String]) -> Vec<String> {
    let notice = |key: &str, number: u32| vec!["notice".into(), key.into(), number.to_string()];
    let villager = trading_with(host, player);
    let may = villager.map_or(Err("no_villager"), |villager| {
        check_untraded(host, villager).map(|()| villager)
    });
    // Operators have `/findtrade` for any villager.
    let may_search =
        villager.is_some_and(|villager| crate::workplace::finds(host, villager.entity()));
    let word = ask.first().map_or("", String::as_str);
    if word == "look" {
        let refusal = may.err().unwrap_or_default();
        return vec!["may".into(), refusal.into(), may_search.to_string()];
    }
    let done = may.and_then(|villager| match word {
        "reroll" => roll_open(host, player, villager, 1, |_| true).map(|_| notice("rerolled", 0)),
        "options" if may_search => {
            let mut answer = vec!["options".into()];
            answer.extend(options(host, villager)?);
            Ok(answer)
        }
        "find" | "another" if may_search => {
            let level = ask.get(1).and_then(|level| level.parse().ok()).unwrap_or(1);
            let wanted: Vec<Wanted> = ask
                .iter()
                .skip(2)
                .take(crate::trade_screen::MOST_WANTED)
                .filter_map(|id| Wanted::read(host, id))
                .collect();
            let fits = |offer: &MerchantOffer| wanted.iter().any(|wanted| wanted.is(offer, level));
            let now = villager.offers(host).ok_or("failed")?;
            if word == "find" && now.iter().any(fits) {
                return Ok(notice("found_at_once", 0));
            }
            let rolls = roll_open(host, player, villager, MAX_ATTEMPTS, |offers| {
                offers.iter().any(fits)
            })?;
            Ok(match rolls {
                Some(rolls) => notice("found_after", rolls),
                None => notice("not_found", MAX_ATTEMPTS),
            })
        }
        _ => Err("failed"),
    });
    done.unwrap_or_else(|reason| notice(reason, 0))
}

/// Something the trading screen searches for.
enum Wanted {
    Enchantment(String),
    /// Sold by the villager.
    Item(ItemKey),
    /// Bought by the villager.
    Bought(ItemKey),
}

impl Wanted {
    fn read(host: &dyn ServerHost, id: &str) -> Option<Self> {
        match id.split_once(':')? {
            ("e", id) => rules::full_id(id).map(Self::Enchantment),
            ("i", id) => host.item_key(&Identifier::parse(id).ok()?).map(Self::Item),
            ("b", id) => host
                .item_key(&Identifier::parse(id).ok()?)
                .map(Self::Bought),
            _ => None,
        }
    }

    fn is(&self, offer: &MerchantOffer, level: u32) -> bool {
        match self {
            Self::Enchantment(id) => rules::sells_enchantment(offer, id, level),
            Self::Item(item) => offer.result.item() == *item,
            Self::Bought(item) => offer.base_cost_a.stack.item() == *item,
        }
    }
}

/// The villager or trader whose trading screen `player` has open.
fn trading_with(host: &dyn ServerHost, player: PlayerRef) -> Option<MerchantRef> {
    let at = player.entity().position(host)?;
    let level = player.entity().level(host)?;
    let near = level.entities_in(host, at.map(|c| c - REACH), at.map(|c| c + REACH))?;
    near.into_iter()
        .filter_map(|entity| host.merchant(entity))
        .find(|merchant| {
            let trading = merchant.trading_player(host);
            trading.is_some_and(|other| other.uuid() == player.uuid())
        })
}

/// Rolls new offers for a villager whose trading screen is open, up to `most` times, until `wanted`
/// likes them. How many rolls that took, or None when none was liked; the last roll stays.
///
/// The game changes no profession while the screen is open, and without that it rolls nothing. So a
/// second villager just like this one rolls, is gone in the same tick, and leaves its offers here.
fn roll_open(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    villager: MerchantRef,
    most: u32,
    wanted: impl Fn(&[MerchantOffer]) -> bool,
) -> Result<Option<u32>, &'static str> {
    let nbt = villager.entity().nbt(host).ok_or("failed")?;
    let (mut offers, rolls) = roll_double(host, villager, &nbt, most, wanted)?;
    let reputation = reputation(&nbt, player.uuid());
    let hero = host
        .effect_key("minecraft:hero_of_the_village")
        .and_then(|effect| host.living(player.entity())?.effect(host, effect))
        .map(|effect| effect.amplifier);
    for offer in &mut offers {
        let count = offer.base_cost_a.stack.count();
        offer.special_price_diff = discount(reputation, hero, offer.price_multiplier, count);
    }
    replace(host, villager, offers)?;
    Ok(rolls)
}

/// The last offers a double of `villager` rolled, and how many rolls until `wanted` liked them.
fn roll_double(
    host: &mut dyn ServerHost,
    villager: MerchantRef,
    nbt: &Compound,
    most: u32,
    mut wanted: impl FnMut(&[MerchantOffer]) -> bool,
) -> Result<(Vec<MerchantOffer>, Option<u32>), &'static str> {
    let entity = villager.entity();
    let level = entity.level(host).ok_or("failed")?;
    let pos = entity.position(host).ok_or("failed")?;
    let kind = field(nbt, "VillagerData").cloned().ok_or("failed")?;
    let data = Compound::from([
        ("VillagerData".into(), kind),
        ("NoAI".into(), Tag::Byte(1)),
        ("Silent".into(), Tag::Byte(1)),
    ]);
    let double = Guest::Villager
        .spawn(host, level, pos, data)
        .ok_or("failed")?;
    let mut offers = None;
    let mut rolls = None;
    if let Some(double) = host.merchant(double) {
        for roll in 1..=most {
            let Some(rolled) = reroll(host, double).filter(|rolled| !rolled.is_empty()) else {
                offers = None;
                break;
            };
            let liked = wanted(&rolled);
            offers = Some(rolled);
            if liked {
                rolls = Some(roll);
                break;
            }
        }
    }
    double.discard(host);
    Ok((offers.ok_or("failed")?, rolls))
}

/// What a villager like this one may offer when its trades are rolled, as the trading screen
/// names it: seen by rolling, so that professions of other mods work too.
fn options(host: &mut dyn ServerHost, villager: MerchantRef) -> Result<Vec<String>, &'static str> {
    let emerald = Identifier::parse("minecraft:emerald").map_err(|_| "failed")?;
    let emerald = host.item_key(&emerald).ok_or("failed")?;
    let nbt = villager.entity().nbt(host).ok_or("failed")?;
    let mut seen: Vec<MerchantOffer> = Vec::new();
    roll_double(host, villager, &nbt, SAMPLES, |offers| {
        seen.extend_from_slice(offers);
        false
    })?;
    let mut options = BTreeSet::new();
    let mut books = false;
    for offer in &seen {
        let stored = offer.result.stored_enchantments();
        books |= !stored.is_empty();
        let enchantments = stored
            .iter()
            .chain(&offer.result.enchantments())
            .cloned()
            .collect::<Vec<_>>();
        for (id, _) in enchantments {
            options.extend(rules::full_id(&id).map(|id| format!("e:{id}")));
        }
        let (paid, sold) = (offer.base_cost_a.stack.item(), offer.result.item());
        if stored.is_empty() && sold != emerald {
            options.insert(format!("i:{}", sold.id(host)));
        }
        if paid != emerald {
            options.insert(format!("b:{}", paid.id(host)));
        }
    }
    // There are too many books to see each: whoever sells one may sell any that is for trade.
    if books {
        let registry = "minecraft:enchantment";
        for id in host.registry_entries(registry).unwrap_or_default() {
            let id = id.to_string();
            let entry = host.registry_entry(registry, &id);
            if entry.and_then(|entry| host.registry_entry_in_tag(&entry, "minecraft:tradeable"))
                == Some(true)
            {
                options.insert(format!("e:{id}"));
            }
        }
    }
    Ok(options.into_iter().collect())
}

/// Gives a villager these offers in place of its own. The player trading with it sees them.
fn replace(
    host: &mut dyn ServerHost,
    villager: MerchantRef,
    offers: Vec<MerchantOffer>,
) -> Result<(), &'static str> {
    let had = villager.offers(host).ok_or("failed")?.len();
    let has = offers.len();
    for (index, offer) in offers.into_iter().enumerate() {
        let done = if index < had {
            villager.set_offer(host, index as u32, offer)
        } else {
            villager.add_offer(host, offer)
        };
        if done != Ok(true) {
            return Err("failed");
        }
    }
    for index in (has..had).rev() {
        villager.remove_offer(host, index as u32);
    }
    Ok(())
}

/// What `villager` thinks of the player `id`, with the game's weights.
fn reputation(villager: &Compound, id: u128) -> i32 {
    let about = [96, 64, 32, 0].map(|shift| (id >> shift) as i32);
    GOSSIPS
        .iter()
        .map(|&(kind, weight)| weight * gossip(villager, about, kind))
        .sum()
}

/// How the first payment changes for a player, as the game does it when the trading screen opens:
/// by reputation, and as a Hero of the Village with an effect of this level from 0.
fn discount(reputation: i32, hero: Option<i32>, multiplier: f32, count: u32) -> i32 {
    let liked = (reputation as f32 * multiplier).floor() as i32;
    let saved = hero.map_or(0, |level| {
        let part = f64::from(0.3 + 0.0625 * level as f32);
        ((part * f64::from(count)).floor() as i32).max(1)
    });
    -liked - saved
}

fn describe(host: &dyn ServerHost, offer: &MerchantOffer) -> Text {
    let mut line = Text::literal("").append(stack(host, &offer.base_cost_a.stack));
    if let Some(cost) = &offer.cost_b {
        line = line
            .append(Text::literal(" + "))
            .append(stack(host, &cost.stack));
    }
    line.append(Text::literal(" -> "))
        .append(stack(host, &offer.result))
}

fn stack(host: &dyn ServerHost, stack: &ItemStack) -> Text {
    let count = Text::literal(format!("{}x ", stack.count()));
    match host.hover_name_text(stack) {
        Ok(name) => count.append(name),
        Err(_) => count,
    }
}

fn number(value: u32) -> Text {
    Text::literal(value.to_string())
}

fn message(key: &str, arguments: Vec<Text>) -> Text {
    Text::translate(format!("commands.villagers_in_a_box.{key}"), arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::text;

    #[test]
    fn a_cured_villager_likes_its_healer() {
        let me = 0x0000_0001_0000_0002_0000_0003_ffff_fffc_u128;
        let entry = |kind: &str, value: i32| {
            Tag::Compound(Compound::from([
                ("Target".into(), Tag::IntArray(vec![1, 2, 3, -4])),
                ("Type".into(), text(kind)),
                ("Value".into(), Tag::Int(value)),
            ]))
        };
        let gossips = vec![entry("major_positive", 20), entry("minor_positive", 25)];
        let villager = Compound::from([("Gossips".into(), Tag::List(gossips))]);
        assert_eq!(reputation(&villager, me), 125);
        assert_eq!(reputation(&villager, 7), 0);
    }

    /// The numbers of the game's own tests.
    #[test]
    fn prices_change_as_in_the_game() {
        assert_eq!(discount(0, None, 0.2, 10), 0);
        assert_eq!(discount(50, None, 0.2, 10), -10);
        assert_eq!(discount(-30, None, 0.2, 10), 6);
        assert_eq!(discount(0, Some(0), 0.2, 10), -3);
        assert_eq!(discount(0, Some(0), 0.2, 1), -1);
        assert_eq!(discount(0, Some(2), 0.2, 10), -4);
        assert_eq!(discount(25, Some(0), 0.2, 10), -8);
    }
}
