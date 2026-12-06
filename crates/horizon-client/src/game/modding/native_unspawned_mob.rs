//! A mob the game has made but not yet added to a level, lent to one hook call
//! (`finalize_spawn`'s `mob`, docs/modding/src/how-to/world/spawning.md): the lend,
//! the handle's reads (`UnspawnedMobRef`), the scoped editor handed out with it
//! (`UnspawnedMobEdits`), and the spawn group data at the API boundary
//! (`SpawnGroup`).
//!
//! A lend copies the mob into `Game::lent_mobs` for the call and copies it back
//! after, so it works where the caller holds the level shared (natural
//! spawning's and the spawners' passes): reads and edits reach that copy only,
//! never the level. A handle from a finished call, or another lend's, finds no
//! copy and is refused with `Expired`.

use super::Game;
use super::api_values::TryIntoEngine;
use super::living_attributes::{AttributeWrite, collect_equipment, write_unspawned_attribute};
use horizon_client::mobs::finalize::{Ageable, Group};
use horizon_client::mobs::{Mob, equine, llama, render, tame};
use horizon_client::text::Text;
use horizon_world::attribute_map::ValueKind;
use horizon_world::attributes::Operation;
use mod_api::{
    AgeableGroup, AttributeModifier, AttributeOperation, EntityRef, EquipmentSlot, Identifier,
    ItemStack, SpawnGroup, TropicalVariant, UnspawnedMobEdits, UnspawnedMobError, UnspawnedMobRef,
    WorldEpoch,
};
use std::sync::atomic::{AtomicU64, Ordering};

/// The most tags an entity holds (`Entity.addTag`).
const MAX_TAGS: usize = 1024;

/// Lends are numbered across every `Game` of the process, so no two calls'
/// handles are ever equal.
static NEXT_LEND: AtomicU64 = AtomicU64::new(1);

/// The mobs lent to the hook calls running now, the latest last.
#[derive(Default)]
pub(in crate::game) struct LentMobs(Vec<Lent>);

#[cfg(test)]
impl LentMobs {
}

/// One lend: the handle's numbers, what every lend answers, and the copy of the
/// mob when the game keeps one (not for the ender dragon).
struct Lent {
    handle: UnspawnedMobRef,
    kind: String,
    position: [f64; 3],
    mob: Option<Mob>,
}

/// Ends a lend when it drops, after the call or while a listener's panic
/// unwinds: the lend is withdrawn, so its handle answers `Expired`, and the
/// lent mob moves back into the caller's slot.
struct Withdraw<'a, 'g, 'm> {
    game: &'a Game<'g>,
    handle: UnspawnedMobRef,
    slot: Option<&'m mut Mob>,
}

impl Drop for Withdraw<'_, '_, '_> {
    fn drop(&mut self) {
        let lent = {
            let mut lent = self.game.lent_mobs.borrow_mut();
            let at = lent.0.iter().rposition(|l| l.handle == self.handle);
            at.map(|at| lent.0.remove(at))
        };
        if let (
            Some(slot),
            Some(Lent {
                mob: Some(back), ..
            }),
        ) = (self.slot.take(), lent)
        {
            *slot = back;
        }
    }
}

/// The editor a lend hands out: it reaches only the lent copies, through the
/// game it was made from.
struct Edits<'a, 'g> {
    game: &'a Game<'g>,
}

impl Game<'_> {
    /// Lends `mob` (or, with `None`, only its `kind` and `position`) to `call`,
    /// then takes it back with whatever the call changed. `call` gets the
    /// handle and the editor; both are dead once it returns.
    ///
    /// The mob itself moves into the lend and back, so state a copy leaves
    /// out (a mod goal's own object) is kept; the caller's slot holds a copy
    /// meanwhile, which nothing reads. A listener that panics still ends the
    /// lend and puts the mob back ([`Withdraw`]).
    pub(in crate::game) fn lend_unspawned<R>(
        &self,
        kind: &str,
        position: [f64; 3],
        mob: Option<&mut Mob>,
        call: impl FnOnce(UnspawnedMobRef, &dyn UnspawnedMobEdits) -> R,
    ) -> R {
        let handle =
            UnspawnedMobRef::new(self.lend_epoch(), NEXT_LEND.fetch_add(1, Ordering::Relaxed));
        let mob = mob.map(|slot| {
            let stand_in = slot.clone();
            (std::mem::replace(slot, stand_in), slot)
        });
        let (lent, slot) = match mob {
            Some((lent, slot)) => (Some(lent), Some(slot)),
            None => (None, None),
        };
        self.lent_mobs.borrow_mut().0.push(Lent {
            handle,
            kind: kind.to_owned(),
            position,
            mob: lent,
        });
        let _withdraw = Withdraw {
            game: self,
            handle,
            slot,
        };
        call(handle, &Edits { game: self })
    }

    /// The world a lend's handles belong to; a game with none open lends
    /// under epoch 0, which no open world has.
    pub(in crate::game) fn lend_epoch(&self) -> WorldEpoch {
        self.native_lifecycle.epoch().unwrap_or(WorldEpoch::new(0))
    }

    /// Runs `read` on the lend `handle` names.
    fn with_lent<T>(
        &self,
        handle: UnspawnedMobRef,
        read: impl FnOnce(&Lent) -> Result<T, UnspawnedMobError>,
    ) -> Result<T, UnspawnedMobError> {
        let lent = self.lent_mobs.borrow();
        read(
            lent.0
                .iter()
                .find(|l| l.handle == handle)
                .ok_or(UnspawnedMobError::Expired)?,
        )
    }

    /// Runs `read` on the mob the lend `handle` names.
    fn with_lent_mob<T>(
        &self,
        handle: UnspawnedMobRef,
        read: impl FnOnce(&Mob) -> Result<T, UnspawnedMobError>,
    ) -> Result<T, UnspawnedMobError> {
        self.with_lent(handle, |l| {
            read(l.mob.as_ref().ok_or(UnspawnedMobError::Unsupported)?)
        })
    }

    /// Runs `edit` on the mob the lend `handle` names.
    fn edit_lent_mob<T>(
        &self,
        handle: UnspawnedMobRef,
        edit: impl FnOnce(&Game<'_>, &mut Mob) -> Result<T, UnspawnedMobError>,
    ) -> Result<T, UnspawnedMobError> {
        let mut lent = self.lent_mobs.borrow_mut();
        let l = lent
            .0
            .iter_mut()
            .find(|l| l.handle == handle)
            .ok_or(UnspawnedMobError::Expired)?;
        edit(self, l.mob.as_mut().ok_or(UnspawnedMobError::Unsupported)?)
    }

    /// The mob's entity type (`minecraft:zombie`).
    pub(super) fn unspawned_mob_kind(
        &self,
        mob: UnspawnedMobRef,
    ) -> Result<Identifier, UnspawnedMobError> {
        self.with_lent(mob, |l| {
            Identifier::parse(&l.kind).map_err(|_| UnspawnedMobError::Unsupported)
        })
    }

    /// Where the mob will join the level.
    pub(super) fn unspawned_mob_position(
        &self,
        mob: UnspawnedMobRef,
    ) -> Result<[f64; 3], UnspawnedMobError> {
        self.with_lent(mob, |l| Ok(l.position))
    }

    /// The stack in `slot` (`LivingEntity.getItemBySlot`) and its count; `None`
    /// for an empty slot.
    pub(super) fn unspawned_mob_equipment(
        &self,
        mob: UnspawnedMobRef,
        slot: EquipmentSlot,
    ) -> Result<Option<horizon_client::items::ItemStack>, UnspawnedMobError> {
        self.with_lent_mob(mob, |m| Ok(m.equipment_stacks()[slot as usize].clone()))
    }

    /// An attribute's base value, before modifiers (`AttributeMap.getBaseValue`).
    /// `Unsupported` for an attribute the mob's type does not have.
    pub(super) fn unspawned_mob_attribute_base(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
    ) -> Result<f64, UnspawnedMobError> {
        self.unspawned_attribute(mob, attribute, ValueKind::Base)
    }

    /// An attribute's value with its modifiers, its equipment's included
    /// (`AttributeMap.getValue`). `Unsupported` for an attribute the mob's type
    /// does not have.
    pub(super) fn unspawned_mob_attribute_value(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
    ) -> Result<f64, UnspawnedMobError> {
        self.unspawned_attribute(mob, attribute, ValueKind::Computed)
    }

    fn unspawned_attribute(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
        kind: ValueKind,
    ) -> Result<f64, UnspawnedMobError> {
        let catalog = &self.motion.attributes;
        self.with_lent_mob(mob, |m| {
            m.extra
                .live
                .read(catalog, &m.kind.id, &attribute.to_string(), kind, || {
                    horizon_client::entity_nbt::attribute_entries(m)
                        .into_iter()
                        .map(|(_, entry)| entry)
                        .collect()
                })
                .ok_or(UnspawnedMobError::Unsupported)
        })
    }

    /// The tags a mod gave the mob so far (`Entity.getTags`).
    pub(super) fn unspawned_mob_tags(
        &self,
        mob: UnspawnedMobRef,
    ) -> Result<Vec<String>, UnspawnedMobError> {
        self.with_lent_mob(mob, |m| Ok(m.extra.spawn_tags.clone()))
    }

    /// Whether the mob is a baby (`LivingEntity.isBaby`). The dragon, lent without a mob, is
    /// never one; another lend without its mob can't tell.
    pub(super) fn unspawned_mob_baby(
        &self,
        mob: UnspawnedMobRef,
    ) -> Result<bool, UnspawnedMobError> {
        self.with_lent(mob, |l| match &l.mob {
            Some(m) => Ok(m.is_baby()),
            None if l.kind == "minecraft:ender_dragon" => Ok(false),
            None => Err(UnspawnedMobError::Unsupported),
        })
    }

    /// The mob's custom name, if it has one.
    pub(super) fn unspawned_mob_custom_name(
        &self,
        mob: UnspawnedMobRef,
    ) -> Result<Option<Text>, UnspawnedMobError> {
        self.with_lent_mob(mob, |m| Ok(m.custom_name_text.clone()))
    }

    /// The tags a mod gave the mobs from index `from` on before they joined
    /// move to where the level keeps a joined entity's tags.
    pub(super) fn join_spawn_tags(&mut self, from: usize) {
        for i in from..self.mobs.len() {
            if self.mobs[i].extra.spawn_tags.is_empty() {
                continue;
            }
            let given = std::mem::take(&mut self.mobs[i].extra.spawn_tags);
            let target = super::commands::Target::Mob(self.mobs[i].id);
            let mut tags = self.tags_of(target);
            for tag in given {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
            self.set_entity_tags(target, &tags);
        }
    }
}

/// The pack's group data as the API's, a school's leader a handle of `epoch`;
/// None where a value has no API name.
pub(in crate::game) fn native_spawn_group(group: &Group, epoch: WorldEpoch) -> Option<SpawnGroup> {
    let named = |names: &[&'static str], i: u8| names.get(usize::from(i)).map(|n| (*n).to_owned());
    Some(match group {
        Group::Ageable(a) => SpawnGroup::Ageable(native_ageable(a)),
        Group::Zombie { baby, jockey, husk } => SpawnGroup::Zombie {
            baby: *baby,
            jockey: *jockey,
            tried_camel: *husk,
        },
        Group::Spider(effect) => SpawnGroup::Spider {
            effect: match effect {
                Some(e) => Some(Identifier::parse(e).ok()?),
                None => None,
            },
        },
        Group::Horse(a, v) => SpawnGroup::Horse {
            ageable: native_ageable(a),
            variant: named(&equine::VARIANT_NAMES, *v)?,
        },
        Group::Llama(a, v) => SpawnGroup::Llama {
            ageable: native_ageable(a),
            variant: named(&llama::VARIANTS, *v)?,
        },
        Group::Fox(a, v) => SpawnGroup::Fox {
            ageable: native_ageable(a),
            variant: named(&FOX_VARIANTS, *v)?,
        },
        Group::Rabbit(a, v) => SpawnGroup::Rabbit {
            ageable: native_ageable(a),
            variant: RABBIT_VARIANTS
                .iter()
                .find(|(id, _)| id == v)
                .map(|(_, n)| (*n).to_owned())?,
        },
        Group::Axolotl(a, [first, second]) => SpawnGroup::Axolotl {
            ageable: native_ageable(a),
            variants: [
                named(&horizon_client::entity_nbt::AXOLOTL_VARIANTS, *first)?,
                named(&horizon_client::entity_nbt::AXOLOTL_VARIANTS, *second)?,
            ],
        },
        Group::Wolf(a, v) => SpawnGroup::Wolf {
            ageable: native_ageable(a),
            variant: Identifier::parse(tame::WOLF_VARIANTS.get(usize::from(*v))?.0).ok()?,
        },
        Group::School(leader, look) => SpawnGroup::School {
            leader: EntityRef::new(epoch, *leader),
            tropical: match look {
                Some((pattern, base, color)) => Some(TropicalVariant::new(
                    named(&horizon_client::entity_nbt::TROPICAL_PATTERNS, *pattern)?,
                    named(&render::DYE_NAMES, *base)?,
                    named(&render::DYE_NAMES, *color)?,
                )),
                None => None,
            },
        },
    })
}

/// The API's group data as the game's; None for a name the game does not know,
/// which drops the group.
pub(in crate::game) fn spawn_group(group: &SpawnGroup) -> Option<Group> {
    let index = |names: &[&str], name: &str| names.iter().position(|n| *n == name).map(|i| i as u8);
    Some(match group {
        SpawnGroup::Ageable(a) => Group::Ageable(ageable(a)),
        SpawnGroup::Zombie {
            baby,
            jockey,
            tried_camel,
        } => Group::Zombie {
            baby: *baby,
            jockey: *jockey,
            husk: *tried_camel,
        },
        SpawnGroup::Spider { effect } => Group::Spider(match effect {
            Some(id) => {
                let def = horizon_client_core::potions::effect(&id.to_string())?;
                Some(horizon_client_core::potions::namespaced(def.id))
            }
            None => None,
        }),
        SpawnGroup::Horse {
            ageable: a,
            variant,
        } => Group::Horse(ageable(a), index(&equine::VARIANT_NAMES, variant)?),
        SpawnGroup::Llama {
            ageable: a,
            variant,
        } => Group::Llama(ageable(a), index(&llama::VARIANTS, variant)?),
        SpawnGroup::Fox {
            ageable: a,
            variant,
        } => Group::Fox(ageable(a), index(&FOX_VARIANTS, variant)?),
        SpawnGroup::Rabbit {
            ageable: a,
            variant,
        } => Group::Rabbit(
            ageable(a),
            RABBIT_VARIANTS.iter().find(|(_, n)| n == variant)?.0,
        ),
        SpawnGroup::Axolotl {
            ageable: a,
            variants: [first, second],
        } => Group::Axolotl(
            ageable(a),
            [
                index(&horizon_client::entity_nbt::AXOLOTL_VARIANTS, first)?,
                index(&horizon_client::entity_nbt::AXOLOTL_VARIANTS, second)?,
            ],
        ),
        SpawnGroup::Wolf {
            ageable: a,
            variant,
        } => {
            if variant.namespace() != "minecraft" {
                return None;
            }
            let name = variant.path();
            let i = tame::WOLF_VARIANTS.iter().position(|(n, _)| *n == name)?;
            Group::Wolf(ageable(a), i as u8)
        }
        SpawnGroup::School { leader, tropical } => Group::School(
            leader.id(),
            match tropical {
                Some(look) => Some((
                    index(
                        &horizon_client::entity_nbt::TROPICAL_PATTERNS,
                        &look.pattern,
                    )?,
                    index(&render::DYE_NAMES, &look.base_color)?,
                    index(&render::DYE_NAMES, &look.pattern_color)?,
                )),
                None => None,
            },
        ),
        _ => return None,
    })
}

/// `Fox.Variant` names, by the game's index.
const FOX_VARIANTS: [&str; 2] = ["red", "snow"];
/// `Rabbit.Variant`: the game's id and its saved name.
const RABBIT_VARIANTS: [(u8, &str); 7] = [
    (0, "brown"),
    (1, "white"),
    (2, "black"),
    (3, "white_splotched"),
    (4, "gold"),
    (5, "salt"),
    (99, "evil"),
];

fn native_ageable(a: &Ageable) -> AgeableGroup {
    let mut out = AgeableGroup::new(a.should_spawn_baby, a.baby_chance);
    out.size = a.size;
    out
}

fn ageable(a: &AgeableGroup) -> Ageable {
    Ageable {
        size: a.size,
        should_spawn_baby: a.should_spawn_baby,
        baby_chance: a.baby_chance,
    }
}

impl UnspawnedMobEdits for Edits<'_, '_> {
    fn set_equipment(
        &self,
        mob: UnspawnedMobRef,
        slot: EquipmentSlot,
        item: Option<ItemStack>,
    ) -> Result<(), UnspawnedMobError> {
        self.game.edit_lent_mob(mob, |game, m| {
            let stack = item
                .try_into_engine(world_items!(game))
                .map_err(|_| UnspawnedMobError::Invalid)?;
            if !m.set_equipment_stack(slot as usize, stack) {
                return Err(UnspawnedMobError::Unsupported);
            }
            collect_equipment(&game.motion.attributes, world_items!(game), m);
            Ok(())
        })
    }

    fn set_attribute_base(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
        base: f64,
    ) -> Result<(), UnspawnedMobError> {
        if !base.is_finite() {
            return Err(UnspawnedMobError::Invalid);
        }
        self.write_attribute(mob, attribute, AttributeWrite::Base(base))
            .map(|_| ())
    }

    fn add_attribute_modifier(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
        modifier: AttributeModifier,
    ) -> Result<(), UnspawnedMobError> {
        let operation = match modifier.operation {
            AttributeOperation::AddValue => Operation::AddValue,
            AttributeOperation::AddMultipliedBase => Operation::AddMultipliedBase,
            AttributeOperation::AddMultipliedTotal => Operation::AddMultipliedTotal,
            _ => return Err(UnspawnedMobError::Invalid),
        };
        if !modifier.amount.is_finite() {
            return Err(UnspawnedMobError::Invalid);
        }
        let write = AttributeWrite::add(
            &modifier.id.to_string(),
            modifier.amount,
            operation,
            true,
            false,
        )
        .ok_or(UnspawnedMobError::Invalid)?;
        match self.write_attribute(mob, attribute, write)? {
            true => Ok(()),
            false => Err(UnspawnedMobError::Invalid),
        }
    }

    fn remove_attribute_modifier(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
        id: &Identifier,
    ) -> Result<bool, UnspawnedMobError> {
        self.write_attribute(mob, attribute, AttributeWrite::Remove(id.to_string()))
    }

    fn add_tag(&self, mob: UnspawnedMobRef, tag: &str) -> Result<bool, UnspawnedMobError> {
        self.game.edit_lent_mob(mob, |_, m| {
            let tags = &mut m.extra.spawn_tags;
            if tags.iter().any(|t| t == tag) {
                return Ok(false);
            }
            if tag.is_empty() || tags.len() >= MAX_TAGS {
                return Err(UnspawnedMobError::Invalid);
            }
            tags.push(tag.to_owned());
            Ok(true)
        })
    }

    fn remove_tag(&self, mob: UnspawnedMobRef, tag: &str) -> Result<bool, UnspawnedMobError> {
        self.game.edit_lent_mob(mob, |_, m| {
            let tags = &mut m.extra.spawn_tags;
            let before = tags.len();
            tags.retain(|t| t != tag);
            Ok(tags.len() != before)
        })
    }

    fn set_custom_name(
        &self,
        mob: UnspawnedMobRef,
        name: Option<mod_api::Text>,
    ) -> Result<(), UnspawnedMobError> {
        let name = name.try_into_engine(&())?;
        self.game.edit_lent_mob(mob, |_, m| {
            m.custom_name = name.as_ref().map(Text::plain);
            m.custom_name_text = name;
            Ok(())
        })
    }
}

impl Edits<'_, '_> {
    /// An attribute write on the lent mob; `Unsupported` for an attribute it
    /// does not keep itself.
    fn write_attribute(
        &self,
        mob: UnspawnedMobRef,
        attribute: &Identifier,
        write: AttributeWrite,
    ) -> Result<bool, UnspawnedMobError> {
        self.game.edit_lent_mob(mob, |game, m| {
            write_unspawned_attribute(
                &game.motion.attributes,
                world_items!(game),
                m,
                &attribute.to_string(),
                write,
            )
            .ok_or(UnspawnedMobError::Unsupported)
        })
    }
}

#[cfg(test)]
mod tests {
    
    
    
    use super::*;
    
    
    
    


    fn id(s: &str) -> Identifier {
        Identifier::parse(s).unwrap()
    }


    /// Group data crosses the boundary by the names vanilla saves its
    /// variants under, both ways, and a name the game does not know drops
    /// the group.
    #[test]
    fn group_data_crosses_by_vanilla_names() {
        let epoch = WorldEpoch::new(3);
        let ageable = Ageable::babies(true);
        let api = AgeableGroup::new(true, 0.05);
        let cases = [
            (
                Group::Horse(ageable, 1),
                SpawnGroup::Horse {
                    ageable: api,
                    variant: "creamy".into(),
                },
            ),
            (
                Group::Rabbit(ageable, 99),
                SpawnGroup::Rabbit {
                    ageable: api,
                    variant: "evil".into(),
                },
            ),
            (
                Group::Fox(ageable, 1),
                SpawnGroup::Fox {
                    ageable: api,
                    variant: "snow".into(),
                },
            ),
            (
                Group::Axolotl(ageable, [0, 4]),
                SpawnGroup::Axolotl {
                    ageable: api,
                    variants: ["lucy".into(), "blue".into()],
                },
            ),
            (
                Group::Wolf(ageable, 1),
                SpawnGroup::Wolf {
                    ageable: api,
                    variant: id("minecraft:spotted"),
                },
            ),
            (
                Group::Spider(Some("minecraft:speed")),
                SpawnGroup::Spider {
                    effect: Some(id("minecraft:speed")),
                },
            ),
            (
                Group::School(7, Some((0, 1, 0))),
                SpawnGroup::School {
                    leader: EntityRef::new(epoch, 7),
                    tropical: Some(TropicalVariant::new(
                        "kob".into(),
                        "orange".into(),
                        "white".into(),
                    )),
                },
            ),
            (
                Group::Zombie {
                    baby: true,
                    jockey: false,
                    husk: Some(true),
                },
                SpawnGroup::Zombie {
                    baby: true,
                    jockey: false,
                    tried_camel: Some(true),
                },
            ),
        ];
        for (game, api) in cases {
            assert_eq!(native_spawn_group(&game, epoch).as_ref(), Some(&api));
            assert_eq!(spawn_group(&api), Some(game));
        }
        let unknown = SpawnGroup::Horse {
            ageable: api,
            variant: "plaid".into(),
        };
        assert_eq!(spawn_group(&unknown), None);
    }
}
