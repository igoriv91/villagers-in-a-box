//! What the mod's screens share: rows of five slots, lines of text and progress bars.
use mod_api::{ClientHost, ItemKey, Screen, ScreenDrawEvent, ScreenTooltipEvent};

/// Slots in a row. With two rows, the top one goes in and the bottom one comes out.
pub const ROW: usize = 5;
/// The part of a screen with everything but the upgrades, as wide as vanilla's screens.
pub const WIDTH: f32 = 176.0;
/// Tops of the rows and of the inventory on the nursery's and the daycare's screen.
pub const ROWS: [f32; 2] = [19.0, 51.0];
pub const INVENTORY: f32 = 84.0;

/// How much wider the upgrades' column makes a screen.
const COLUMN: f32 = 24.0;

/// The corner of the `nth` upgrade slot: in a column down the right side, the same on every screen.
pub fn upgrade(nth: usize) -> [f32; 2] {
    [WIDTH, 19.0 + 18.0 * nth as f32]
}

/// Rows of slots, then as many upgrade slots as `upgrades`.
pub fn layout(rows: &[f32], upgrades: usize, inventory: f32) -> Screen {
    let slots = rows
        .iter()
        .flat_map(|&top| (0..ROW).map(move |column| Some([44.0 + 18.0 * column as f32, top])));
    Screen {
        width: WIDTH + COLUMN,
        height: inventory + 82.0,
        slots: slots
            .chain((0..upgrades).map(|nth| Some(upgrade(nth))))
            .collect(),
        inventory_y: inventory,
        inventory_x: 8.0,
        ..Screen::default()
    }
}

/// Top of the message between the two rows.
pub const BETWEEN: f32 = 39.0;

/// Draws what each row holds, and between them the message `status` names. The third data slot is
/// how many seconds what is timed takes in all.
pub fn draw(
    host: &dyn ClientHost,
    event: &mut ScreenDrawEvent<'_>,
    rows: [ItemKey; 2],
    status: Option<(&str, i32)>,
) {
    let [x, y] = event.origin;
    for (item, top) in rows.into_iter().zip(ROWS) {
        event.draw.item(item, [x + 20.0, y + top], 16.0);
    }
    message(host, event, BETWEEN, status, event.data.get(2).copied());
}

/// Room for a message left of the upgrades, and the height of a line of text.
const LINE: [f32; 2] = [WIDTH - 12.0, 8.0];

/// The progress bar, as wide as a row of slots: its left edge, width and height with the border.
const BAR: [f32; 3] = [43.0, 90.0, 8.0];
const BORDER: u32 = 0xFF37_3737;
const EMPTY: u32 = 0xFF8B_8B8B;
const DONE: u32 = 0xFF5B_B52B;

/// Whole seconds in `ticks`, as the data slots hold them.
pub fn seconds(ticks: i64) -> i32 {
    ((ticks + 19) / 20) as i32
}

/// The line of a message, given as its key and the seconds in it, and whether it has a time.
pub fn line(host: &dyn ClientHost, (key, seconds): (&str, i32)) -> Option<(String, bool)> {
    let line = host.translate(&format!("container.villagers_in_a_box.{key}"))?;
    let time = format!("{}:{:02}", seconds / 60, seconds % 60);
    Some((line.replace("%s", &time), line.contains("%s")))
}

/// Draws a message, given as its key and the seconds in it, in the middle of the line at `top`. One
/// that is too long is drawn smaller. In place of one with a time there is a bar, full when none of
/// the `total` seconds are left; `time` tells the rest.
pub fn message(
    host: &dyn ClientHost,
    event: &mut ScreenDrawEvent<'_>,
    top: f32,
    status: Option<(&str, i32)>,
    total: Option<i32>,
) {
    let [x, y] = event.origin;
    let Some(status) = status else {
        return;
    };
    let Some((line, timed)) = line(host, status) else {
        return;
    };
    if timed {
        let [left, width, height] = BAR;
        let (left, top) = (x + left, y + top);
        let [inside, high] = [width - 2.0, height - 2.0];
        event.draw.fill([left, top, width, height], BORDER);
        event
            .draw
            .fill([left + 1.0, top + 1.0, inside, high], EMPTY);
        let done = (inside * done(status.1, total.unwrap_or(0))).round();
        if done > 0.0 {
            event.draw.fill([left + 1.0, top + 1.0, done, high], DONE);
        }
        return;
    }
    let width = event.draw.text_width(&line);
    let scale = shrink(width);
    let left = x + (WIDTH - width * scale) / 2.0;
    let top = y + top + LINE[1] * (1.0 - scale) / 2.0;
    event
        .draw
        .text_scaled(&line, [left, top], 0xFF40_4040, false, scale);
}

/// The tooltip of the bar at `top`: the message with its time.
pub fn time(
    host: &dyn ClientHost,
    event: &mut ScreenTooltipEvent<'_>,
    top: f32,
    status: Option<(&str, i32)>,
) {
    let [x, y] = event.at;
    let [left, width, height] = BAR;
    if !(left..left + width).contains(&x) || !(top..top + height).contains(&y) {
        return;
    }
    if let Some((line, true)) = status.and_then(|status| line(host, status)) {
        event.lines.push(line);
    }
}

/// How much is done, from 0 to 1, with `left` of `total` seconds to go. Nothing while the total is
/// not known.
fn done(left: i32, total: i32) -> f32 {
    if total > 0 {
        (1.0 - left as f32 / total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The scale at which text this wide fits its line.
fn shrink(width: f32) -> f32 {
    if width > LINE[0] {
        LINE[0] / width
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_upgrades_stand_beside_the_rest() {
        let screen = layout(&ROWS, 3, INVENTORY);
        let (rest, upgrades) = screen.slots.split_at(2 * ROW);
        assert_eq!(upgrades.len(), 3);
        for &[x, y] in upgrades.iter().flatten() {
            assert!(x >= WIDTH && x + 16.0 < screen.width);
            assert!(y + 16.0 < INVENTORY);
        }
        assert!(rest.iter().flatten().all(|[x, _]| x + 16.0 < WIDTH));
    }

    #[test]
    fn long_messages_shrink_to_fit() {
        assert_eq!(shrink(0.0), 1.0);
        assert_eq!(shrink(LINE[0]), 1.0);
        assert!((shrink(228.0) * 228.0 - LINE[0]).abs() < 0.01);
    }

    #[test]
    fn the_bar_fills_as_time_passes() {
        assert_eq!(done(40, 40), 0.0);
        assert_eq!(done(10, 40), 0.75);
        assert_eq!(done(0, 40), 1.0);
        // More left than the whole, as when an upgrade was just taken out, or a total not known yet.
        assert_eq!(done(50, 40), 0.0);
        assert_eq!(done(5, 0), 0.0);
    }

    #[test]
    fn the_bar_stays_between_the_rows() {
        let [left, width, height] = BAR;
        assert!(ROWS[0] + 17.0 <= BETWEEN && BETWEEN + height < ROWS[1]);
        assert!(left + width < WIDTH);
    }
}
