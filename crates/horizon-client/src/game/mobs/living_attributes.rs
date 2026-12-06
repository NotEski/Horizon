//! The item modifiers of the live attribute maps of mobs, armor stands and the
//! dragon (`LivingEntity.collectEquipmentChanges`). The map and the NBT are in
//! `horizon_client::living_attributes`.
use super::Game;
use super::commands::Target;
use horizon_client::mobs::{
    Mob,
    finalize::{self, Attr, Op},
};
use horizon_items::items::Items;
use horizon_world::attributes::{
    AttributeError, Instance, Modifier, Observer, Operation,
    entity::{AttributeId, Catalog},
};
use std::convert::Infallible;
use std::sync::Arc;

/// One mob's `collectEquipmentChanges`: each slot whose stack is not the one
/// the map holds swaps the old stack's attribute modifiers for the new one's,
/// full stacks with their components compared, as the tick's pass and a write
/// both run it. The map is taken out so the seed can read the mob.
pub(in crate::game) fn collect_equipment(catalog: &Arc<Catalog>, items: &Items, m: &mut Mob) {
    horizon_client::mobs::armor::prepare(m, catalog);
    let mut live = std::mem::take(&mut m.extra.live);
    let seed = || {
        horizon_client::entity_nbt::attribute_entries(m)
            .into_iter()
            .map(|(_, entry)| entry)
            .collect()
    };
    let changed =
        live.collect_equipment_changes(catalog, &m.kind.id, &m.extra.equipment, items, seed);
    warn_failed(m.id, &m.kind.id, changed);
    m.extra.live = live;
}

/// The attribute `name` when it is one a mob keeps itself: `finalize`'s store,
/// which its gameplay reads and its save writes, for the attributes its type has.
fn own_attribute(m: &Mob, name: &str) -> Option<Attr> {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    finalize::command_attr(short).filter(|a| finalize::default_value(m, *a).is_some())
}

/// `write` on one of the mob's own attributes. A lower max health marks the attribute dirty;
/// the mob's next tick cuts its health (`LivingEntity.refreshDirtyAttributes`, `finalize::refresh`).
fn write_own_attribute(m: &mut Mob, a: Attr, write: AttributeWrite) -> bool {
    write.apply_to_mob(m, a)
}

/// An attribute write on a mob that is in no level yet (`finalize_spawn`'s
/// lent mob), then its equipment's modifiers collected again, as
/// `Game::write_attribute` does for a joined one. Only the attributes the mob
/// keeps itself take it: the rest live in maps the level keeps per joined
/// entity. None for another attribute, `Some(false)` when an add finds the id
/// taken or a remove finds none.
pub(in crate::game) fn write_unspawned_attribute(
    catalog: &Arc<Catalog>,
    items: &Items,
    m: &mut Mob,
    name: &str,
    write: AttributeWrite,
) -> Option<bool> {
    let done = write_own_attribute(m, own_attribute(m, name)?, write);
    collect_equipment(catalog, items, m);
    Some(done)
}

impl Game<'_> {
    /// `LivingEntity.tick`'s `collectEquipmentChanges` for what the server
    /// simulates besides players: each slot whose item is not the one the map
    /// holds swaps the old item's attribute modifiers for the new one's. An
    /// entity that changed nothing costs a compare of its eight slots, and
    /// one that wears nothing and never wore anything is skipped outright.
    pub(super) fn tick_equipment_attributes(&mut self) {
        if self.remote.is_some() || self.options.execution_role.is_client() {
            return;
        }
        let catalog = self.motion.attributes.clone();
        let items = world_items!(self);
        for m in self.mobs.iter_mut().filter(|m| !m.removed) {
            if m.extra.equipment.is_empty() && !m.extra.live.has_worn() {
                continue;
            }
            collect_equipment(&catalog, items, m);
        }
        for i in 0..self.armor_stands.len() {
            // Looked at without a `&mut`, which the list counts as a touch: most stands wear
            // nothing and never did.
            let stand = &self.armor_stands[i];
            if stand.equipment.is_empty() && !stand.live.has_worn() {
                continue;
            }
            let a = &mut self.armor_stands[i];
            let changed = a.live.collect_equipment_changes(
                &catalog,
                "minecraft:armor_stand",
                &a.equipment,
                items,
                Vec::new,
            );
            warn_failed(a.id, "minecraft:armor_stand", changed);
        }
        if let Some(d) = self.dragon.as_mut()
            && !(d.equipment.is_empty() && !d.live.has_worn())
        {
            let changed = d.live.collect_equipment_changes(
                &catalog,
                "minecraft:ender_dragon",
                &d.equipment,
                items,
                Vec::new,
            );
            warn_failed(d.id, "minecraft:ender_dragon", changed);
        }
    }

    /// `collectEquipmentChanges` of the mob `id` right away: equipment a mod
    /// wrote through a handle takes its attribute modifiers on the live map
    /// at once — its armor and the reads of arismoko/horizon#940 — not at the tick's pass.
    /// The tick's own pass remains the safety net for the other writers.
    pub(super) fn collect_mob_equipment_attributes(&mut self, id: u32) {
        if self.remote.is_some() || self.options.execution_role.is_client() {
            return;
        }
        let catalog = self.motion.attributes.clone();
        let items = world_items!(self);
        let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
            return;
        };
        collect_equipment(&catalog, items, m);
    }
}

/// An item modifier the map refused (a bad modifier id) is logged, naming the
/// entity, instead of being lost.
fn warn_failed(id: u32, kind: &str, result: horizon_client::Result<()>) {
    if let Err(error) = result {
        log::warn!("equipment attributes of {kind} {id}: {error}");
    }
}

/// One attribute write: the one path of `/attribute` (`AttributeCommand`'s
/// `base set`, `base reset`, `modifier add` and `modifier remove`) and the mod
/// API's `LivingRef` writes, through `Game::write_attribute`.
#[derive(Clone)]
pub(in crate::game) enum AttributeWrite {
    /// `addTransientModifier` or `addPermanentModifier`, refused when the id
    /// is taken; with `replace`, the modifier with that id goes first
    /// (`addOrUpdateTransientModifier`, `addOrReplacePermanentModifier`).
    Add {
        modifier: Modifier,
        permanent: bool,
        replace: bool,
    },
    /// `removeModifier`.
    Remove(String),
    /// `setBaseValue`.
    Base(f64),
    /// `setBaseValue` of the entity type's default.
    ResetBase,
}

impl AttributeWrite {
    /// An add of the modifier `id`, or None for an id `Modifier` refuses.
    pub(in crate::game) fn add(
        id: &str,
        amount: f64,
        operation: Operation,
        permanent: bool,
        replace: bool,
    ) -> Option<Self> {
        Some(Self::Add {
            modifier: Modifier::new(id, amount, operation).ok()?,
            permanent,
            replace,
        })
    }

    /// The write on an instance, whose type's default base is `default`:
    /// false when an add finds the id taken or a remove finds nothing.
    fn apply<O: Observer<Error = Infallible>>(
        self,
        value: &mut Instance,
        observer: &mut O,
        default: f64,
    ) -> Result<bool, AttributeError<Infallible>> {
        match self {
            Self::Add {
                modifier,
                permanent,
                replace,
            } => {
                if value.modifier(modifier.id()).is_some() {
                    if !replace {
                        return Ok(false);
                    }
                    value.remove(modifier.id(), observer)?;
                }
                if permanent {
                    value.add_permanent(modifier, observer)?;
                } else {
                    value.add_transient(modifier, observer)?;
                }
                Ok(true)
            }
            Self::Remove(id) => value.remove(&id, observer),
            Self::Base(base) => {
                value.set_base_value(base, observer)?;
                Ok(true)
            }
            Self::ResetBase => {
                value.set_base_value(default, observer)?;
                Ok(true)
            }
        }
    }

    /// The write on one of the attributes a mob's gameplay reads from
    /// `finalize`, which saves its bases and permanent modifiers.
    fn apply_to_mob(self, m: &mut Mob, a: Attr) -> bool {
        let taken = |m: &Mob, id: &str| {
            finalize::has_modifier(m, a, id)
                || finalize::has_transient_modifier(m, a, id)
                || (id == "minecraft:baby" && finalize::transient(m, a).is_some())
        };
        let remove = |m: &mut Mob, id: &str| {
            if id == "minecraft:baby" && finalize::transient(m, a).is_some() {
                m.extra
                    .attributes
                    .get_or_insert_with(Box::default)
                    .baby_speed_removed = true;
            }
            finalize::remove_modifier(m, a, id);
        };
        match self {
            Self::Add {
                modifier,
                permanent,
                replace,
            } => {
                let id = modifier.id();
                if taken(m, id) {
                    if !replace {
                        return false;
                    }
                    remove(m, id);
                }
                let op = match modifier.operation() {
                    Operation::AddValue => Op::AddValue,
                    Operation::AddMultipliedBase => Op::AddMultipliedBase,
                    Operation::AddMultipliedTotal => Op::AddMultipliedTotal,
                };
                if permanent {
                    finalize::add_modifier(m, a, id.to_owned(), modifier.amount(), op);
                } else {
                    finalize::add_transient_modifier(m, a, id, modifier.amount(), op);
                }
                true
            }
            Self::Remove(id) => {
                let had = taken(m, &id);
                if had {
                    remove(m, &id);
                }
                had
            }
            Self::Base(base) => {
                finalize::set_base(m, a, base);
                true
            }
            Self::ResetBase => {
                let default = finalize::default_value(m, a).unwrap_or_default();
                finalize::set_base(m, a, default);
                true
            }
        }
    }

    /// What a live map keeps of the transient modifiers written to it after
    /// this write: the added one, or None to forget the id.
    fn transient_record(&self) -> Option<(&str, Option<Modifier>)> {
        match self {
            Self::Add {
                modifier,
                permanent,
                ..
            } => Some((modifier.id(), (!permanent).then(|| modifier.clone()))),
            Self::Remove(id) => Some((id, None)),
            Self::Base(_) | Self::ResetBase => None,
        }
    }
}

impl Game<'_> {
    /// Applies `write` to the attribute `name` of `t` on the record that the
    /// entity's gameplay and its clients' attribute sync read:
    /// - a player's (or a guest's, in its turn) own attribute map;
    /// - for a mob, `finalize`'s store for the nine attributes its behavior
    ///   reads there (so it moves and hits by them at once); for its armor and
    ///   toughness its armor map (`mobs/armor.rs`); for the rest, as for an
    ///   armor stand, its generic map (`cmds.attributes`), which the sync sends.
    ///
    /// A mob's and a stand's live map (`living_attributes`, which the mod
    /// API's reads and the save use) takes the same write and keeps it
    /// through a rebuild. A lower max health cuts a mob's health
    /// (`LivingEntity.onAttributeUpdated`).
    ///
    /// None when the entity has no such attribute or takes no attribute writes
    /// (the dragon, as `/attribute` refuses it); `Some(false)` when an add
    /// finds the id taken or a remove finds none.
    pub(in crate::game) fn write_attribute(
        &mut self,
        t: Target,
        name: &str,
        write: AttributeWrite,
    ) -> Option<bool> {
        let done = self.apply_attribute_write(t, name, write)?;
        // A finalize write drops the mob's live map (its seed changed), which
        // takes the equipment's modifiers with it: collect them again at
        // once, so the next read — a hit's armor, the attribute sync — sees
        // them (arismoko/horizon#941).
        if let Target::Mob(id) = t {
            self.collect_mob_equipment_attributes(id);
        }
        Some(done)
    }

    fn apply_attribute_write(
        &mut self,
        t: Target,
        name: &str,
        write: AttributeWrite,
    ) -> Option<bool> {
        let catalog = self.motion.attributes.clone();
        let id = catalog.id(name)?;
        let default = match write {
            AttributeWrite::ResetBase => catalog.default_base(&self.target_type(t), id)?,
            _ => 0.0,
        };
        match t {
            Target::Player | Target::Guest(_) => self
                .for_player(t, |g| {
                    let live = &mut g.player.as_mut()?.attributes;
                    let handle = live.get_instance(Some(live.key(name)?)).ok()??;
                    live.edit(&handle, |value, observer| {
                        write.apply(value, observer, default)
                    })
                    .ok()
                })
                .flatten(),
            Target::Mob(mob) => {
                if self.sulfur_archetype_attribute(t, name) {
                    let done = self.write_generic_attribute(t, name, id, write.clone(), default)?;
                    // The body's map owns the command value, while bodiless physics
                    // reads the base and permanent modifiers from finalize's cache.
                    if done && name == "minecraft:knockback_resistance" {
                        let m = self.mobs.iter_mut().find(|m| m.id == mob && !m.removed)?;
                        // Admission belongs to the body's map. Its archetype changes can
                        // remove an ID without touching finalize's mirror, so an accepted
                        // add replaces any stale copy there rather than being refused twice.
                        let mirror = match write {
                            AttributeWrite::Add {
                                modifier,
                                permanent,
                                ..
                            } => AttributeWrite::Add {
                                modifier,
                                permanent,
                                replace: true,
                            },
                            other => other,
                        };
                        write_own_attribute(m, Attr::KnockbackResistance, mirror);
                    }
                    return Some(done);
                }
                let m = self.mobs.iter_mut().find(|m| m.id == mob && !m.removed)?;
                if let Some(a) = own_attribute(m, name) {
                    return Some(write_own_attribute(m, a, write));
                }
                self.write_generic_attribute(t, name, id, write, default)
            }
            Target::Stand(_) => self.write_generic_attribute(t, name, id, write, default),
            _ => None,
        }
    }

    fn write_generic_attribute(
        &mut self,
        t: Target,
        name: &str,
        id: AttributeId,
        write: AttributeWrite,
        default: f64,
    ) -> Option<bool> {
        let map = self.generic_attributes(t, name)?;
        if !map.has(id) {
            return None;
        }
        let done = map
            .edit(id, |value, observer| {
                write.clone().apply(value, observer, default)
            })?
            .ok()?;
        if done {
            self.write_live_attributes(t, name, write, default);
        }
        Some(done)
    }

    /// The same write on a mob's or a stand's live map: its base and
    /// permanent modifiers go to the map's saved entries, a transient modifier
    /// to its own list, so a rebuilt map has them again.
    fn write_live_attributes(
        &mut self,
        t: Target,
        name: &str,
        write: AttributeWrite,
        default: f64,
    ) {
        let catalog = self.motion.attributes.clone();
        let (live, entity, seed) = match t {
            Target::Mob(id) => {
                let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                    return;
                };
                // The seed is only read when the map is not built yet.
                let seed = if m.extra.live.built().is_none() {
                    horizon_client::entity_nbt::attribute_entries(m)
                        .into_iter()
                        .map(|(_, entry)| entry)
                        .collect()
                } else {
                    Vec::new()
                };
                (&mut m.extra.live, m.kind.id.clone(), seed)
            }
            Target::Stand(id) => {
                let Some(a) = self.armor_stands.iter_mut().find(|a| a.id == id) else {
                    return;
                };
                (&mut a.live, "minecraft:armor_stand".to_owned(), Vec::new())
            }
            _ => return,
        };
        let record = write.transient_record().map(|(id, m)| (id.to_owned(), m));
        let done = live
            .edit(
                &catalog,
                &entity,
                name,
                true,
                || seed,
                |value, observer| write.apply(value, observer, default),
            )
            .unwrap_or(false);
        if done && let Some((id, modifier)) = record {
            live.keep_transient(name, &id, modifier);
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    







    


}
