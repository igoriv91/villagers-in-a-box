//! Counting items over several slots.
use mod_api::{ItemStack, ServerHost};

/// How many to take from each slot, given as (points per item, items), to reach `need` points.
/// None when there is not enough.
pub fn take(slots: &[(u32, u32)], need: u32) -> Option<Vec<u32>> {
    let mut need = need;
    let taken = slots
        .iter()
        .map(|&(points, count)| {
            if points == 0 {
                return 0;
            }
            let taken = need.div_ceil(points).min(count);
            need = need.saturating_sub(taken * points);
            taken
        })
        .collect();
    (need == 0).then_some(taken)
}

/// Takes `counts` items out of the slots.
pub fn shrink(slots: &mut [Option<ItemStack>], counts: &[u32]) {
    for (slot, &count) in slots.iter_mut().zip(counts) {
        if count > 0 {
            *slot = slot.take().and_then(|stack| stack.shrink(count));
        }
    }
}

/// Puts `stack` in the slots, all of it or nothing. Whether it fit.
pub fn store(host: &dyn ServerHost, slots: &mut [Option<ItemStack>], stack: &ItemStack) -> bool {
    let most = match host.max_stack_size(stack.item()) {
        Some(most) => most,
        None => return false,
    };
    let room: Vec<(u32, u32)> = slots
        .iter()
        .map(|slot| match slot {
            None => (1, most),
            Some(there) if there.is_stackable_with(stack) => {
                (1, most.saturating_sub(there.count()))
            }
            Some(_) => (0, 0),
        })
        .collect();
    let Some(put) = take(&room, stack.count()) else {
        return false;
    };
    for (slot, count) in slots.iter_mut().zip(put) {
        if count == 0 {
            continue;
        }
        let there = slot.as_ref().map_or(0, ItemStack::count);
        let mut more = stack.clone();
        if more.set_count(there + count).is_err() {
            return false;
        }
        *slot = Some(more);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_from_the_first_slots_that_count() {
        assert_eq!(take(&[(4, 64)], 24), Some(vec![6]));
        assert_eq!(take(&[(1, 23)], 24), None);
        assert_eq!(take(&[(1, 24), (4, 9)], 24), Some(vec![24, 0]));
        assert_eq!(take(&[(0, 9), (1, 10), (4, 9)], 24), Some(vec![0, 10, 4]));
        assert_eq!(take(&[], 24), None);
        assert_eq!(take(&[], 0), Some(vec![]));
    }
}
