//! Short names for the NBT types the mod API hands out.
pub use mod_api::{Compound, Tag};

pub fn field<'a>(compound: &'a Compound, key: &str) -> Option<&'a Tag> {
    compound.get(&key.into())
}

pub fn text(value: &str) -> Tag {
    Tag::String(value.into())
}

/// Whether merging `part` into `whole` would change nothing: compounds merge, all else replaces.
pub fn includes(whole: &Compound, part: &Compound) -> bool {
    part.iter()
        .all(|(key, value)| match (whole.get(key), value) {
            (Some(Tag::Compound(whole)), Tag::Compound(part)) => includes(whole, part),
            (old, value) => old == Some(value),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_included_when_merging_it_changes_nothing() {
        let compound = |entries: &[(&str, Tag)]| {
            let entries = entries.iter().cloned();
            entries
                .map(|(key, value)| (key.into(), value))
                .collect::<Compound>()
        };
        let plains = ("type", text("minecraft:plains"));
        let level = ("level", Tag::Int(1));
        let kind = |entries: &[(&str, Tag)]| ("VillagerData", Tag::Compound(compound(entries)));
        let spawned = compound(&[
            ("Age", Tag::Int(0)),
            ("Health", Tag::Int(20)),
            kind(&[plains.clone(), level.clone()]),
        ]);
        assert!(includes(&spawned, &Compound::new()));
        assert!(includes(
            &spawned,
            &compound(&[("Age", Tag::Int(0)), kind(&[plains])])
        ));
        assert!(!includes(&spawned, &compound(&[("Age", Tag::Int(-200))])));
        assert!(!includes(&spawned, &compound(&[("Xp", Tag::Int(0))])));
        let snow = kind(&[("type", text("minecraft:snow")), level]);
        assert!(!includes(&spawned, &compound(&[snow])));
    }
}
