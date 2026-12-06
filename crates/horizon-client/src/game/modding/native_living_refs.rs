//! Living entities for native server mods, through a `LivingRef`
//! (docs/modding/src/how-to/native-mods.md, "Entity and level handles", #7387): the equipment
//! of mobs, players and armor stands, throwing a stack, and whether a mob
//! is tamed. Reads return `None`, writes false, for a stale handle or on a
//! client; the exception is the reads marked side `both` (`living`, `equipment`,
//! `hand_item`, `health`, `max_health`, `attribute_value`, `attribute_base`,
//! `attributes` and `attribute_modifiers`), which on a client answer for the
//! local player from the client's own copy; and `effect`/`effects`.
use super::Game;
use super::commands::{Target, items::Owner};
use super::living_attributes::AttributeWrite;
use crate::mobs::Who;
use horizon_client::items::ItemStack;
use horizon_client::mobs::Mob;
use horizon_world::attributes::{Modifier, Operation};
use mod_api::client::first_person::Hand;
use mod_api::{
    AttributeModifier, AttributeOperation, Direction, EntityRef, EquipmentSlot, Identifier,
    LivingRef, ModifierLifetime,
};

/// A player's armour slots (`armor`, head first) by equipment slot.
fn armor_index(slot: EquipmentSlot) -> Option<usize> {
    match slot {
        EquipmentSlot::Head => Some(0),
        EquipmentSlot::Chest => Some(1),
        EquipmentSlot::Legs => Some(2),
        EquipmentSlot::Feet => Some(3),
        _ => None,
    }
}

/// A player's stack in `slot`, from its inventory, armour and off hand.
fn player_slot(
    inventory: &[Option<ItemStack>],
    selected: usize,
    armor: &[Option<ItemStack>; 4],
    offhand: &Option<ItemStack>,
    equipment: &horizon_items::equipment::Equipment,
    slot: EquipmentSlot,
) -> Option<ItemStack> {
    match slot {
        EquipmentSlot::MainHand => inventory.get(selected).cloned().flatten(),
        EquipmentSlot::OffHand => offhand.clone(),
        EquipmentSlot::Body | EquipmentSlot::Saddle => equipment.get(slot as usize).cloned(),
        _ => armor[armor_index(slot)?].clone(),
    }
}

/// The equipment slot of a hand (`LivingEntity.getItemInHand`/`setItemInHand`).
fn hand_slot(hand: Hand) -> EquipmentSlot {
    match hand {
        Hand::Main => EquipmentSlot::MainHand,
        Hand::Off => EquipmentSlot::OffHand,
    }
}

/// The `/item` slot name of an equipment slot.
fn slot_name(slot: EquipmentSlot) -> &'static str {
    match slot {
        EquipmentSlot::MainHand => "weapon.mainhand",
        EquipmentSlot::OffHand => "weapon.offhand",
        EquipmentSlot::Head => "armor.head",
        EquipmentSlot::Chest => "armor.chest",
        EquipmentSlot::Legs => "armor.legs",
        EquipmentSlot::Feet => "armor.feet",
        EquipmentSlot::Body => "armor.body",
        EquipmentSlot::Saddle => "saddle",
    }
}

fn world_equipment_slot(slot: EquipmentSlot) -> horizon_core::equipment_slot::EquipmentSlot {
    use horizon_core::equipment_slot::EquipmentSlot as WorldSlot;
    match slot {
        EquipmentSlot::MainHand => WorldSlot::MainHand,
        EquipmentSlot::OffHand => WorldSlot::OffHand,
        EquipmentSlot::Head => WorldSlot::Head,
        EquipmentSlot::Chest => WorldSlot::Chest,
        EquipmentSlot::Legs => WorldSlot::Legs,
        EquipmentSlot::Feet => WorldSlot::Feet,
        EquipmentSlot::Body => WorldSlot::Body,
        EquipmentSlot::Saddle => WorldSlot::Saddle,
    }
}

/// `LivingEntity.isAlive`'s health test: above 0, so a NaN health loaded from
/// a save is not alive either.
fn alive_at(health: f32) -> bool {
    health > 0.0
}

fn equipment_stack(stack: Option<ItemStack>) -> Option<ItemStack> {
    stack.filter(|s| s.count > 0 && &*s.item != "minecraft:air")
}

/// The map's modifiers as the API's, in their order. Their ids are canonical
/// (`Modifier` normalizes them), so none is dropped.
fn attribute_modifiers(list: Vec<Modifier>) -> Vec<AttributeModifier> {
    list.iter().filter_map(api_modifier).collect()
}

/// One map modifier as the API's.
fn api_modifier(m: &Modifier) -> Option<AttributeModifier> {
    Some(AttributeModifier::new(
        Identifier::parse(m.id()).ok()?,
        m.amount(),
        match m.operation() {
            Operation::AddValue => AttributeOperation::AddValue,
            Operation::AddMultipliedBase => AttributeOperation::AddMultipliedBase,
            Operation::AddMultipliedTotal => AttributeOperation::AddMultipliedTotal,
        },
    ))
}

impl Game<'_> {
    /// What a living handle names now: a player, a mob, an armor stand or the dragon.
    pub(super) fn native_living_target(&self, living: LivingRef) -> Option<Target> {
        match self.native_entity_target(living.entity())? {
            t @ (Target::Player
            | Target::Guest(_)
            | Target::Mob(_)
            | Target::Stand(_)
            | Target::Dragon(_)) => Some(t),
            _ => None,
        }
    }
    /// The entity as a living entity (vanilla's `LivingEntity`: a mob, a
    /// player, an armor stand or the dragon), or None for another kind or a
    /// stale handle.
    ///
    /// On a client, only the local player is one: the client keeps the others'
    /// equipment, effects and health only as far as it draws them. API 382.
    pub(super) fn living(&self, entity: EntityRef) -> Option<LivingRef> {
        let living = LivingRef::new(entity);
        self.native_living_read_target(living).map(|_| living)
    }
    /// What a living handle names for a read that works on both sides: the
    /// server's entity, or on a client the local player (`Minecraft.player`),
    /// whose state is the client's copy of what the server sent.
    pub(super) fn native_living_read_target(&self, living: LivingRef) -> Option<Target> {
        if self.is_logical_server() {
            return self.native_living_target(living);
        }
        match self.native_client_entity_target(living.entity())? {
            Target::Player => Some(Target::Player),
            _ => None,
        }
    }
    /// The effective value of an attribute on a living entity
    /// (`AttributeMap.getValue`). None for an unknown or absent attribute, an
    /// unavailable entity, a stale handle, or on a client for any entity but
    /// the local player, whose copy of the synced instances it reads. A mob,
    /// an armor stand and the dragon answer from their live attribute map: the
    /// type's defaults, the saved `attributes`, and the modifiers of what they
    /// wear or hold.
    pub(super) fn living_attribute_value(&self, living: LivingRef, id: &str) -> Option<f64> {
        self.native_living_attribute(
            living,
            id,
            horizon_world::attribute_map::ValueKind::Computed,
        )
    }

    /// The base value of an attribute, before modifiers
    /// (`AttributeMap.getBaseValue`), read as the effective value is.
    pub(super) fn living_attribute_base(&self, living: LivingRef, id: &str) -> Option<f64> {
        self.native_living_attribute(living, id, horizon_world::attribute_map::ValueKind::Base)
    }

    /// The ids of the attributes the entity's type has
    /// (`AttributeMap`'s holder's attribute set), in registry order: the same
    /// set the value and base reads answer for. None for a stale handle or an
    /// unavailable entity; on a client, for any entity but the local player
    /// (the client keeps no attribute map of another entity's, only the few
    /// fields it draws).
    pub(super) fn living_attributes(&self, living: LivingRef) -> Option<Vec<Identifier>> {
        let catalog = &self.motion.attributes;
        let entity = self.native_living_attribute_entity(living)?;
        Some(
            catalog
                .attributes()
                .filter(|(id, _)| catalog.default_base(entity, *id).is_some())
                // The catalog's names are canonical, so none is dropped.
                .filter_map(|(_, a)| Identifier::parse(&a.name).ok())
                .collect(),
        )
    }

    /// The modifiers on the entity's attribute `id`
    /// (`AttributeInstance.getModifiers`), in the order they were added: a
    /// mod's transient and permanent ones, the saved list's, and what the
    /// worn and held items grant. An attribute no modifier is on answers an
    /// empty list; None for an attribute the entity type does not have, a
    /// stale handle, or on a client for any entity but the local player,
    /// whose copy of the synced instances it reads.
    pub(super) fn living_attribute_modifiers(
        &self,
        living: LivingRef,
        id: &str,
    ) -> Option<Vec<AttributeModifier>> {
        self.native_target_attribute_modifiers(self.native_living_read_target(living)?, id)
    }

    /// Adds an attribute modifier (`AttributeInstance.addTransientModifier`
    /// or `addPermanentModifier`). A permanent one is saved with the entity;
    /// a transient one lasts until it unloads. It goes where `/attribute`
    /// writes (`Game::write_attribute`), so gameplay and the entity's clients
    /// see it. False when the entity already has a modifier with that id on
    /// the attribute (vanilla throws), for an attribute the entity type does
    /// not have, a non-finite amount, the dragon (whose attributes nothing
    /// reads yet), a stale handle, or on a client.
    pub(super) fn living_add_attribute_modifier(
        &mut self,
        living: LivingRef,
        attribute: &str,
        modifier: AttributeModifier,
        lifetime: ModifierLifetime,
    ) -> bool {
        self.native_living_add_modifier(living, attribute, modifier, lifetime, false)
    }

    /// Adds an attribute modifier in place of the one with the same id, if
    /// any (`addOrUpdateTransientModifier`, `addOrReplacePermanentModifier`):
    /// the new one's lifetime wins. False as `add_attribute_modifier` is,
    /// except that a taken id is replaced.
    pub(super) fn living_replace_attribute_modifier(
        &mut self,
        living: LivingRef,
        attribute: &str,
        modifier: AttributeModifier,
        lifetime: ModifierLifetime,
    ) -> bool {
        self.native_living_add_modifier(living, attribute, modifier, lifetime, true)
    }

    /// Removes the modifier with id `id` from the attribute
    /// (`AttributeInstance.removeModifier`), whatever its lifetime. False when
    /// there was none, and in the cases `add_attribute_modifier` is.
    pub(super) fn living_remove_attribute_modifier(
        &mut self,
        living: LivingRef,
        attribute: &str,
        id: &Identifier,
    ) -> bool {
        self.native_living_write(living, attribute, AttributeWrite::Remove(id.to_string()))
    }

    /// Sets the attribute's base value (`AttributeInstance.setBaseValue`);
    /// the value stays within the attribute's range. False for a non-finite
    /// base, and in the cases `add_attribute_modifier` is.
    pub(super) fn living_set_attribute_base(
        &mut self,
        living: LivingRef,
        attribute: &str,
        base: f64,
    ) -> bool {
        base.is_finite() && self.native_living_write(living, attribute, AttributeWrite::Base(base))
    }

    fn native_living_add_modifier(
        &mut self,
        living: LivingRef,
        attribute: &str,
        modifier: AttributeModifier,
        lifetime: ModifierLifetime,
        replace: bool,
    ) -> bool {
        let operation = match modifier.operation {
            AttributeOperation::AddValue => Operation::AddValue,
            AttributeOperation::AddMultipliedBase => Operation::AddMultipliedBase,
            AttributeOperation::AddMultipliedTotal => Operation::AddMultipliedTotal,
            _ => unreachable!("AttributeOperation: unhandled variant"),
        };
        let permanent = match lifetime {
            ModifierLifetime::Transient => false,
            ModifierLifetime::Permanent => true,
            _ => unreachable!("ModifierLifetime: unhandled variant"),
        };
        if !modifier.amount.is_finite() {
            return false;
        }
        AttributeWrite::add(
            &modifier.id.to_string(),
            modifier.amount,
            operation,
            permanent,
            replace,
        )
        .is_some_and(|write| self.native_living_write(living, attribute, write))
    }

    fn native_living_write(
        &mut self,
        living: LivingRef,
        name: &str,
        write: AttributeWrite,
    ) -> bool {
        self.native_living_target(living)
            .and_then(|t| self.write_attribute(t, name, write))
            .unwrap_or(false)
    }

    fn native_living_attribute(
        &self,
        living: LivingRef,
        name: &str,
        kind: horizon_world::attribute_map::ValueKind,
    ) -> Option<f64> {
        self.native_target_attribute(self.native_living_read_target(living)?, name, kind)
    }

    /// The entity's type key, for the catalog's attribute defaults: the same
    /// set the value and base reads answer for. On a client only the local
    /// player resolves (`native_living_read_target`).
    fn native_living_attribute_entity(&self, living: LivingRef) -> Option<&str> {
        match self.native_living_read_target(living)? {
            Target::Player | Target::Guest(_) => Some("minecraft:player"),
            Target::Mob(id) => self
                .mobs
                .iter()
                .find(|m| m.id == id && !m.removed)
                .map(|m| m.kind.id.as_str()),
            Target::Stand(_) => Some("minecraft:armor_stand"),
            Target::Dragon(_) => Some("minecraft:ender_dragon"),
            _ => None,
        }
    }

    /// The modifiers of `name` on `target`'s attribute map, as
    /// `native_target_attribute` reads its value.
    fn native_target_attribute_modifiers(
        &self,
        target: Target,
        name: &str,
    ) -> Option<Vec<AttributeModifier>> {
        let catalog = &self.motion.attributes;
        let player = match target {
            Target::Player => self.player.as_ref()?,
            Target::Guest(conn) => self.command_guest(conn)?.motion.as_deref()?,
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                return m
                    .extra
                    .live
                    .modifiers(catalog, &m.kind.id, name, || {
                        horizon_client::entity_nbt::attribute_entries(m)
                            .into_iter()
                            .map(|(_, entry)| entry)
                            .collect()
                    })
                    .map(attribute_modifiers);
            }
            Target::Stand(id) => {
                let a = self.armor_stands.iter().find(|a| a.id == id)?;
                return a
                    .live
                    .modifiers(catalog, "minecraft:armor_stand", name, Vec::new)
                    .map(attribute_modifiers);
            }
            Target::Dragon(id) => {
                let d = self.dragon.as_ref().filter(|d| d.id == id)?;
                return d
                    .live
                    .modifiers(catalog, "minecraft:ender_dragon", name, Vec::new)
                    .map(attribute_modifiers);
            }
            _ => return None,
        };
        // The base read's own None: an attribute the type does not have.
        let key = player.attributes.key(name)?;
        player
            .attributes
            .value(
                Some(key.clone()),
                horizon_world::attribute_map::ValueKind::Base,
            )
            .ok()?;
        Some(
            player
                .attributes
                .lookup(Some(&key))
                .and_then(|handle| player.attributes.instance(&handle).ok())
                .map(|instance| instance.modifiers())
                .unwrap_or_default()
                .iter()
                .filter_map(api_modifier)
                .collect(),
        )
    }

    pub(super) fn native_target_attribute(
        &self,
        target: Target,
        name: &str,
        kind: horizon_world::attribute_map::ValueKind,
    ) -> Option<f64> {
        let catalog = &self.motion.attributes;
        let player = match target {
            Target::Player => self.player.as_ref()?,
            Target::Guest(conn) => self.command_guest(conn)?.motion.as_deref()?,
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                return m.extra.live.read(catalog, &m.kind.id, name, kind, || {
                    horizon_client::entity_nbt::attribute_entries(m)
                        .into_iter()
                        .map(|(_, entry)| entry)
                        .collect()
                });
            }
            Target::Stand(id) => {
                let a = self.armor_stands.iter().find(|a| a.id == id)?;
                return a
                    .live
                    .read(catalog, "minecraft:armor_stand", name, kind, Vec::new);
            }
            Target::Dragon(id) => {
                let d = self.dragon.as_ref().filter(|d| d.id == id)?;
                return d
                    .live
                    .read(catalog, "minecraft:ender_dragon", name, kind, Vec::new);
            }
            _ => return None,
        };
        let key = player.attributes.key(name)?;
        player.attributes.value(Some(key), kind).ok()
    }

    /// `Entity.canUsePortal`: the decision the game's own portal trip runs —
    /// a player's (alive, nobody's passenger, not asleep: the engine's own
    /// `player_can_use_portal`, the one gate the client's portal entry, the
    /// guest trip and this read answer), a mob's walk gate
    /// (`mob_can_use_portal`, arismoko/horizon#1275's read: not a boss that never travels,
    /// not a creaking bound to its heart, not asleep in its bed, riding
    /// nothing, carrying no one this side holds back). None for a stale
    /// handle, an armor stand or the dragon: the portal walk carries
    /// neither as its own traveller.
    pub(super) fn living_can_use_portal(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            // The engine's own gate, the one the client's portal entry runs
            // (`player_can_use_portal`, arismoko/horizon#943).
            Target::Player => Some(self.player_can_use_portal()),
            Target::Guest(conn) => {
                let g = self.command_guest(conn)?;
                let p = g.motion.as_deref()?;
                Some(self.can_use_portal_of(p, g.vehicle.is_some(), g.sleeping))
            }
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                Some(self.mob_portal_eligible(m))
            }
            _ => None,
        }
    }

    /// `Mob.isWithinMeleeAttackRange`: the melee goal's own reach check — the
    /// mob's box inflated by sqrt(2.04) − 0.6 over the target's box, or an
    /// active item's attack range for a mob (a spear's reach) — whether this
    /// living entity's next melee strike reaches `target`. The check is a
    /// mob's; a player's attack reach is another rule (the interaction range
    /// attribute), so a player answers None.
    pub(super) fn living_in_melee_range(
        &self,
        living: LivingRef,
        target: EntityRef,
    ) -> Option<bool> {
        let Target::Mob(id) = self.native_living_read_target(living)? else {
            return None;
        };
        let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
        let [min, max] = self.entity_bounding_box(target)?;
        let bounds = horizon_core::geometry::Aabb::new(
            horizon_core::geometry::Vec3::new(min[0], min[1], min[2]),
            horizon_core::geometry::Vec3::new(max[0], max[1], max[2]),
        );
        let w = self.mob_world_base(&[]);
        Some(m.melee_reaches(&w, bounds))
    }

    /// `LivingEntity.canFreeze`: the decision the freeze tick itself runs — a
    /// mob's (`ai::can_freeze`: not `#freeze_immune_entity_types`, no
    /// `#freeze_immune_wearables` worn), a player's (`PlayerMotion::can_freeze`:
    /// not a spectator, no immune armor). None for a stale handle, an armor
    /// stand or the dragon.
    pub(super) fn living_can_freeze(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                let w = self.mob_world_base(&[]);
                Some(horizon_client::mobs::ai::can_freeze(m, &w))
            }
            t => Some(self.native_player_body(t)?.can_freeze()),
        }
    }

    /// `LivingEntity.canBreatheUnderwater`: the species' own breath — a
    /// fish's, an axolotl's, a construct's (`breathes_water`, the
    /// `#can_breathe_under_water` tag); a player answers false (no player
    /// kind is in the tag). The tag read only, not the whole drown
    /// decision: the air tick itself also keeps the air up behind Water
    /// Breathing, the conduit's power and a player's invulnerability,
    /// which this read does not carry. None for a stale handle, an armor
    /// stand or the dragon.
    pub(super) fn living_can_breathe_underwater(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            Target::Mob(id) => Some(
                self.mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)?
                    .kind
                    .flags
                    .breathes_water,
            ),
            Target::Player | Target::Guest(_) => Some(false),
            _ => None,
        }
    }

    /// The bed a sleeper lies in, as its block faces
    /// (`LivingEntity.getBedOrientation` over `BedBlock.getBedOrientation`):
    /// the block at the sleeping position, its `facing` where that block is
    /// one of `#minecraft:beds`. None where the sleeper keeps no position,
    /// the block is not a bed, or the handle is stale.
    pub(super) fn living_bed_orientation(&self, living: LivingRef) -> Option<Direction> {
        let pos = self.living_sleeping_pos(living)?;
        let w = self.mob_world_base(&[]);
        let name = w.block_name(pos[0], pos[1], pos[2]);
        if !w.has_tag("minecraft:beds", name) {
            return None;
        }
        match w.prop(pos[0], pos[1], pos[2], "facing") {
            Some("north") => Some(Direction::North),
            Some("south") => Some(Direction::South),
            Some("west") => Some(Direction::West),
            Some("east") => Some(Direction::East),
            _ => None,
        }
    }

    /// The entity's health (`LivingEntity.getHealth`; Paper's
    /// `Damageable#getHealth`). During a player's turn only that player
    /// resolves: the hub is out for their action, and other players'
    /// handles read `None` until it is back.
    pub(super) fn living_health(&self, living: LivingRef) -> Option<f32> {
        match self.native_living_read_target(living)? {
            Target::Player => Some(self.player.as_ref()?.health.health()),
            Target::Guest(conn) => Some(self.command_guest(conn)?.health),
            Target::Mob(id) => self
                .mobs
                .iter()
                .find(|m| m.id == id && !m.removed)
                .map(|m| m.health),
            // An armor stand carries the fixed 20 the game gives it: lava
            // does not hurt it and splash water reads the very field.
            Target::Stand(id) => self
                .armor_stands
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.health),
            Target::Dragon(id) => self
                .dragon
                .as_ref()
                .filter(|d| d.id == id)
                .map(|d| d.health),
            _ => None,
        }
    }
    /// The entity's maximum health (`LivingEntity.getMaxHealth`; Paper's
    /// `Damageable#getMaxHealth`). Players and guests read their attribute
    /// map; a mob, an armor stand and the dragon their own fields (the
    /// armor stand the fixed 20 the game seeds it with, the dragon its
    /// 200) until live attribute maps cover them.
    pub(super) fn living_max_health(&self, living: LivingRef) -> Option<f32> {
        let target = self.native_living_read_target(living)?;
        match target {
            Target::Player | Target::Guest(_) => self
                .native_target_attribute(
                    target,
                    "minecraft:max_health",
                    horizon_world::attribute_map::ValueKind::Computed,
                )
                .map(|max| max as f32),
            Target::Mob(id) => self
                .mobs
                .iter()
                .find(|m| m.id == id && !m.removed)
                .map(|m| m.attrs.max_health),
            Target::Stand(_) => Some(20.0),
            Target::Dragon(_) => Some(super::dragon::MAX_HEALTH),
            _ => None,
        }
    }
    /// Whether the entity is alive (`LivingEntity.isAlive`; Paper's
    /// `Entity#isDead` is its inverse). A dying mob, mid death
    /// animation, is not.
    pub(super) fn living_alive(&self, living: LivingRef) -> Option<bool> {
        self.living_health(living).map(alive_at)
    }

    /// Sets the entity's health (`LivingEntity.setHealth`; Paper's
    /// `Damageable#setHealth`), cut to its maximum health. No heal or damage
    /// hook runs. False for a stale handle, a non-finite value, an armor stand
    /// or the dragon.
    pub(super) fn living_set_health(&mut self, living: LivingRef, health: f32) -> bool {
        if !health.is_finite() {
            return false;
        }
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .for_player(t, |g| {
                    let max = g.player.as_mut()?.attribute("minecraft:max_health").ok()? as f32;
                    let health = health.min(max);
                    let revived = g.player.as_ref()?.health.health() <= 0.0 && health > 0.0;
                    g.journal_player_health();
                    g.player.as_mut()?.set_health(health, false).ok()?;
                    if revived
                        && let Some(conn) = g.lan_acting
                        && let Some(host) = g.lan.as_mut()
                        && let Some(gi) =
                            host.hub.guests.iter().position(|guest| guest.conn == conn)
                        && host.hub.guests[gi].death_canceled
                    {
                        host.hub.guests.update(gi, |guest| {
                            guest.death_canceled = false;
                            guest.death_time = 0;
                        });
                        g.player.as_mut()?.health.dead = false;
                    }
                    Some(())
                })
                .flatten()
                .is_some(),
            Some(Target::Mob(id)) => {
                self.journal_mob_health(id);
                let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                let revived =
                    m.death_canceled && m.health <= 0.0 && health.min(m.attrs.max_health) > 0.0;
                m.health = health.clamp(0.0, m.attrs.max_health);
                m.needs_sync = true;
                if revived {
                    m.death_canceled = false;
                    m.death_time = 0;
                    self.died.remove(&id);
                }
                true
            }
            _ => false,
        }
    }
    /// Heals the entity by `amount` (`LivingEntity.heal`), through the
    /// `living_heal` hook, which may change or cancel it. A dead or dying
    /// entity isn't healed, and health stops at the maximum. False for a stale
    /// handle, a non-finite amount, a zero-health entity, an armor stand or the dragon.
    pub(super) fn living_heal(&mut self, living: LivingRef, amount: f32) -> bool {
        if !amount.is_finite()
            || !self
                .living_health(living)
                .is_some_and(|health| health > 0.0)
        {
            return false;
        }
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .for_player(t, |g| {
                    g.apply_effect_action(horizon_client::effects::EffectAction::Heal(amount));
                })
                .is_some(),
            Some(Target::Mob(id)) => {
                let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                m.heal(&self.loop_context, amount);
                m.needs_sync = true;
                true
            }
            _ => false,
        }
    }

    /// `LivingEntity.getKillCredit`: the remembered player takes precedence,
    /// even if the player cannot be resolved; otherwise the last hurting mob.
    /// Unlike vanilla, a mob that changed dimension cannot be resolved.
    pub(super) fn living_kill_credit(&self, living: LivingRef) -> Option<EntityRef> {
        let credit = match self.native_living_target(living)? {
            Target::Player => self.combat.player_credit(self.world.game_time),
            Target::Guest(conn) => self
                .guest_combat
                .get(&conn)
                .and_then(|combat| combat.player_credit(self.world.game_time)),
            Target::Mob(id) => self.last_hurt_by_player.get(&id).copied(),
            _ => None,
        };
        if let Some(credit) = credit {
            let conn = self.resolve_player_credit(credit)?;
            let id = self.player_entity_id_by_connection(conn)?;
            return self.entity(u32::try_from(id).ok()?);
        }
        self.living_last_attacker(living)
    }

    /// `LivingEntity.getLastHurtByMob`: the entity that last hurt this one,
    /// within a hundred ticks of the hurt (the window of
    /// `CombatTracker.getKiller`'s credit and a mob's hurt-by memory, as
    /// `armadillo.rs` reads it). None for a stale handle, a window that has
    /// passed, an attacker that is gone, an armor stand, the dragon or a
    /// client.
    pub(super) fn living_last_attacker(&self, living: LivingRef) -> Option<EntityRef> {
        match self.native_living_target(living)? {
            Target::Player => self
                .combat
                .kill_credit(self.world.game_time)
                .and_then(|id| self.entity(id)),
            Target::Guest(conn) => self
                .guest_combat
                .get(&conn)?
                .kill_credit(self.world.game_time)
                .and_then(|id| self.entity(id)),
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                let who =
                    m.ai.last_hurt_by
                        .filter(|_| m.age as i32 - m.ai.last_hurt_by_time <= 100)?;
                let attacker = match who {
                    Who::Mob(id) => Some(id),
                    // A player's hurt carries no id in `Who`: the hit's
                    // record names the player (`last_hurt_by_player`), the
                    // hub the guest's entity. The acting guest is resolved
                    // without the hub, which their turn takes out; the
                    // host's own record is displaced for that turn — the
                    // guest's body stands in as `player`, so the host's id
                    // is out of reach (the same None the other players'
                    // handles read while the hub is out).
                    Who::Player => {
                        let conn =
                            self.resolve_player_credit(*self.last_hurt_by_player.get(&id)?)?;
                        match conn {
                            None if self.lan_acting.is_some() => None,
                            None => Some(self.player.as_ref()?.entity_id as u32),
                            Some(conn) if self.lan_acting == Some(conn) => {
                                Some(self.lan_acting_entity?)
                            }
                            Some(conn) => Some(
                                self.lan
                                    .iter()
                                    .flat_map(|h| h.hub.guests.iter())
                                    .find(|g| g.conn == conn)?
                                    .entity_id as u32,
                            ),
                        }
                    }
                }?;
                self.entity(attacker)
            }
            _ => None,
        }
    }

    /// The stack in `slot` (`LivingEntity.getItemBySlot`). Players, guests,
    /// mobs, armor stands and the dragon store all eight slots. An armor
    /// stand's body and saddle are storage only: vanilla's `canUseSlot`
    /// refuses them for interaction. None means empty, unsupported or stale.
    /// The stack in equipment slot `slot` (`LivingEntity.getItemBySlot`):
    /// None when it is empty, the entity has no such slot (a player has no
    /// body or saddle slot), or the handle is stale. API 382.
    pub(super) fn living_equipment(
        &self,
        living: LivingRef,
        slot: EquipmentSlot,
    ) -> Option<ItemStack> {
        match self.native_living_read_target(living)? {
            Target::Player => player_slot(
                &self.inventory,
                self.selected,
                &self.armor,
                &self.offhand,
                &self.equipment,
                slot,
            ),
            Target::Guest(conn) => {
                let g = self.command_guest(conn)?;
                player_slot(
                    &g.inventory,
                    g.selected,
                    &g.armor,
                    &g.offhand,
                    &g.equipment,
                    slot,
                )
            }
            Target::Mob(id) => {
                self.mobs.iter().find(|m| m.id == id)?.equipment_stacks()[slot as usize].clone()
            }
            Target::Stand(id) => self
                .armor_stands
                .iter()
                .find(|a| a.id == id)?
                .equipment
                .get(slot as usize)
                .cloned(),
            Target::Dragon(id) => self
                .dragon
                .as_ref()
                .filter(|d| d.id == id)?
                .equipment
                .get(slot as usize)
                .cloned(),
            _ => None,
        }
    }
    /// Damage an equipped stack without an equip/unequip notification.
    pub(super) fn living_hurt_and_break(
        &mut self,
        living: LivingRef,
        slot: EquipmentSlot,
        amount: i32,
    ) -> Option<ItemStack> {
        let target = self.native_living_target(living)?;
        if matches!(target, Target::Player | Target::Guest(_)) {
            return self
                .for_player(target, |game| game.damage_player_equipment(slot, amount))
                .flatten();
        }
        let stack = self.living_equipment(living, slot)?;
        let wearer = super::durability::Wearer::Living(living.id());
        let (updated, broken) = self.damage_stack_worn(&stack, amount, wearer);
        if updated.as_ref() == Some(&stack) {
            return None;
        }
        if self.living_equipment(living, slot).as_ref() != Some(&stack) {
            return None;
        }
        match target {
            Target::Mob(id) => {
                self.mobs
                    .iter_mut()
                    .find(|mob| mob.id == id)?
                    .set_equipment_stack(slot as usize, updated);
            }
            Target::Stand(id) => {
                self.armor_stands
                    .iter_mut()
                    .find(|stand| stand.id == id)?
                    .equipment
                    .set(slot as usize, updated);
            }
            Target::Dragon(id) => {
                self.dragon
                    .as_mut()
                    .filter(|dragon| dragon.id == id)?
                    .equipment
                    .set(slot as usize, updated);
            }
            _ => return None,
        }
        if broken.is_some() {
            let event =
                horizon_client::mobs::item_break::equipment_break_event(world_equipment_slot(slot));
            self.entity_broadcast_event(living.entity(), event as u8);
        }
        broken
    }

    pub(super) fn damage_player_equipment(
        &mut self,
        slot: EquipmentSlot,
        amount: i32,
    ) -> Option<ItemStack> {
        let stack = player_slot(
            &self.inventory,
            self.selected,
            &self.armor,
            &self.offhand,
            &self.equipment,
            slot,
        )?;
        let (updated, broken) = self.damage_stack(&stack, amount, true);
        if updated.as_ref() == Some(&stack) {
            return None;
        }
        let cell = match slot {
            EquipmentSlot::MainHand => &mut self.inventory[self.selected],
            EquipmentSlot::OffHand => &mut self.offhand,
            EquipmentSlot::Body | EquipmentSlot::Saddle => {
                if self.equipment.get(slot as usize) != Some(&stack) {
                    return None;
                }
                self.equipment.set(slot as usize, updated);
                if let Some(ref broken) = broken {
                    self.award_stat("broken", &broken.item, 1);
                    self.player_equipment_broke(world_equipment_slot(slot), broken);
                }
                return broken;
            }
            _ => &mut self.armor[armor_index(slot)?],
        };
        if cell.as_ref() != Some(&stack) {
            return None;
        }
        *cell = updated;
        if let Some(ref broken) = broken {
            self.award_stat("broken", &broken.item, 1);
            self.player_equipment_broke(world_equipment_slot(slot), broken);
            if armor_index(slot).is_some() {
                self.apply_equipment();
            }
        }
        broken
    }

    /// The stack in hand `hand` (`LivingEntity.getItemInHand`). API 382.
    pub(super) fn living_hand_item(&self, living: LivingRef, hand: Hand) -> Option<ItemStack> {
        self.living_equipment(living, hand_slot(hand))
    }
    /// Puts `stack` in hand `hand` (`LivingEntity.setItemInHand`): the main
    /// hand's slot or the off hand's, written as `set_equipment`
    /// writes them, with its equip events and sound. None, air or a zero count
    /// empties the hand. False means unsupported or stale.
    pub(super) fn living_set_hand_item(
        &mut self,
        living: LivingRef,
        hand: Hand,
        stack: Option<ItemStack>,
    ) -> bool {
        self.living_set_equipment(living, hand_slot(hand), stack)
    }
    /// Puts `stack` in `slot` (`LivingEntity.setItemSlot`); None, air or a
    /// zero count empties it. Players, guests, mobs, armor stands and the
    /// dragon store all eight slots. An armor stand stores body and saddle
    /// too: `ArmorStand.canUseSlot` only stops interaction, and
    /// `LivingEntity.setItemSlot` keeps whatever it is given. False means
    /// unsupported or stale.
    /// This is a direct write: it takes effect and is final immediately, even
    /// inside `host.transaction`. A mob's write makes any equip/unequip event
    /// and equip sound immediately; a stand's or the dragon's makes neither. API 382.
    pub(super) fn living_set_equipment(
        &mut self,
        living: LivingRef,
        slot: EquipmentSlot,
        stack: Option<ItemStack>,
    ) -> bool {
        self.write_living_equipment(living, slot, stack, false)
    }
    /// The write `native_living_set_equipment` makes (arismoko/horizon#932): with `defer`,
    /// its equip sound and game event wait for the root commit of the open
    /// transaction — an abort stays quiet — while the equipment and the
    /// attribute map change at once, as later steps of the same transaction
    /// read them.
    /// Update only the changed components of a living entity's live equipment stack in place
    /// (keeping its item and count), without re-equipping it (no equip sound, game event or
    /// attribute re-application), matching vanilla's `ItemStack.set`.
    pub(super) fn edit_living_equipment_in_place(
        &mut self,
        living: LivingRef,
        slot: EquipmentSlot,
        resource: &ItemStack,
    ) -> bool {
        if self.remote.is_some() {
            return false;
        }
        let Some(t) = self.native_living_target(living) else {
            return false;
        };
        match t {
            Target::Mob(id) => {
                let Some(mob) = self.mobs.iter_mut().find(|m| m.id == id) else {
                    return false;
                };
                let old = if (slot as usize) <= 5 {
                    horizon_client::mobs::finalize::item_stack(mob, slot as usize)
                } else {
                    mob.equipment_stacks()[slot as usize].clone()
                };
                let Some(old) = old.filter(|s| s.count > 0 && s.item == resource.item) else {
                    return false;
                };
                let updated = ItemStack {
                    count: old.count,
                    ..resource.clone()
                };
                mob.set_equipment_stack(slot as usize, Some(updated))
            }
            Target::Stand(id) => {
                let Some(stand) = self.armor_stands.iter_mut().find(|a| a.id == id) else {
                    return false;
                };
                let Some(old) = stand
                    .equipment
                    .get(slot as usize)
                    .filter(|s| s.count > 0 && s.item == resource.item)
                else {
                    return false;
                };
                let updated = ItemStack {
                    count: old.count,
                    ..resource.clone()
                };
                stand.equipment.set(slot as usize, Some(updated));
                true
            }
            Target::Dragon(id) => {
                let Some(dragon) = self.dragon.as_mut().filter(|d| d.id == id) else {
                    return false;
                };
                let Some(old) = dragon
                    .equipment
                    .get(slot as usize)
                    .filter(|s| s.count > 0 && s.item == resource.item)
                else {
                    return false;
                };
                let updated = ItemStack {
                    count: old.count,
                    ..resource.clone()
                };
                dragon.equipment.set(slot as usize, Some(updated));
                true
            }
            Target::Player | Target::Guest(_) => self
                .for_player(t, |g| {
                    let old = match slot {
                        EquipmentSlot::MainHand => {
                            g.inventory.get(g.selected).and_then(Option::as_ref)
                        }
                        EquipmentSlot::OffHand => g.offhand.as_ref(),
                        EquipmentSlot::Head => g.armor[0].as_ref(),
                        EquipmentSlot::Chest => g.armor[1].as_ref(),
                        EquipmentSlot::Legs => g.armor[2].as_ref(),
                        EquipmentSlot::Feet => g.armor[3].as_ref(),
                        EquipmentSlot::Body => g.equipment.get(6),
                        EquipmentSlot::Saddle => g.equipment.get(7),
                    };
                    let Some(old) = old.filter(|s| s.count > 0 && s.item == resource.item) else {
                        return false;
                    };
                    let updated = ItemStack {
                        count: old.count,
                        ..resource.clone()
                    };
                    match slot {
                        EquipmentSlot::MainHand => g.inventory[g.selected] = Some(updated),
                        EquipmentSlot::OffHand => g.offhand = Some(updated),
                        EquipmentSlot::Head => g.armor[0] = Some(updated),
                        EquipmentSlot::Chest => g.armor[1] = Some(updated),
                        EquipmentSlot::Legs => g.armor[2] = Some(updated),
                        EquipmentSlot::Feet => g.armor[3] = Some(updated),
                        EquipmentSlot::Body => {
                            let _ = g.equipment.set(6, Some(updated));
                        }
                        EquipmentSlot::Saddle => {
                            let _ = g.equipment.set(7, Some(updated));
                        }
                    }
                    true
                })
                .unwrap_or(false),
            _ => false,
        }
    }

    pub(super) fn write_living_equipment(
        &mut self,
        living: LivingRef,
        slot: EquipmentSlot,
        stack: Option<ItemStack>,
        defer: bool,
    ) -> bool {
        // A client's copy changes only when the server says so.
        if self.remote.is_some() {
            return false;
        }
        let Some(t) = self.native_living_target(living) else {
            return false;
        };
        let stack = equipment_stack(stack);
        let equippable = stack.as_ref().and_then(|s| self.equippable_slot_sound(s));
        let hook_stack = stack.clone();
        if let Target::Mob(id) = t {
            let Some(mob) = self.mobs.iter_mut().find(|m| m.id == id) else {
                return false;
            };
            let old = if (slot as usize) <= 5 {
                horizon_client::mobs::finalize::item_stack(mob, slot as usize)
            } else {
                mob.equipment_stacks()[slot as usize].clone()
            };
            let changed = match (&old, &stack) {
                (None, None) => false,
                (Some(a), Some(b)) => !a.same_item_same_components(b),
                _ => true,
            };
            if !mob.set_equipment_stack(slot as usize, stack) {
                return false;
            }
            if changed && !mob.first_tick {
                let at = mob.position;
                let sound = equippable.as_ref().and_then(|(equip_slot, sound)| {
                    (!mob.silent && *equip_slot as usize == slot as usize)
                        .then(|| {
                            super::dispenser::equip_sound(mob, *equip_slot, Some(sound.clone()))
                        })
                        .flatten()
                });
                let sound = match (sound, &hook_stack) {
                    (Some(sound), Some(stack)) => {
                        self.mod_equip_sound(stack, self.equip_slot_name(slot), Some(sound))
                    }
                    (sound, _) => sound,
                };
                if defer {
                    self.after_commit(super::transactions::After::Equip {
                        at: [at.x, at.y, at.z],
                        sound,
                        equips: equippable.is_some(),
                        who: id,
                    });
                } else {
                    let ctx = self.who_context(Some(horizon_client::mobs::Who::Mob(id)), None);
                    self.equip_item_effects([at.x, at.y, at.z], sound, equippable.is_some(), ctx);
                }
            }
            // The stack's attribute modifiers go on the live map at once, so
            // the next read — a hit's armor, a `LivingRef`'s — sees them (arismoko/horizon#941).
            self.collect_mob_equipment_attributes(id);
            return true;
        }
        // `LivingEntity.onEquipItem` for the entities that keep no equip state
        // of their own: the stand and the dragon (not silent, never spectators).
        let (old, at, first_tick) = match t {
            Target::Stand(id) => self.armor_stands.iter().find(|a| a.id == id).map(|a| {
                (
                    a.equipment.get(slot as usize).cloned(),
                    a.position,
                    a.first_tick,
                )
            }),
            Target::Dragon(id) => self.dragon.as_ref().filter(|d| d.id == id).map(|d| {
                (
                    d.equipment.get(slot as usize).cloned(),
                    d.position,
                    d.first_tick(),
                )
            }),
            _ => None,
        }
        .map_or((None, None, true), |(old, at, first)| {
            (old, Some(at), first)
        });
        let written = match self
            .slots_named(&Owner::Entity(t), slot_name(slot))
            .as_slice()
        {
            // This path owns onEquipItem below, including immediate writes.
            // The generic stand slot writer must not emit it a second time.
            [s] => self.slot_set_with_effects(s, stack.clone(), false),
            _ => false,
        };
        if let (true, Some(at), false) = (written, at, first_tick) {
            let same = match (&old, &stack) {
                (None, None) => true,
                (Some(a), Some(b)) => a.same_item_same_components(b),
                _ => false,
            };
            if !same {
                let sound = equippable.as_ref().and_then(|(equip_slot, sound)| {
                    (*equip_slot as usize == slot as usize).then(|| sound.clone())
                });
                let sound = match (sound, &hook_stack) {
                    (Some(sound), Some(stack)) => {
                        self.mod_equip_sound(stack, self.equip_slot_name(slot), Some(sound))
                    }
                    (sound, _) => sound,
                };
                let (Target::Stand(id) | Target::Dragon(id)) = t else {
                    unreachable!("only a stand or the dragon gets here")
                };
                if defer {
                    self.after_commit(super::transactions::After::Equip {
                        at: [at.x, at.y, at.z],
                        sound,
                        equips: equippable.is_some(),
                        who: id,
                    });
                } else {
                    let ctx_who = Some(horizon_client::mobs::Who::Mob(id));
                    let ctx = self.who_context(ctx_who, None);
                    self.equip_item_effects([at.x, at.y, at.z], sound, equippable.is_some(), ctx);
                }
            }
        }
        written
    }

    /// The slot and sound `stack`'s `equippable` component names
    /// (`Equippable.slot`, `equipSound`).
    pub(super) fn equippable_slot_sound(
        &self,
        stack: &ItemStack,
    ) -> Option<(super::dispenser::Slot, String)> {
        let name = horizon_client::item_sync::equippable_slot(stack, self.items())?;
        let equip_slot = super::dispenser::Slot::from_name(&name)?;
        let sound = match stack.data().and_then(|d| d.other("minecraft:equippable")) {
            Some(component) => match component.get("equip_sound") {
                Some(horizon_core::nbt::Tag::String(sound)) => Some(sound.to_string_lossy()),
                _ => None,
            },
            None => self
                .items()
                .get(&stack.item)
                .and_then(|i| i.equip_sound.clone()),
        }
        .unwrap_or_else(|| "minecraft:item.armor.equip_generic".into());
        Some((equip_slot, sound))
    }

    /// The effects of `LivingEntity.onEquipItem` once the guards passed (server
    /// side, not a spectator, not the first tick, another item): the equip
    /// sound when there is one, and the `equip` (the stack is equippable) or
    /// `unequip` game event.
    pub(in crate::game) fn equip_item_effects(
        &mut self,
        at: [f64; 3],
        sound: Option<String>,
        equips: bool,
        ctx: horizon_client::sculk::Context,
    ) {
        if let Some(sound) = sound {
            self.audio.play(&sound, Some(at), 1.0, 1.0);
        }
        self.post_game_event(
            if equips {
                "minecraft:equip"
            } else {
                "minecraft:unequip"
            },
            at,
            ctx,
        );
    }
    /// Throws `stack`, which the mod holds, from the eyes (`LivingEntity.drop`,
    /// `ServerPlayer.drop`), never through a slot: along the view with a
    /// main-hand swing, or with `throw_randomly` scattered with none, as a
    /// death's drops. `include_thrower_name` sets the thrower, and a player's
    /// throw along the view then counts in its stats and fires `item_toss`.
    /// None for an empty stack, a stand or the dragon, a stale handle, or an
    /// item a mod kept out. API @API:living_refs@.
    pub(super) fn living_drop(
        &mut self,
        living: LivingRef,
        stack: ItemStack,
        throw_randomly: bool,
        include_thrower_name: bool,
    ) -> Option<EntityRef> {
        if self.entity_ids_exhausted() {
            return None;
        }
        let target = self.native_living_target(living)?;
        let stack = equipment_stack(Some(stack))?;
        let mut item = None;
        match target {
            Target::Mob(id) => {
                if !throw_randomly {
                    self.living_swing(living, Hand::Main, true);
                }
                item = self.native_mob_drop(id, stack, throw_randomly, include_thrower_name);
            }
            Target::Player | Target::Guest(_) => {
                self.native_as_living_player(target, |g| {
                    item = g.native_player_drop(stack, throw_randomly, include_thrower_name);
                });
            }
            _ => {}
        }
        Some(EntityRef::new(living.entity().epoch(), item?))
    }
    /// `TamableAnimal.isTame`, `AbstractHorse.isTamed`: None for a kind that
    /// can't be tamed or a stale handle. API @API:living_refs@.
    pub(super) fn living_is_tamed(&self, living: LivingRef) -> Option<bool> {
        self.native_tamable(living).map(|m| m.extra.tame)
    }
    /// Sets the tame flag of a tamable mob (`TamableAnimal.setTame(tame, false)`):
    /// the owner stays and the taming side effects do not run. Marks the mob for
    /// sync. False for a kind that can't be tamed, a player, or a stale handle.
    pub(super) fn living_set_tamed(&mut self, living: LivingRef, tamed: bool) -> bool {
        let Some(Target::Mob(id)) = self.native_living_target(living) else {
            return false;
        };
        self.mobs
            .iter_mut()
            .find(|m| m.id == id && m.is_tamable())
            .is_some_and(|m| {
                m.extra.tame = tamed;
                m.needs_sync = true;
                true
            })
    }
    /// The owner's UUID (`OwnableEntity.getOwnerReference`): None for a wild
    /// mob, a kind that can't be tamed, or a stale handle. API @API:living_refs@.
    pub(super) fn living_owner(&self, living: LivingRef) -> Option<u128> {
        let owner = self.native_tamable(living)?.extra.owner?;
        Some(horizon_client::lan::playerdata::ints_uuid(owner))
    }
    /// The mob a handle names, when it is a `TamableAnimal` or an `AbstractHorse`.
    fn native_tamable(&self, living: LivingRef) -> Option<&Mob> {
        let Target::Mob(id) = self.native_living_target(living)? else {
            return None;
        };
        self.mobs.iter().find(|m| m.id == id && m.is_tamable())
    }
    /// Runs `f` as the player `target` names: the one acting now, or a guest
    /// in the level in place through `as_guest` (`native_as_player`). False
    /// when it didn't run.
    fn native_as_living_player(&mut self, target: Target, f: impl FnOnce(&mut Self)) -> bool {
        let uuid = match target {
            Target::Guest(conn) => match self.command_guest(conn) {
                Some(g) if g.dimension == self.dim.id() => g.uuid,
                _ => return false,
            },
            _ => self.native_acting_id(),
        };
        self.native_as_player(uuid, f)
    }
    /// The acting player's half of `living_drop`: the id of the item entity.
    fn native_player_drop(
        &mut self,
        stack: ItemStack,
        randomly: bool,
        thrown_from_hand: bool,
    ) -> Option<u32> {
        if randomly {
            let eye = self.eye_position()?;
            self.throw_from_eyes(stack, eye, true, thrown_from_hand)
        } else if thrown_from_hand {
            self.player_drop(stack)
        } else {
            self.drop_plain(stack)
        }
    }
    /// A mob's half of `living_drop`: the id of the item entity.
    fn native_mob_drop(
        &mut self,
        id: u32,
        stack: ItemStack,
        randomly: bool,
        thrown_from_hand: bool,
    ) -> Option<u32> {
        let m = self.mobs.iter_mut().find(|m| m.id == id)?;
        let v = horizon_client::entities::drop_motion(&mut m.random, m.yaw, m.head_pitch, randomly);
        let at = [m.position.x, m.eye_y() - f64::from(0.3f32), m.position.z];
        let thrower = thrown_from_hand.then(|| self.uuid_for(id));
        let id = self.spawn_item(stack, at, v, 40)?;
        let item = self.dropped_item_mut(id)?;
        item.thrower = thrower;
        Some(item.id)
    }
}

#[cfg(test)]
mod tests {
    
    use super::*;
    

    #[test]
    fn alive_is_health_above_zero_as_in_vanilla() {
        assert!(alive_at(0.5));
        assert!(!alive_at(0.0));
        assert!(!alive_at(-1.0));
        assert!(!alive_at(f32::NAN));
    }

    #[test]
    fn air_and_zero_count_are_empty_on_write() {
        assert!(equipment_stack(Some(ItemStack::new("minecraft:air", 1))).is_none());
        assert!(equipment_stack(Some(ItemStack::new("minecraft:stone", 0))).is_none());
        assert!(equipment_stack(Some(ItemStack::new("minecraft:stone", 1))).is_some());
    }

    #[test]
    fn a_players_slots_come_from_its_inventory_armour_and_off_hand() {
        let stack = |id: &str| Some(ItemStack::new(id, 1));
        let inventory = vec![stack("minecraft:stone"), stack("minecraft:dirt")];
        let armor = [
            stack("minecraft:iron_helmet"),
            None,
            None,
            stack("minecraft:iron_boots"),
        ];
        let offhand = stack("minecraft:shield");
        let mut equipment = horizon_items::equipment::Equipment::default();
        equipment.set(horizon_items::equipment::SADDLE, stack("minecraft:saddle"));
        let at =
            |slot| player_slot(&inventory, 1, &armor, &offhand, &equipment, slot).map(|s| s.item);
        assert_eq!(
            at(EquipmentSlot::MainHand).as_deref(),
            Some("minecraft:dirt")
        );
        assert_eq!(
            at(EquipmentSlot::OffHand).as_deref(),
            Some("minecraft:shield")
        );
        assert_eq!(
            at(EquipmentSlot::Head).as_deref(),
            Some("minecraft:iron_helmet")
        );
        assert_eq!(
            at(EquipmentSlot::Feet).as_deref(),
            Some("minecraft:iron_boots")
        );
        assert_eq!(at(EquipmentSlot::Chest), None);
        assert_eq!(at(EquipmentSlot::Body), None);
        assert_eq!(
            at(EquipmentSlot::Saddle).as_deref(),
            Some("minecraft:saddle")
        );
    }

    #[test]
    fn every_equipment_slot_has_its_own_item_command_name() {
        let names = EquipmentSlot::ALL.map(slot_name);
        for (i, n) in names.iter().enumerate() {
            assert!(!names[..i].contains(n), "{n} named twice");
        }
    }

}


