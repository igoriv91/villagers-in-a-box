# Villagers in a Box

A mod for [Horizon](https://github.com/horizon-rust/horizon) (Minecraft in Rust). Carry villagers in your inventory
with their trades, and put them to work in compact blocks: trading, breeding, farming, fishing, iron and more.

Inspired by the idea of Easy Villagers, a mod for Minecraft Java Edition. This is original work, not a port: it has none
of that mod's code, textures, models, sounds or text, and it has no connection with its author.

## Use

- **Pick up:** sneak and right-click a villager with an empty main hand.
- **Let out:** right-click a block with the item. The item is used up in creative too: it holds one villager.
- **In the trading screen:**
  - `C` rolls new trades for a villager that has never traded.
  - `Space` puts in the payment for the chosen offer again. Hold it to go on.
  - In a trading post with a find upgrade there is also a search field. It suggests what the villager's profession may offer as a novice, in your
    language: Tab, the arrows or a click choose, and Enter searches. A number at the end is the lowest level
    (`sharpness 4`). Searching for what is already there says so; searching again finds another one.
  - Both keys can be changed in Options > Controls.
- **Search trades** (operator level 2, looking at a villager that has never traded):
  - `/findtrade enchant <enchantment> [min_level]`
  - `/findtrade item <item>`
  - `/findtrade reroll`

A search makes at most 1000 rolls. If nothing matches, the villager keeps the last roll.

- **Trading post:** place it and right-click it with a boxed adult villager and with a workstation, in any order. The
  villager takes the profession of the workstation, which stands before it like a counter. Right-click the post, or the
  villager inside, to trade. Without a workstation the villager does not work, and says which one it needs.
  Another workstation takes the place of the first, and changes the profession. A villager that has traded keeps its
  profession, so it takes only that one's workstation. Sneak and right-click the workstation with empty hands to
  take the workstation out: a villager that never traded loses its profession, so putting it back rolls new trades.
  Workstations that other mods add for their own professions work too.
  Sneak and right-click the villager to take it back, or break the post: both give you the villager in a box.
- **Nursery:** right-click it with two boxed adult villagers, then right-click it again to open it. It holds food in
  five slots and babies, in boxes, in five more. The parents eat 6 bread, or 24 carrots, potatoes or beetroots, and
  have a baby on their own; then they rest for 5 minutes. A baby grows up in 20 minutes once let out.
  Hoppers put food in through the top and the sides, and take babies out through the bottom.
- **Daycare:** right-click it to open it, and put boxed babies in the top row. After 20 minutes they are adults in the
  bottom row, still in their boxes. Five grow at a time. Hoppers put babies in through the top and the sides, and take
  adults out through the bottom, so a hopper from a nursery to a daycare does the rest.
- **Market stall:** right-click it with a boxed villager who has a profession, then right-click it again to open it.
  Choose an offer with the arrows. Once a second, the villager makes that trade if the payment is there. When an offer
  takes two payments, the first three slots are for the first one and the last two for the second.
  Hoppers put payment in through the top and the sides, and take goods out through the bottom.
  It restocks like a trading post. The villager gains experience, but goes up a level only when you trade with it
  yourself, one level a trade: take it to a trading post for that.
- **Iron farm:** right-click it with a boxed adult villager, with or without a profession, then right-click it
  again to open it. It also needs a zombie to scare the villager: before placing the farm, right-click a zombie with it to
  catch it. Break the farm to get it back with the zombie inside. Every 40 seconds, about as often as in a farm built
  without mods, it gets what one iron golem drops: 3 to 5 iron ingots and up to 2 poppies.
  Hoppers take them out through the bottom.
- **Healer:** right-click a zombie with it to catch it, place it, and right-click it with a boxed adult villager. Then
  right-click it again to open it, and put in a splash potion of weakness and a golden apple. The zombie bites the
  villager, who is cured in 3 to 5 minutes and gives a discount to the player who moved it in, as in vanilla. Sneak and
  right-click the villager to take it back. A second cure for the same player would change nothing, so none starts.
  Broken during a cure, it gives the villager back as it was, without the potion and the apple.
  Hoppers put potions and apples in through the top and the sides.
- **Crop farm:** right-click it with a boxed farmer, with a hoe, and with wheat seeds, beetroot seeds, a carrot or a potato. That one
  seed is never used up; another kind takes its place and it comes back to you. The farmer harvests as often as in a field
  of 9 by 9 with water in the middle: every 38 seconds, or 25 for beetroots. A harvest gives what one plant does in
  vanilla, less the seed planted again, and wears the hoe. Fortune on the hoe gives more seeds, carrots and potatoes, as in vanilla.
  Right-click it to open it; hoppers put hoes in through the top and the sides, and take the harvest out through the bottom.
- **Ranch:** right-click an adult sheep with it to catch it, place it, and right-click it with a boxed shepherd and with
  shears. The shepherd shears the sheep whenever its wool has grown back, every 52 seconds, as long as a sheep on grass takes
  in vanilla on average. It gives what shearing gives in vanilla, 1 to 3 wool in the sheep's colour, and wears the shears.
  Right-click the ranch with a dye to colour the sheep, shorn or not.
  Hoppers put shears in through the top and the sides, and take the wool out through the bottom. Break the ranch to get it
  back with the sheep inside.
- **Bakery:** right-click it with a boxed farmer, then right-click it again to open it. The farmer bakes bread as at a
  composter in vanilla: every 15 seconds, up to 9 wheat become 3 bread. Hoppers put wheat in through the top and the sides,
  and take bread out through the bottom, so with hoppers a crop farm feeds a bakery, and the bakery a nursery.
- **Fishery:** right-click it with a boxed fisherman and with a fishing rod. Every 20 seconds, as long as a fish takes in
  vanilla on average, the fisherman makes a catch: fish, and sometimes junk, but no treasure, which needs open water. Each
  one wears the rod. Lure makes it faster and Luck of the Sea leaves less junk. Hoppers put rods in through the top and the
  sides, and take the catch out through the bottom.

### Pay

Villagers don't work for nothing. In the crop farm, the ranch, the bakery and the fishery one emerald pays for 20 minutes of work.
Right-click the block with an emerald, put some in the slot on its screen, or bring them with a hopper through the top or a
side. The villager takes the next one on its own when the time is up and there is work to do. Once paid, the time runs even
if there is nothing to do, and a speed upgrade does not change it. The green line over the slot shows how much is left. It
is lost when the block is broken.

On the screens a bar shows how far along the block is. Point at it for the time left.

### Upgrades

Items that go in slots of their own on a block's screen, one of each kind. Right-click the block with one to put it in
without opening the screen; one it takes the place of comes back to you. Hoppers don't move them.

- **Speed**, in four tiers, each made from the one before: iron 1.5 times as fast, gold 2, diamond 3, netherite 4 (made at a
  smithing table with a netherite upgrade template and an ingot, like armor). In the
  nursery it shortens the parents' rest, in the daycare growing up, in the iron farm the time between golems, in the
  crop farm the time between harvests, in the ranch the time until the wool is back, in the bakery the time of
  a batch, in the fishery the time between catches, in the
  healer the cure, and in the market stall the time between trades and until the villager restocks.
- **Silence:** the mobs in the nursery, market stall, iron farm, healer, crop farm, ranch, bakery or fishery make no sound.
- **Efficiency**, for the iron farm, the crop farm, the ranch, the fishery and the bakery: twice the iron from every golem, twice the crops from
  every harvest, twice the wool from every shearing, two catches at once,
  and in the bakery a bread from every wheat in place of every three.
- **Find**, made with an eye of ender, only for the trading post: right-click the post with it, and the trading screen gets
  a field to search for a trade. Sneak and right-click the post with empty hands to take it out; it comes before the
  workstation.

Without upgrades everything takes as long as in vanilla. The trading post has no screen, so it takes no other upgrade.

The item shows the villager's head, dressed for its village and profession. Masons, leatherworkers and
toolsmiths wear nothing on the head, so their icon also shows their workstation. The textures are the game's own, so
resource packs change them too.

## Good to know

- A villager in a trading post, a nursery, a market stall, an iron farm, a healer, a crop farm, a ranch, a bakery or a fishery can't move or be
  hurt, and monsters ignore it.
- Villagers outside don't run from a zombie in an iron farm or a healer, unless they see it from less than 2 blocks away.
- Who lives in a block is safe there: carts and boats don't take them along, lightning doesn't change them, the zombie
  stays in peaceful and keeps nobody from sleeping, and the wither and the dragon don't break a block with somebody in it.
- A villager in a trading post needs its workstation there. When an offer is sold out, it restocks everything the next time you click it. That works twice in a row, at least 2 minutes
  apart; after the second it needs 10 minutes. Prices rise with demand as in vanilla.
- If a nursery placed with version 0.3.0 does not open, break it and place it again. So too a trading post placed
  before 0.12.0.
- Profession, level, experience, trades, name, age and health travel with the villager. Its bed and workstation
  do not. A villager with a profession that never traded gets 1 experience when let out, so
  it keeps that profession; it still needs a workstation to restock.
- The server and every player need the mod.
- Changing trades and carrying villagers may be against a server's rules. Ask first.

## Status

Every block and upgrade was played in single player on Minecraft 26.4.1. Multiplayer is not tested yet. The mod is made
with AI help (Claude) and tested by hand in the game.

## Build

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo horizon-mod build --wasm
cargo horizon-mod check target/horizon-mod/villagers_in_a_box.hmod
```
