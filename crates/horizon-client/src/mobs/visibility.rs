//! How visible a mob is to the mob that looks for it
//! (`LivingEntity.getVisibilityPercent`).

use super::{MobWorld, Seen, Species};

/// What decides how visible a mob is to another: its armour cover and the worn
/// head that lowers its `mob_visibility`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cover {
    /// The share of armour slots filled (`getArmorCoverPercentage`), which
    /// scales how visible an invisible mob is.
    pub armor: f32,
    /// The item on its head, when it is one of the mob heads whose
    /// `mob_visibility` lowers it.
    pub head: Option<&'static str>,
}

/// The mob heads that have a `mob_visibility` component.
const MOB_HEADS: [&str; 4] = [
    "minecraft:skeleton_skull",
    "minecraft:zombie_head",
    "minecraft:creeper_head",
    "minecraft:piglin_head",
];

/// The [`Cover`] of `m`: its armour slots and its head.
pub fn cover(m: &super::Mob) -> Cover {
    let equipment = &m.extra.equipment;
    let filled = horizon_items::equipment::ARMOR
        .iter()
        .filter(|slot| equipment.get(**slot).is_some())
        .count();
    Cover {
        armor: filled as f32 / 4.0,
        head: equipment
            .get(horizon_items::equipment::HEAD)
            .and_then(|stack| MOB_HEADS.into_iter().find(|head| *head == &*stack.item)),
    }
}

/// The `mob_visibility` component vanilla gives an item by default
/// (`Item.Properties.loweredMobVisibility`): how visible its wearer is to a
/// mob of type `looking`, 1 for every other item and mob. Only the mob
/// heads have one, each for exactly the types named (a skeleton skull fools
/// a skeleton, not a stray or a bogged), and all four are head equipment,
/// the slot `PlayerView::head` holds.
pub fn mob_visibility(item: &str, looking: Species) -> f32 {
    let lowered = match item {
        "minecraft:skeleton_skull" => looking == Species::Skeleton,
        "minecraft:zombie_head" => looking == Species::Zombie,
        "minecraft:creeper_head" => looking == Species::Creeper,
        "minecraft:piglin_head" => matches!(looking, Species::Piglin | Species::PiglinBrute),
        _ => false,
    };
    if lowered { 0.5 } else { 1.0 }
}

impl Seen {
    /// `LivingEntity.getVisibilityPercent(level, looking)` of a mob before the
    /// visibility event and the clamp: invisibility by armour cover, and the
    /// worn head's `mob_visibility` for the `looking` mob's type. Sneaking is
    /// left out: vanilla reads it through `isDiscrete`, which a mob lacks.
    pub fn visibility_percent(&self, looking: Species) -> f64 {
        let mut visibility = 1.0;
        if self.invisible {
            visibility *= 0.7 * f64::from(self.cover.armor.max(0.1));
        }
        if let Some(head) = self.cover.head {
            visibility *= f64::from(mob_visibility(head, looking));
        }
        visibility
    }
}

impl MobWorld<'_> {
    /// The squared range from which mob `looking` sees the mob `target`, with the
    /// 2-block floor `TargetingConditions.test` keeps: `range` times its
    /// visibility, which a mod's `living_visibility` scales last and which
    /// clamps to 0..=10 as vanilla's does.
    pub fn reach_sqr(&self, target: u32, looking: &super::Mob, range: f64) -> f64 {
        let Some(seen) = self.seen(target) else {
            return range * range;
        };
        let visibility = seen.visibility_percent(looking.species());
        let visibility = match self.mob_hooks {
            Some(hooks) => hooks.living_visibility_mob(target, looking.id, visibility),
            None => visibility,
        };
        (range * visibility.clamp(0.0, 10.0)).max(2.0).powi(2)
    }
}

#[cfg(test)]
mod tests {}
