//! The market stall: one villager who makes a chosen trade whenever it is paid.
//!
//! It holds payment in five slots and what was bought in five more. Hoppers put payment in through
//! the top and the sides, and take goods out through the bottom. Two more slots are for upgrades.
use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent,
    BlockEntityUpdateTagEvent, BlockPart, CanPlaceItemEvent, ClientHost, Host, ItemKey, ItemStack,
    LevelRef, MenuButtonEvent, MenuContainer, MenuPart, MenuSlotRulesEvent, MerchantOffer,
    MerchantRef, ModContainer, Registrar, Screen, ScreenClickEvent, ScreenDrawEvent, ScreenEvent,
    ScreenTooltipEvent, ServerHost,
};

use crate::housing::{Home, hush, residents};
use crate::nbt::{Compound, Tag, field};
use crate::screen::{self, ROW};
use crate::slots::{shrink, store, take};
use crate::stock::int;
use crate::upgrades::{Kind, PERIOD, Upgrades};

const MENU: &str = "villagers_in_a_box:market_stall";
/// With a second payment, the first one gets this many of the payment slots.
const FIRST_PAYMENT: usize = 3;

/// Saved: the number of the chosen offer, and a copy of it for clients and hoppers.
const CHOSEN: &str = "Offer";
const SHOWN: &str = "Shown";
/// The parts of the copy: the payments and the goods.
const PARTS: [&str; 3] = ["A", "B", "Result"];

const PREVIOUS: i32 = 0;
const NEXT: i32 = 1;

/// Payment items by id. A hopper asks what a slot takes without a `Host` to look an id up with.
static PAYMENTS: Mutex<BTreeMap<String, ItemKey>> = Mutex::new(BTreeMap::new());

pub fn register(r: &mut dyn Registrar) {
    let villager_box = r.item_key(crate::ITEM);
    let block = r.block_key(Home::MarketStall.block());
    r.block_part(block, crate::nursery::MoveIn { villager_box });
    let kind = r
        .block_entity_type("market_stall")
        .blocks(&["market_stall"])
        .build();
    let upgrades = Upgrades::register(r, MENU, 2 * ROW, &[Kind::Silence, Kind::Speed]);
    r.block_entity_part(&kind, MarketStall { upgrades })
        .expect("the market stall is this mod's block entity type");
    r.menu_part(MENU, PaymentOnly { upgrades });
    let payment: Vec<usize> = (0..ROW).collect();
    let goods: Vec<usize> = (ROW..2 * ROW).collect();
    // By direction: down, up, north, south, west, east.
    let faces = std::array::from_fn(|face| if face == 0 { &goods } else { &payment }.clone());
    r.block_container(
        &block,
        ModContainer {
            slots: upgrades.slots(),
            faces,
            inputs: payment,
            outputs: goods,
            menu: Some(MENU.into()),
        },
    );
}

/// One part of the offer copied in a stall's data.
fn shown<'a>(stall: &'a Compound, part: &str) -> Option<&'a Compound> {
    let Tag::Compound(offer) = field(stall, SHOWN)? else {
        return None;
    };
    match field(offer, part)? {
        Tag::Compound(stack) => Some(stack),
        _ => None,
    }
}

/// The id of the payment that belongs in `slot`.
fn payment(stall: &Compound, slot: usize) -> Option<String> {
    let second = slot >= FIRST_PAYMENT && shown(stall, "B").is_some();
    let cost = shown(stall, if second { "B" } else { "A" })?;
    match field(cost, "id")? {
        Tag::String(id) if slot < ROW => Some(id.to_string_lossy()),
        _ => None,
    }
}

struct PaymentOnly {
    upgrades: Upgrades,
}

#[mod_api::horizon_part]
impl MenuPart for PaymentOnly {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main || self.upgrades.rule(event) {
            return;
        }
        let stall = || {
            let level = host.level(host.dimension())?;
            host.block_entity(level, event.context.pos?)?.data(host)
        };
        event.may_place &= stall()
            .and_then(|stall| payment(&stall, event.slot))
            .is_some_and(|id| event.stack.item().id(host) == id);
    }
}

struct MarketStall {
    upgrades: Upgrades,
}

/// Asked for by `BlockEntityPart`; the nursery's `MoveIn` answers the clicks.
#[mod_api::horizon_part]
impl BlockPart for MarketStall {}

#[mod_api::horizon_part]
impl BlockEntityPart for MarketStall {
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        let id = payment(&event.entity.nbt, event.slot as usize);
        let payments = PAYMENTS.lock().unwrap_or_else(PoisonError::into_inner);
        Some(id.is_some_and(|id| payments.get(&id) == Some(&event.stack.item())))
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
        let mut items = event.entity.items.clone();
        let upgrades = self.upgrades.installed(&items);
        hush(host, level, event.pos, upgrades.silent);
        let more = |host: &mut dyn ServerHost, items: &mut Vec<Option<ItemStack>>| {
            let stall = &event.entity.nbt;
            look(host, level, event.pos, stall, items, upgrades.pace)
        };
        let mut look = more(host, &mut items);
        let traded = look.status == Status::Traded;
        for _ in 1..trades(now / PERIOD, upgrades.pace) {
            if look.status != Status::Traded {
                break;
            }
            look = more(host, &mut items);
        }
        if traded {
            look.status = Status::Traded;
        }
        let news = field(&event.entity.nbt, SHOWN) != look.shown.as_ref();
        let data = look.data();
        if !traded && !news && event.entity.data == data {
            return;
        }
        if traded {
            event.entity.items = items;
        }
        event.entity.data = data;
        if news {
            show(&mut event.entity.nbt, look.shown);
            host.block_entity_sync(event.pos);
        }
        *event.reply = BlockEntityTickReply::Changed;
    }

    /// The arrows of the screen choose another offer.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let (id, pos) = (event.context.id, event.context.pos);
        if id != PREVIOUS && id != NEXT {
            return;
        }
        let Some((_, offers)) = host
            .level(host.dimension())
            .and_then(|level| seller(host, level, pos))
        else {
            return;
        };
        let chosen = turned(chosen(&event.entity.nbt, offers.len()), offers.len(), id);
        event
            .entity
            .nbt
            .insert(CHOSEN.into(), Tag::Int(chosen as i32));
        show(&mut event.entity.nbt, copy(host, &offers[chosen]));
        if let Some(number) = event.entity.data.get_mut(2) {
            *number = chosen as i32 + 1;
        }
        host.block_entity_sync(pos);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        // Clients merge this, so an offer that is gone goes as an empty one.
        let offer = field(&event.entity.nbt, SHOWN).cloned();
        let offer = offer.unwrap_or_else(|| Tag::Compound(Compound::new()));
        Some(Compound::from([(SHOWN.into(), offer)]))
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen::layout(&ROWS, self.upgrades.count(), INVENTORY))
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let status = Status::read(event.data);
        screen::message(host, event, STATUS, status, event.data.get(4).copied());
        let [x, y] = event.origin;
        let Some(offer) = open_offer(host) else {
            return;
        };
        for (stack, at) in offer.iter().zip(PLACES) {
            let Some(stack) = stack else {
                continue;
            };
            event.draw.item_stack(stack, [x + at, y + OFFER], 16.0);
            if stack.count() > 1 {
                let count = stack.count().to_string();
                let left = x + at + 17.0 - event.draw.text_width(&count);
                event
                    .draw
                    .text(&count, [left, y + OFFER + 9.0], 0xFFFF_FFFF, true);
            }
        }
        event
            .draw
            .text("->", [x + 92.0, y + OFFER + 4.0], 0xFF40_4040, false);
        for (left, arrow) in [(ARROWS[0], "<"), (ARROWS[1], ">")] {
            let (left, top) = (x + left, y + OFFER);
            event.draw.fill([left, top, 14.0, 16.0], 0xFF37_3737);
            event
                .draw
                .fill([left + 1.0, top + 1.0, 12.0, 14.0], 0xFF8B_8B8B);
            event
                .draw
                .text(arrow, [left + 5.0, top + 4.0], 0xFFFF_FFFF, true);
        }
        let Some(goods) = &offer[2] else {
            return;
        };
        // An enchanted book is known by what is in it.
        let mut name = describe(host, goods);
        let name = if name.len() > 1 {
            name.split_off(1).join(", ")
        } else {
            name.concat()
        };
        let number = event.data.get(2).zip(event.data.get(3));
        let line = match number {
            Some((number, of)) => format!("{number}/{of}  {name}"),
            None => name,
        };
        let left = x + (screen::WIDTH - event.draw.text_width(&line)) / 2.0;
        event.draw.text(&line, [left, y + NAME], 0xFF40_4040, false);
    }

    fn screen_click(&self, _: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        if event.right {
            return None;
        }
        let on = |left| within(event.at, [left, OFFER, 14.0, 16.0]);
        if on(ARROWS[0]) {
            Some(PREVIOUS)
        } else if on(ARROWS[1]) {
            Some(NEXT)
        } else {
            None
        }
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        self.upgrades.tooltip(host, event);
        screen::time(host, event, STATUS, Status::read(event.data));
        let Some(offer) = open_offer(host) else {
            return;
        };
        for (stack, left) in offer.iter().zip(PLACES) {
            if let Some(stack) = stack
                && within(event.at, [left, OFFER, 16.0, 16.0])
            {
                event.lines.extend(describe(host, stack));
            }
        }
    }
}

/// The screen, top to bottom: payment, the offer, its name, the status, the goods, the inventory.
const ROWS: [f32; 2] = [18.0, 82.0];
const OFFER: f32 = 40.0;
const NAME: f32 = 59.0;
const STATUS: f32 = 70.0;
const INVENTORY: f32 = 114.0;
/// Left edges of the two payments and the goods, and of the arrows.
const PLACES: [f32; 3] = [48.0, 68.0, 112.0];
const ARROWS: [f32; 2] = [26.0, 136.0];

fn within([x, y]: [f32; 2], [left, top, width, height]: [f32; 4]) -> bool {
    (left..left + width).contains(&x) && (top..top + height).contains(&y)
}

/// The offer of the stall whose screen is open.
fn open_offer(host: &dyn ClientHost) -> Option<[Option<ItemStack>; 3]> {
    let level = host.level(host.dimension())?;
    let stall = host.block_entity(level, host.screen_pos()?)?.data(host)?;
    Some(PARTS.map(|part| ItemStack::from_nbt(host, shown(&stall, part)?)))
}

/// The item's name, then its enchantments.
fn describe(host: &dyn ClientHost, stack: &ItemStack) -> Vec<String> {
    let mut lines = vec![host.hover_name(stack)];
    let enchantments = stack.enchantments().into_iter();
    for (id, level) in enchantments.chain(stack.stored_enchantments()) {
        let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", &id));
        let name = host.translate(&format!("enchantment.{namespace}.{path}"));
        let level = host
            .translate(&format!("enchantment.level.{level}"))
            .unwrap_or_else(|| level.to_string());
        lines.push(format!("{} {level}", name.unwrap_or(id)));
    }
    lines
}

/// How many trades the stall makes in its look number `nth`: one, or more at a faster pace.
fn trades(nth: i64, pace: i32) -> i64 {
    let by = |looks: i64| looks * i64::from(pace) / PERIOD;
    by(nth + 1) - by(nth)
}

/// The number of the chosen offer of `count`.
fn chosen(stall: &Compound, count: usize) -> usize {
    usize::try_from(int(stall, CHOSEN, 0))
        .unwrap_or(0)
        .min(count.saturating_sub(1))
}

/// The offer an arrow leads to, around the ends.
fn turned(chosen: usize, count: usize, button: i32) -> usize {
    let step = if button == NEXT { 1 } else { count - 1 };
    (chosen + step) % count
}

fn show(stall: &mut Compound, offer: Option<Tag>) {
    match offer {
        Some(offer) => stall.insert(SHOWN.into(), offer),
        None => stall.remove(&SHOWN.into()),
    };
}

/// A copy of `offer` at today's price. Hoppers can then bring its payments.
fn copy(host: &dyn ServerHost, offer: &MerchantOffer) -> Option<Tag> {
    let parts = [
        offer.cost_a(host),
        offer.cost_b(),
        Some(offer.result.clone()),
    ];
    let mut payments = PAYMENTS.lock().unwrap_or_else(PoisonError::into_inner);
    for cost in parts[..2].iter().flatten() {
        payments.insert(cost.item().id(host), cost.item());
    }
    let mut copy = Compound::new();
    for (part, stack) in PARTS.into_iter().zip(parts) {
        if let Some(stack) = stack {
            copy.insert(part.into(), Tag::Compound(stack.to_nbt(host)?));
        }
    }
    Some(Tag::Compound(copy))
}

/// The villager in the stall and its offers, of which there is at least one.
fn seller(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<(MerchantRef, Vec<MerchantOffer>)> {
    let villager = residents(host, level, pos).first().copied()?;
    let villager = host.merchant(villager)?;
    let mut offers = villager.offers(host)?;
    if offers.is_empty() {
        // One that never traded has not thought of its offers yet.
        offers = crate::trades::roll(host, villager)?;
    }
    (!offers.is_empty()).then_some((villager, offers))
}

/// What one look at the stall found out.
struct Look {
    status: Status,
    shown: Option<Tag>,
    /// The number of the chosen offer from 1, and how many there are.
    number: [i32; 2],
    /// The ticks of the whole wait for a restock.
    whole: i64,
}

impl Look {
    /// The menu's data slots: which status, the seconds left, the offer's number, and the
    /// seconds of the whole wait.
    fn data(&self) -> Vec<i32> {
        let [status, seconds] = self.status.data();
        let whole = screen::seconds(self.whole);
        vec![status, seconds, self.number[0], self.number[1], whole]
    }
}

/// Makes the chosen trade if it can, changing `items` for it.
fn look(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    stall: &Compound,
    items: &mut [Option<ItemStack>],
    pace: i32,
) -> Look {
    let Some((villager, mut offers)) = seller(host, level, pos) else {
        return Look {
            status: Status::NoVillager,
            shown: None,
            number: [0, 0],
            whole: 0,
        };
    };
    let index = chosen(stall, offers.len());
    let mut wait = None;
    if offers[index].out_of_stock() {
        wait = crate::stock::refill(host, villager.entity(), pace);
        // The restock moved the prices.
        offers = villager.offers(host).unwrap_or(offers);
    }
    let offer = &offers[index];
    let status = if offer.out_of_stock() {
        Status::SoldOut(wait.map_or(0, |[left, _]| left))
    } else {
        trade(host, villager, index as u32, offer, items)
    };
    // The price depends on demand alone, which a trade doesn't change before the next restock.
    Look {
        status,
        shown: copy(host, offer),
        number: [index as i32 + 1, offers.len() as i32],
        whole: wait.map_or(0, |[_, whole]| whole),
    }
}

fn trade(
    host: &mut dyn ServerHost,
    villager: MerchantRef,
    index: u32,
    offer: &MerchantOffer,
    items: &mut [Option<ItemStack>],
) -> Status {
    let mut after = items.to_vec();
    let (payment, goods) = after[..2 * ROW].split_at_mut(ROW);
    let Some(price) = offer.cost_a_count(host) else {
        return Status::Unpaid;
    };
    let second = offer.cost_b.as_ref();
    let costs = [
        Some((&offer.base_cost_a, price)),
        second.map(|cost| (cost, cost.stack.count())),
    ];
    for (cost, count) in costs.into_iter().flatten() {
        let there: Vec<(u32, u32)> = payment
            .iter()
            .map(|slot| match slot {
                Some(stack) if cost.test(stack) => (1, stack.count()),
                _ => (0, 0),
            })
            .collect();
        let Some(taken) = take(&there, count) else {
            return Status::Unpaid;
        };
        shrink(payment, &taken);
    }
    if !store(host, goods, &offer.result) {
        return Status::Full;
    }
    let mut sold = offer.clone();
    sold.uses += 1;
    if villager.set_offer(host, index, sold) != Ok(true) {
        return Status::Unpaid;
    }
    if let Some(xp) = villager.xp(host) {
        villager.set_xp(host, xp.saturating_add(offer.xp));
    }
    items.clone_from_slice(&after);
    Status::Traded
}

/// What the stall is doing, as its screen shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    NoVillager,
    Unpaid,
    Full,
    /// Ticks until the villager can restock.
    SoldOut(i64),
    Traded,
}

impl Status {
    fn data(self) -> [i32; 2] {
        match self {
            Self::NoVillager => [1, 0],
            Self::Unpaid => [2, 0],
            Self::Full => [3, 0],
            Self::SoldOut(ticks) => [4, ((ticks + 19) / 20) as i32],
            Self::Traded => [5, 0],
        }
    }

    /// The message and seconds in data slots. None before the server's first values.
    fn read(data: &[i32]) -> Option<(&'static str, i32)> {
        let key = match data.first()? {
            1 => "needs_trader",
            2 => "needs_payment",
            3 => "goods_full",
            4 => "sold_out",
            5 => "trading",
            _ => return None,
        };
        Some((key, data.get(1).copied().unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::text;

    fn stall(costs: &[(&str, &str)]) -> Compound {
        let offer: Compound = costs
            .iter()
            .map(|&(part, id)| {
                let stack = Compound::from([("id".into(), text(id))]);
                (part.into(), Tag::Compound(stack))
            })
            .collect();
        Compound::from([(SHOWN.into(), Tag::Compound(offer))])
    }

    #[test]
    fn each_payment_has_its_own_slots() {
        let two = stall(&[("A", "minecraft:emerald"), ("B", "minecraft:book")]);
        let slots = |stall: &Compound| [0, 2, 3, 4, 5].map(|slot| payment(stall, slot));
        let (emerald, book) = (
            Some("minecraft:emerald".to_owned()),
            Some("minecraft:book".to_owned()),
        );
        assert_eq!(
            slots(&two),
            [&emerald, &emerald, &book, &book, &None].map(Clone::clone)
        );
        let one = stall(&[("A", "minecraft:emerald")]);
        assert_eq!(
            slots(&one),
            [&emerald, &emerald, &emerald, &emerald, &None].map(Clone::clone)
        );
        assert_eq!(payment(&Compound::new(), 0), None);
    }

    #[test]
    fn a_faster_stall_trades_more() {
        let in_a_minute = |pace| (100..160).map(|nth| trades(nth, pace)).sum::<i64>();
        assert_eq!(
            [20, 30, 40, 60, 80].map(in_a_minute),
            [60, 90, 120, 180, 240]
        );
        assert!((0..9).all(|nth| trades(nth, 20) == 1));
    }

    #[test]
    fn the_arrows_go_around() {
        assert_eq!(turned(0, 4, PREVIOUS), 3);
        assert_eq!(turned(3, 4, NEXT), 0);
        assert_eq!(turned(1, 4, NEXT), 2);
        assert_eq!(turned(0, 1, PREVIOUS), 0);
    }

    #[test]
    fn the_choice_stays_within_the_offers() {
        let stall = Compound::from([(CHOSEN.into(), Tag::Int(7))]);
        assert_eq!(chosen(&stall, 10), 7);
        assert_eq!(chosen(&stall, 2), 1);
        assert_eq!(chosen(&Compound::new(), 2), 0);
    }

    #[test]
    fn the_screen_reads_what_the_block_writes() {
        let read = |status: Status| Status::read(&status.data());
        assert_eq!(read(Status::SoldOut(2400)), Some(("sold_out", 120)));
        assert_eq!(read(Status::Traded), Some(("trading", 0)));
        assert_eq!(Status::read(&[]), None);
    }
}
