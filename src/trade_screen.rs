//! What the mod adds to the game's trading screen: keys to roll new trades and to pay again, and, in
//! a trading post with a find upgrade, a field to search for a trade.
//!
//! The panel lives in the player's game and asks the server, which answers what it did. Screens
//! only get to read the player's game, so what they want done waits for its next tick.
use std::sync::Mutex;

use mod_api::client::widgets::{Outcome, TextField, WidgetId, Widgets};
use mod_api::{
    ClientHost, Identifier, ItemStack, KeyConflictContext, KeyRegistration, LevelRef, PayloadId,
    PlayerRef, Registrar, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenRenderPostEvent, ScreenView, ServerHost,
    ServerboundPlayPacket, SoundPlay, ToClient, ToServer,
};

use crate::trades;

const MOD: &str = "villagers_in_a_box";
const MENU: &str = "minecraft:merchant";
/// The keys, as Controls lists them.
const REROLL: &str = "reroll";
const REFILL: &str = "refill";
/// Ticks between two questions about what the villager allows.
const ASK_EVERY: u32 = 20;
/// Ticks after which a silent server is told to the player.
const NO_ANSWER: u32 = 60;
/// The bit of the shift key.
const SHIFT: u32 = 1;
/// The most things one search looks for.
pub const MOST_WANTED: usize = 64;

/// What the two games tell each other: a word, then what goes with it.
type Words = Vec<String>;

static CHANNEL: Mutex<Option<(ToServer<Words>, ToClient<Words>)>> = Mutex::new(None);
/// What players asked, for the next tick of their level. While the game handles a player's message
/// it sets the player's open trade aside, so nobody would seem to trade with the villager.
static WAITING: Mutex<Vec<(PlayerRef, Words)>> = Mutex::new(Vec::new());
static PANEL: Mutex<Option<Panel>> = Mutex::new(None);

pub fn register(r: &mut dyn Registrar) {
    for (id, key) in [(REROLL, "key.keyboard.c"), (REFILL, "key.keyboard.space")] {
        r.register_key_mapping(
            KeyRegistration::new(id, key)
                .label(&format!("key.{MOD}.{id}"))
                .context(KeyConflictContext::Gui),
        );
    }
    let channel = r
        .payload_handlers()
        .registrar("1")
        .play_bidirectional_typed::<Words>(
            PayloadId(format!("{MOD}:trade_screen")),
            |asked, context| {
                let Ok(player) = context.player() else {
                    return Ok(());
                };
                let mut waiting = waiting();
                // One of each kind is enough, however fast the player asks.
                let again = |(who, ask): &(PlayerRef, Words)| {
                    who.uuid() == player.uuid() && ask.first() == asked.first()
                };
                if !waiting.iter().any(again) {
                    waiting.push((player, asked));
                }
                Ok(())
            },
            |answer, _| {
                if let Some(panel) = panel().as_mut() {
                    panel.told(&answer);
                }
                Ok(())
            },
        );
    *CHANNEL.lock().unwrap_or_else(|broken| broken.into_inner()) = Some(channel);
}

fn channel() -> Option<(ToServer<Words>, ToClient<Words>)> {
    let channel = CHANNEL.lock().unwrap_or_else(|broken| broken.into_inner());
    channel.clone()
}

fn panel() -> std::sync::MutexGuard<'static, Option<Panel>> {
    PANEL.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn waiting() -> std::sync::MutexGuard<'static, Vec<(PlayerRef, Words)>> {
    WAITING.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Answers, on the server, what the players in `level` asked.
pub fn answer(host: &mut dyn ServerHost, level: LevelRef) {
    let mut here = Vec::new();
    waiting().retain(|(player, ask)| match player.entity().level(host) {
        Some(at) if at == level => {
            here.push((*player, ask.clone()));
            false
        }
        // Whoever has left gets no answer.
        at => at.is_some(),
    });
    for (player, ask) in here {
        let answer = trades::asked(host, player, &ask);
        if let Some((_, to_client)) = channel() {
            let _ = to_client.send(host, player, &answer);
        }
    }
}

/// What waits for the next tick.
#[derive(Clone, Debug, PartialEq)]
enum Wish {
    Ask(Words),
    /// Pay for the chosen offer again.
    Refill,
}

struct Panel {
    widgets: Widgets,
    field: WidgetId,
    wishes: Vec<Wish>,
    /// Ticks since the screen opened.
    age: u32,
    /// Whether the villager's trades may still change, and else why not, when the server told.
    may_roll: bool,
    refusal: String,
    /// Whether the server has answered.
    answered: bool,
    /// Whether the villager's post lets the player search.
    may_search: bool,
    /// What this villager may offer, asked when the field is first used: the ids as the server
    /// tells them, then with their names.
    asked: bool,
    ids: Option<Vec<String>>,
    names: Option<Vec<Name>>,
    list: List,
    /// The last answer: its translation key and the number in it.
    notice: Option<(String, String)>,
}

/// Something a villager may offer.
#[derive(Clone, Debug, PartialEq)]
struct Name {
    /// As the player reads it, and as it is compared.
    shown: String,
    plain: String,
    /// `e:` for an enchantment, `i:` for an item sold or `b:` for one bought, and its id.
    id: String,
    icon: Option<ItemStack>,
    /// The highest level of an enchantment, or 1.
    most: u32,
    /// The lowest level wanted, when this suggestion is about one.
    level: Option<u32>,
}

impl Name {
    /// This, at `level` or better.
    fn at(&self, level: u32) -> Self {
        Self {
            level: Some(level),
            ..self.clone()
        }
    }

    /// The field's text for this one.
    fn text(&self) -> String {
        match self.level {
            Some(level) => format!("{} {level}", self.shown),
            None => self.shown.clone(),
        }
    }

    /// The word after it in the list.
    fn note(&self, host: &dyn ClientHost) -> String {
        match self.level {
            _ if self.id.starts_with("b:") => words(host, "buys"),
            Some(level) if level < self.most => words(host, "or_better"),
            None if self.most > 1 => words(host, "levels").replace("%s", &self.most.to_string()),
            _ => words(host, "sells"),
        }
    }
}

/// The suggestions under the field.
#[derive(Clone, Debug, Default, PartialEq)]
struct List {
    names: Vec<Name>,
    selected: usize,
    /// The first one that shows.
    first: usize,
    /// Whether the player picked the selected one, not only typed.
    picked: bool,
    open: bool,
}

/// The most suggestions that show at once.
const ROWS: usize = 9;
/// With so many enchantments left, or fewer, each one's levels are listed too.
const FEW: usize = 3;

impl List {
    fn chosen(&self) -> Option<&Name> {
        self.names.get(self.selected)
    }

    /// Selects the next one, or the one before, going round.
    fn step(&mut self, forward: bool) {
        let count = self.names.len();
        if count == 0 {
            return;
        }
        let by = if forward { 1 } else { count - 1 };
        self.selected = (self.selected + by) % count;
        self.first = self
            .first
            .clamp((self.selected + 1).saturating_sub(ROWS), self.selected);
    }

    fn scroll(&mut self, down: bool) {
        let last = self.names.len().saturating_sub(ROWS);
        self.first = match down {
            true => (self.first + 1).min(last),
            false => self.first.saturating_sub(1),
        };
    }
}

impl Panel {
    fn new(host: &dyn ClientHost) -> Self {
        let mut widgets = Widgets::new();
        let mut field = TextField::new([0.0; 4], 48);
        field.message = words(host, "search");
        let field = widgets.add_text_field(field);
        Self {
            widgets,
            field,
            wishes: Vec::new(),
            age: 0,
            may_roll: false,
            refusal: String::new(),
            answered: false,
            may_search: false,
            asked: false,
            ids: None,
            names: None,
            list: List::default(),
            notice: None,
        }
    }

    /// Takes in an answer of the server.
    fn told(&mut self, answer: &[String]) {
        let word = |nth: usize| answer.get(nth).map_or("", String::as_str);
        if !self.answered {
            self.answered = true;
            self.notice = None;
        }
        match word(0) {
            "may" => {
                self.refusal = word(1).into();
                self.may_roll = self.refusal.is_empty();
                self.may_search = word(2) == "true";
            }
            "options" => self.ids = Some(answer[1..].to_vec()),
            "notice" => self.notice = Some((word(1).into(), word(2).into())),
            _ => {}
        }
    }

    fn typing(&self) -> bool {
        self.may_roll && self.may_search && self.widgets.focused() == Some(self.field)
    }

    fn value(&self) -> &str {
        let field = self.widgets.text_field(self.field);
        field.map_or("", TextField::value)
    }

    /// Whether there is one to search for.
    fn ready(&self) -> bool {
        !self.list.names.is_empty() && (self.list.picked || !self.value().trim().is_empty())
    }

    fn listing(&self) -> bool {
        self.typing() && self.list.open && !self.list.names.is_empty()
    }

    /// Names what the server told, once.
    fn learn(&mut self, host: &dyn ClientHost) {
        if let Some(ids) = self.ids.take() {
            self.names = Some(names(host, &ids));
            self.look_up();
        }
    }

    fn look_up(&mut self) {
        let names = self.names.as_deref().unwrap_or_default();
        self.list = look_up(names, self.value());
    }

    /// Writes the selected suggestion in the field.
    fn complete(&mut self) {
        self.list.picked = true;
        if let Some(text) = self.list.chosen().map(Name::text)
            && let Some(field) = self.widgets.text_field_mut(self.field)
        {
            field.set_value(&text);
        }
    }

    /// The end of the suggestion, for the text typed so far, or what the field is for.
    fn hint(&self, host: &dyn ClientHost) -> Option<String> {
        let typed = self.value();
        if typed.is_empty() {
            return (!self.typing()).then(|| words(host, "search"));
        }
        let name = self.list.chosen().filter(|_| self.listing())?;
        let text = name.text();
        let begins = text.to_lowercase().starts_with(&typed.to_lowercase());
        begins.then(|| text.chars().skip(typed.chars().count()).collect())
    }

    /// Puts everything above the window, which is as wide as `rect` says.
    fn place(&mut self, host: &dyn ClientHost, rect: [f32; 4]) {
        let hint = self.hint(host);
        let field = place(rect);
        if let Some(widget) = self.widgets.text_field_mut(self.field) {
            widget.rect = if self.may_search { field } else { [0.0; 4] };
            widget.active = self.may_search && self.may_roll;
            widget.suggestion = hint;
        }
    }

    fn act(&mut self, host: &dyn ClientHost, outcome: Outcome) {
        match outcome {
            Outcome::Submitted(_) => self.search(host),
            Outcome::Changed(_) => {
                self.look_up();
                self.notice = None;
            }
            _ => {}
        }
    }

    fn roll(&mut self) {
        self.wishes.push(Wish::Ask(vec!["reroll".into()]));
    }

    /// Searches for the selected suggestion, and leaves the field: C and space are keys again.
    fn search(&mut self, host: &dyn ClientHost) {
        if !self.ready() {
            return;
        }
        self.complete();
        self.widgets.set_focus(host, None);
        if let Some(name) = self.list.chosen() {
            let level = name.level.unwrap_or(1).to_string();
            // Told that it is already here, the player who insists wants another one.
            let here = self
                .notice
                .as_ref()
                .is_some_and(|(key, _)| key == "found_at_once");
            let word = if here { "another" } else { "find" };
            let ask = vec![word.into(), level, name.id.clone()];
            self.wishes.push(Wish::Ask(ask));
        }
    }

    /// The line over the window: the last answer, that the typed text is none of the trades, or the
    /// key that rolls new ones.
    fn line(&self, host: &dyn ClientHost) -> Option<String> {
        if !self.refusal.is_empty() {
            return Some(words(host, &self.refusal));
        }
        if let Some((key, number)) = &self.notice {
            return Some(words(host, key).replace("%s", number));
        }
        let unknown = self.typing() && self.names.is_some() && self.list.names.is_empty();
        if unknown {
            return Some(words(host, "unknown"));
        }
        self.may_roll.then(|| roll_hint(host)).flatten()
    }

    /// Where the suggestions are, over the window, and the one under `at`.
    fn rows(&self, rect: [f32; 4]) -> [f32; 4] {
        let [x, top, ..] = place(rect);
        let count = self.list.names.len().min(ROWS);
        [x, top + HIGH, LIST_WIDE, count as f32 * ROW]
    }

    fn row_at(&self, rect: [f32; 4], [mx, my]: [f32; 2]) -> Option<usize> {
        let [x, y, wide, high] = self.rows(rect);
        let inside = mx >= x && mx < x + wide && my >= y && my < y + high;
        (self.listing() && inside).then(|| self.list.first + ((my - y) / ROW) as usize)
    }

    fn draw_list(&mut self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        if !self.listing() {
            return;
        }
        // The mouse selects with a click only: on its way to a button it crosses other rows.
        let under = self.row_at(event.screen.rect, event.screen.mouse);
        let area = self.rows(event.screen.rect);
        let [x, y, wide, high] = area;
        event
            .draw
            .fill([x - 1.0, y - 1.0, wide + 2.0, high + 2.0], 0xFFA0_A0A0);
        event.draw.fill(area, 0xFF10_1010);
        let shown = self.list.names.iter().enumerate();
        for (nth, name) in shown.skip(self.list.first).take(ROWS) {
            let top = y + (nth - self.list.first) as f32 * ROW;
            let selected = nth == self.list.selected;
            if selected {
                event.draw.fill([x, top, wide, ROW], 0xFF3A_3A3A);
            } else if under == Some(nth) {
                event.draw.fill([x, top, wide, ROW], 0xFF26_2626);
            }
            if let Some(icon) = &name.icon {
                event.draw.item_stack(icon, [x + 1.0, top + 1.0], 10.0);
            }
            let color = if selected { 0xFFFF_FF00 } else { 0xFFE0_E0E0 };
            event
                .draw
                .text(&name.text(), [x + 14.0, top + 2.0], color, true);
            let note = name.note(host);
            let at = x + wide - 3.0 - event.draw.text_width(&note);
            event.draw.text(&note, [at, top + 2.0], 0xFF80_8080, true);
        }
        // How far down the list is, when it doesn't all fit.
        let count = self.list.names.len();
        if count > ROWS {
            let [from, long] = [self.list.first, ROWS].map(|n| high * n as f32 / count as f32);
            event
                .draw
                .fill([x + wide - 1.0, y + from, 1.0, long], 0xFFFF_FFFF);
        }
    }
}

/// Which key rolls new trades. None without one.
fn roll_hint(host: &dyn ClientHost) -> Option<String> {
    let (key, _) = host.mod_key(MOD, REROLL)?;
    if key == "key.keyboard.unknown" {
        return None;
    }
    let key = key.rsplit('.').next().unwrap_or_default().to_uppercase();
    Some(words(host, "reroll").replace("%s", &key))
}

/// The text of one of this screen's keys, else of one of the command's.
fn words(host: &dyn ClientHost, key: &str) -> String {
    host.translate(&format!("trade.{MOD}.{key}"))
        .or_else(|| host.translate(&format!("commands.{MOD}.{key}")))
        .unwrap_or_else(|| key.to_owned())
}

const HIGH: f32 = 18.0;
/// A suggestion, and how wide they are: enough for a long name and a word after it.
const ROW: f32 = 12.0;
const LIST_WIDE: f32 = 212.0;
/// Room for the line of text over the field, or over the window without one.
const LINE: f32 = 11.0;

/// Where the field goes: over the window, as wide as it.
fn place([x, y, width, _]: [f32; 4]) -> [f32; 4] {
    let top = (y - HIGH - 3.0).max(LINE);
    [x, top, width, HIGH]
}

/// The top of the line of text.
fn line_top(rect: [f32; 4], may_search: bool) -> f32 {
    if may_search {
        place(rect)[1] - LINE
    } else {
        (rect[1] - LINE).max(0.0)
    }
}

fn is_trading(screen: &ScreenView<'_>) -> bool {
    screen.menu == Some(MENU)
}

pub fn draw(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !is_trading(event.screen) {
        return;
    }
    let mut panel = panel();
    let panel = panel.get_or_insert_with(|| Panel::new(host));
    panel.learn(host);
    panel.place(host, event.screen.rect);
    // Without a size the field would still be drawn.
    if panel.may_search {
        let _ = panel.widgets.draw(event.draw, host, event.screen.mouse);
    }
    if let Some(line) = panel.line(host) {
        let [x, ..] = event.screen.rect;
        let top = line_top(event.screen.rect, panel.may_search) + 1.0;
        event.draw.text(&line, [x + 1.0, top], 0xFFFF_FFFF, true);
    }
    panel.draw_list(host, event);
}

/// The part of the screen the panel covers, for the mods that list recipes beside it.
pub fn covered(screen: &ScreenView<'_>) -> Option<[f32; 4]> {
    if !is_trading(screen) {
        return None;
    }
    let may_search = panel().as_ref()?.may_search;
    let [x, y, width, _] = screen.rect;
    let top = line_top(screen.rect, may_search);
    Some([x, top, width, (y - top).max(0.0)])
}

/// Whether the press was for the panel.
pub fn pressed(host: &dyn ClientHost, event: &ScreenMouseButtonPressedPreEvent<'_>) -> bool {
    let mut panel = panel();
    let Some(panel) = panel.as_mut().filter(|_| is_trading(event.screen)) else {
        return false;
    };
    if let Some(row) = panel.row_at(event.screen.rect, event.screen.mouse) {
        panel.list.selected = row;
        panel.notice = None;
        panel.complete();
        // Its levels come next.
        if panel
            .list
            .chosen()
            .is_some_and(|name| name.level.is_none() && name.most > 1)
        {
            panel.look_up();
            panel.list.picked = true;
        } else {
            // Nothing is left to choose.
            panel.list.open = false;
        }
        return true;
    }
    panel.place(host, event.screen.rect);
    let outcome =
        panel
            .widgets
            .mouse_pressed(host, event.screen.mouse, event.button, event.modifiers);
    panel.act(host, outcome);
    if panel.typing() {
        panel.list.open = true;
        if !panel.asked {
            panel.asked = true;
            panel.wishes.push(Wish::Ask(vec!["options".into()]));
        }
    }
    outcome.handled()
}

/// Whether the wheel turned over the suggestions.
pub fn scrolled(screen: &ScreenView<'_>, by: f64) -> bool {
    let mut panel = panel();
    let Some(panel) = panel.as_mut().filter(|_| is_trading(screen)) else {
        return false;
    };
    let over = panel.row_at(screen.rect, screen.mouse).is_some();
    if over && by != 0.0 {
        panel.list.scroll(by < 0.0);
    }
    over
}

/// Whether the release ends a press that was for the panel.
pub fn released(button: i32) -> bool {
    panel()
        .as_mut()
        .is_some_and(|panel| panel.widgets.mouse_released(button).handled())
}

/// Whether the key was for the panel.
pub fn key(host: &dyn ClientHost, event: &ScreenKeyPressedPreEvent<'_>) -> bool {
    if !is_trading(event.screen) {
        return false;
    }
    let mut panel = panel();
    let Some(panel) = panel.as_mut() else {
        return false;
    };
    if panel.typing() {
        match event.key {
            // As in the chat: the first press completes, the next ones go on to the others.
            "key.keyboard.tab" => {
                panel.notice = None;
                if panel.list.picked {
                    panel.list.step(event.modifiers & SHIFT == 0);
                }
                panel.complete();
                panel.list.open = true;
                return true;
            }
            "key.keyboard.down" | "key.keyboard.up" => {
                panel.notice = None;
                if panel.list.picked || event.key.ends_with("up") || !panel.value().is_empty() {
                    panel.list.step(event.key.ends_with("down"));
                }
                panel.list.picked = true;
                panel.list.open = true;
                return true;
            }
            "key.keyboard.escape" if panel.listing() => {
                panel.widgets.set_focus(host, None);
                return true;
            }
            _ => {}
        }
        let outcome = panel.widgets.key_pressed(host, event.key, event.modifiers);
        panel.act(host, outcome);
        // What is typed is not for the screen, whose keys would close it or move items.
        return event.key != "key.keyboard.escape";
    }
    let is = |id: &str| host.key_mapping_matches(MOD, id, event.key, event.modifiers);
    if is(REFILL) {
        if !panel.wishes.contains(&Wish::Refill) {
            panel.wishes.push(Wish::Refill);
        }
        return true;
    }
    if is(REROLL) && panel.may_roll {
        if !event.repeat {
            click(host);
            panel.roll();
        }
        return true;
    }
    false
}

/// Whether the character went into the field.
pub fn typed(host: &dyn ClientHost, event: &ScreenCharTypedPreEvent<'_>) -> bool {
    if !is_trading(event.screen) {
        return false;
    }
    let mut panel = panel();
    let Some(panel) = panel.as_mut().filter(|panel| panel.typing()) else {
        return false;
    };
    let outcome = panel.widgets.char_typed(host, event.c);
    panel.act(host, outcome);
    true
}

/// Does what waits, and forgets the panel once the screen is closed.
pub fn tick(host: &mut dyn ClientHost) {
    let mut wishes = {
        let mut panel = panel();
        let Some(open) = panel.as_mut() else {
            return;
        };
        let trading = host
            .screen_menu()
            .and_then(|menu| menu.kind(host))
            .flatten()
            .is_some_and(|kind| kind == MENU);
        if !trading {
            *panel = None;
            return;
        }
        let mut wishes = std::mem::take(&mut open.wishes);
        if !open.answered && open.age == NO_ANSWER {
            open.notice = Some(("no_answer".into(), String::new()));
        }
        if open.age.is_multiple_of(ASK_EVERY) {
            wishes.push(Wish::Ask(vec!["look".into()]));
        }
        open.age += 1;
        wishes
    };
    for wish in wishes.drain(..) {
        match wish {
            Wish::Ask(ask) => {
                if let Some((to_server, _)) = channel() {
                    let sent = to_server.send(host, &ask);
                    if let (Err(error), Some(panel)) = (sent, panel().as_mut()) {
                        panel.notice = Some(("no_answer".into(), format!("{error:?}")));
                    }
                }
            }
            Wish::Refill => {
                let _ = refill(host);
            }
        }
    }
}

/// Chooses the chosen offer again, as a click on it does: the server puts the payment in.
fn refill(host: &mut dyn ClientHost) -> Option<()> {
    let menu = host.screen_menu()?;
    let index = menu.merchant_selected_trade(host).ok()??;
    let offers = menu.merchant_offers(host).ok()??;
    if index >= offers.len() {
        return None;
    }
    let id = Identifier::parse("minecraft:select_trade").ok()?;
    let body = crate::click::varint(u32::try_from(index).ok()?);
    host.send_packet(ServerboundPlayPacket::new(id, body))
        .ok()?;
    click(host);
    Some(())
}

fn click(host: &dyn ClientHost) {
    host.play_local_sound(&SoundPlay::ui("minecraft:ui.button.click"), 0);
}

/// The names of what the server says this villager may offer, in the player's language and order.
fn names(host: &dyn ClientHost, ids: &[String]) -> Vec<Name> {
    let stack = |id: &str| {
        let key = host.item_key(&Identifier::parse(id).ok()?)?;
        Some(ItemStack::of(key))
    };
    let enchantments = host.enchantments();
    let name = |whole: &String| {
        let (kind, id) = whole.split_once(':')?;
        let (shown, icon) = if kind == "e" {
            let shown = host.translate(&format!("enchantment.{}", id.replace(':', ".")));
            (
                shown.unwrap_or_else(|| id.into()),
                stack("minecraft:enchanted_book"),
            )
        } else {
            let stack = stack(id)?;
            (host.hover_name(&stack), Some(stack))
        };
        let known = enchantments
            .iter()
            .find(|known| kind == "e" && known.id == id);
        Some(Name {
            most: known.map_or(1, |known| known.max_level),
            level: None,
            plain: plain(&shown),
            shown,
            id: whole.clone(),
            icon,
        })
    };
    let mut names: Vec<Name> = ids.iter().filter_map(name).collect();
    names.sort_by(|a, b| (&a.plain, &a.id).cmp(&(&b.plain, &b.id)));
    names
}

/// Small letters without accents, so that `afiacao` finds `Afiação`.
fn plain(text: &str) -> String {
    let bare = |c: char| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        c => c,
    };
    text.trim().to_lowercase().chars().map(bare).collect()
}

/// The names for what is `typed`: first those that start with it, then those with a word that does,
/// then those that have it in them. All of them for nothing. The levels follow an enchantment that
/// is typed whole, or when few are left. A number at the end leaves only that level or better.
fn look_up(names: &[Name], typed: &str) -> List {
    let typed = plain(typed);
    let (wanted, level) = match typed.rsplit_once(' ') {
        Some((name, level)) if !name.trim().is_empty() => match level.parse() {
            Ok(level) => (name.trim(), Some(level)),
            Err(_) => (typed.as_str(), None),
        },
        _ => (typed.as_str(), None),
    };
    let rank = |name: &Name| {
        let word = || name.plain.split(' ').any(|word| word.starts_with(wanted));
        match () {
            () if name.plain.starts_with(wanted) => Some(0),
            () if word() => Some(1),
            () if name.plain.contains(wanted) => Some(2),
            () => None,
        }
    };
    let mut fits: Vec<(u8, &Name)> = names
        .iter()
        .filter_map(|name| Some((rank(name)?, name)))
        .collect();
    fits.sort_by_key(|(rank, _)| *rank);
    let few = fits.iter().filter(|(_, name)| name.most > 1).count() <= FEW;
    let names = fits.into_iter().flat_map(|(_, name)| match level {
        // The number says nothing about an item.
        Some(_) if !name.id.starts_with("e:") => vec![name.clone()],
        Some(level) => (level..=name.most).map(|level| name.at(level)).collect(),
        None if few || name.plain == wanted => {
            let levels = (2..=name.most).rev().map(|level| name.at(level));
            std::iter::once(name.clone()).chain(levels).collect()
        }
        None => vec![name.clone()],
    });
    List {
        names: names.collect(),
        open: true,
        ..List::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_names() -> Vec<Name> {
        [
            ("Afiação", "e:minecraft:sharpness"),
            ("Remendo", "e:minecraft:mending"),
            ("Espada de Diamante", "i:minecraft:diamond_sword"),
            ("Espada de Ferro", "i:minecraft:iron_sword"),
            ("Livro", "i:minecraft:book"),
            ("Livro Encantado", "i:minecraft:enchanted_book"),
        ]
        .map(|(shown, id)| Name {
            shown: shown.into(),
            plain: plain(shown),
            id: id.into(),
            icon: None,
            most: if id.ends_with("sharpness") { 5 } else { 1 },
            level: None,
        })
        .to_vec()
    }

    fn shown(typed: &str) -> Vec<String> {
        let list = look_up(&some_names(), typed);
        list.names.iter().map(Name::text).collect()
    }

    #[test]
    fn a_name_is_found_without_accents_or_all_its_letters() {
        assert_eq!(shown("AFIACAO")[0], "Afiação");
        assert_eq!(shown("encantado"), ["Livro Encantado"]);
        assert_eq!(shown("espada").len(), 2);
        assert!(shown("  ").len() >= some_names().len());
        assert!(shown("xyz").is_empty());
        // What starts with it comes before what only has it: Remendo, then Espada de Ferro.
        assert_eq!(shown("re")[0], "Remendo");
    }

    #[test]
    fn the_levels_of_an_enchantment_are_listed() {
        let levels = [
            "Afiação",
            "Afiação 5",
            "Afiação 4",
            "Afiação 3",
            "Afiação 2",
        ];
        assert_eq!(shown("afi"), levels);
        assert_eq!(shown("afi 4"), ["Afiação 4", "Afiação 5"]);
        assert!(shown("afi 6").is_empty());
        assert_eq!(shown("remendo"), ["Remendo"]);
        assert_eq!(shown("espada de ferro 3"), ["Espada de Ferro"]);
        assert!(shown("4").is_empty());
    }

    #[test]
    fn levels_wait_until_few_are_left_or_one_is_whole() {
        let one = some_names().remove(0);
        let named = |shown: &str| Name {
            shown: shown.into(),
            plain: plain(shown),
            ..one.clone()
        };
        let many = ["Proteção", "Proteção A", "Proteção B", "Proteção C"].map(named);
        assert_eq!(look_up(&many, "prot").names.len(), 4);
        assert_eq!(look_up(&many, "").names.len(), 4);
        assert_eq!(look_up(&many, "proteção").names.len(), 8);
    }

    #[test]
    fn the_selected_suggestion_is_always_in_sight() {
        let name = some_names().remove(0);
        let mut list = List {
            names: vec![name; ROWS + 3],
            ..List::default()
        };
        list.step(false);
        assert_eq!((list.selected, list.first), (ROWS + 2, 3));
        list.step(true);
        assert_eq!((list.selected, list.first), (0, 0));
        for _ in 0..20 {
            list.scroll(true);
        }
        assert_eq!(list.first, 3);
        List::default().step(true);
    }

    #[test]
    fn the_panel_is_as_wide_as_the_window() {
        let window = [50.0, 40.0, 276.0, 166.0];
        let [x, y, width, high] = place(window);
        assert_eq!([x, width], [50.0, 276.0]);
        assert!(y + high <= 40.0);
        // The line stands over the field, and over the window without one.
        assert_eq!(line_top(window, true), y - LINE);
        assert!(line_top(window, false) > y && line_top(window, false) + LINE <= 40.0);
    }
}
