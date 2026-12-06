//! `/data` (DataCommands), `/tag` (TagCommand) and `/summon` with NBT: entity,
//! block entity and storage data accessors over the game state.
use super::command_host::{data::DataTarget, tag::TagTargets};
use super::{Arg, Context, Game, R, Target, err};
use horizon_client::{
    containers::BlockEntity,
    data_cmd::{self, path_error},
    entity_nbt,
    nbt_path::NbtPath,
    save::{self, random_uuid},
    snbt,
    text::Text,
};
use horizon_core::nbt::{Compound, JavaString, Tag, parse_snbt};

/// A `DataAccessor`.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::game) enum DataRef {
    Entity(Target),
    Block([i32; 3]),
    Storage(String),
}

fn empty() -> Tag {
    Tag::Compound(Compound::new())
}
fn set_key(tag: &mut Tag, key: &str, value: Tag) {
    if let Tag::Compound(c) = tag {
        c.insert(JavaString::from(key), value);
    }
}
/// `SummonCommand.spawnEntity`'s name for a kind no command target stands for:
/// its entity type's. An item is the exception: `EntityType`'s factory leaves
/// `ItemStack.EMPTY`, which `ItemEntity.readAdditionalSaveData` discards, and
/// `ItemEntity.getName` reads that empty stack's item name, which is the
/// air item's: "Air" (`block.minecraft.air`), not the type's name.
pub(super) fn summon_type_name(kind: &str) -> Text {
    if kind.trim_start_matches("minecraft:") == "item" {
        return Text::translate("block.minecraft.air", &[]);
    }
    Text::translate(&super::entity_name_key(kind), &[])
}
/// `EntityType.loadEntityRecursive` snaps every entity of the stack,
/// passengers included, to the position (`/summon`, `summon`).
pub(in crate::game) fn place_summoned(tag: &mut Tag, pos: [f64; 3]) {
    let p = pos.map(|v| Tag::Double(v.to_bits()));
    set_key(tag, "Pos", Tag::List(p.to_vec()));
    // Entity.load: an absent Fire reads as 0 (until the entity moves).
    if tag.get("Fire").is_none() {
        set_key(tag, "Fire", Tag::Short(0));
    }
    if tag.get("Rotation").is_none() {
        set_key(
            tag,
            "Rotation",
            Tag::List(vec![
                Tag::Float(0.0f32.to_bits()),
                Tag::Float(0.0f32.to_bits()),
            ]),
        );
    }
    if let Tag::Compound(c) = tag
        && let Some(Tag::List(riders)) = c.get_mut(&"Passengers".into())
    {
        for r in riders {
            if matches!(r, Tag::Compound(_)) {
                place_summoned(r, pos);
            }
        }
    }
}

impl Game<'_> {
    // ---- entity data ---------------------------------------------------

    /// `NbtPredicate.getEntityTagToCompare`: the entity as saved. An entity
    /// in another level is read in the level that holds it.
    pub(in crate::game) fn command_target_nbt(&mut self, t: Target) -> Option<Tag> {
        self.in_read_target_level(t, |g| {
            let mut body = g.entity_nbt_in_level(t)?;
            if !matches!(
                t,
                Target::Mob(_) | Target::Boat(_) | Target::Cart(_) | Target::Tnt(_)
            ) && let Some(id) = crate::game::native_entities::target_id(t)
            {
                g.put_mob_passengers(&mut body, id);
            }
            Some(body)
        })
        .flatten()
    }
    /// The acting player's own UUID: a guest's turn (the window's player on
    /// the server thread) keeps the world owner's in `level`.
    fn saved_player_uuid(&self) -> Option<[i32; 4]> {
        self.lan_acting_uuid
            .map(horizon_client::lan::playerdata::uuid_ints)
            .or(self.level.player_uuid)
    }
    /// [`Self::entity_nbt`] of the player whose turn it is.
    pub(in crate::game) fn player_nbt(&mut self) -> Option<Tag> {
        self.player.as_ref()?;
        self.sync_level();
        let mut tag = self.level.player_tag();
        // `ServerPlayer.addAdditionalSaveData` always stores the tracker.
        self.load_warden_tracker();
        set_key(
            &mut tag,
            "warden_spawn_tracker",
            self.sculk.tracker.to_nbt(),
        );
        if let Some(u) = self.saved_player_uuid() {
            set_key(&mut tag, "UUID", Tag::IntArray(u.to_vec()));
        }
        // NbtPredicate.getEntityTagToCompare: a player's held stack.
        let selected = self.level.selected_slot;
        let held = match tag.get("Inventory") {
            Some(Tag::List(items)) => items
                .iter()
                .find(|i| matches!(i.get("Slot"), Some(Tag::Byte(b)) if i32::from(*b) == selected))
                .cloned(),
            _ => None,
        };
        if let Some(mut stack) = held {
            if let Tag::Compound(c) = &mut stack {
                c.remove(&"Slot".into());
            }
            set_key(&mut tag, "SelectedItem", stack);
        }
        Some(tag)
    }
    fn entity_nbt_in_level(&mut self, t: Target) -> Option<Tag> {
        let player_uuid = self.saved_player_uuid();
        Some(match t {
            // `FishingHook.shouldBeSaved` is false, and it keeps no compound here.
            // Neither is saved: `FishingHook.shouldBeSaved` and
            // `EnderDragonPart.shouldBeSaved` are false.
            Target::Hook(_) | Target::DragonPart(_) => return None,
            // Stage 3's save owns the general record; none is saved here.
            Target::General(_) => return None,
            Target::Guest(_) => {
                return self
                    .for_player(t, |g| g.command_target_nbt(Target::Player))
                    .flatten();
            }
            Target::Player => return self.player_nbt(),
            Target::Mob(id) => {
                // `saveWithoutId` writes the entity as saved, riders under
                // `Passengers`: `/data get` reads the same tree persistence does (arismoko/horizon#1519).
                let i = self.mobs.iter().position(|m| m.id == id)?;
                let mut tag = self.mob_tree_nbt(i);
                let session = self
                    .lan_trade_conn(id)
                    .and_then(|conn| self.lan_trade_session(conn))
                    .or_else(|| {
                        self.station
                            .as_ref()
                            .and_then(|s| s.merchant.as_ref())
                            .filter(|m| m.mob == Some(id))
                            .map(|m| &*m.session)
                    });
                if let (Some(session), Tag::Compound(data)) = (session, &mut tag) {
                    data.insert("Offers".into(), entity_nbt::offers_to_nbt(&session.offers));
                    data.insert("Xp".into(), Tag::Int(session.xp));
                }
                tag
            }
            Target::Item(id) => {
                let uuid = self.uuid_for(id);
                let e = self.dropped.iter().find(|e| e.id == id)?;
                let mut tag = entity_nbt::item_entity_to_nbt_with_items(
                    e,
                    uuid,
                    self.persist.raw.get(&id),
                    self.items(),
                );
                self.save_portal_cooldown(id, &mut tag);
                tag
            }
            Target::Stand(id) => {
                let uuid = self.uuid_for(id);
                let a = self.armor_stands.iter().find(|a| a.id == id)?;
                let mut tag = entity_nbt::armor_stand_to_nbt(a, uuid, self.persist.raw.get(&id));
                self.save_portal_cooldown(id, &mut tag);
                tag
            }
            Target::Frame(id) => {
                let uuid = self.uuid_for(id);
                let f = self.item_frames.iter().find(|f| f.id == id)?;
                entity_nbt::item_frame_to_nbt(f, uuid, self.persist.raw.get(&id))
            }
            Target::Painting(id) => {
                let uuid = self.uuid_for(id);
                let p = self.paintings.iter().find(|p| p.id == id)?;
                entity_nbt::painting_to_nbt(p, uuid, self.persist.raw.get(&id))
            }
            Target::Boat(id) => {
                let uuid = self.uuid_for(id);
                let i = self.boats.iter().position(|b| b.id == id)?;
                let b = &self.boats[i];
                let mut tag = b.to_nbt(uuid, self.persist.raw.get(&id));
                // Entity.saveWithoutId: the actual runtime passenger tree.
                self.put_mob_passengers(&mut tag, id);
                // AbstractBoat.addAdditionalSaveData: the live or pending leash.
                self.write_boat_leash(&mut tag, i);
                self.save_portal_cooldown(id, &mut tag);
                tag
            }
            Target::Cart(id) => {
                let uuid = self.uuid_for(id);
                let c = self.carts.iter().find(|c| c.id == id)?;
                let mut tag = c.to_nbt(uuid, self.persist.raw.get(&id));
                self.put_mob_passengers(&mut tag, id);
                self.save_portal_cooldown(id, &mut tag);
                tag
            }
            Target::Fangs(id) => {
                let uuid = self.uuid_for(id);
                let f = self.fangs.list.iter().find(|f| f.id == id)?;
                self.fangs_to_nbt(f, uuid)
            }
            Target::Other(id) => {
                let uuid = self.uuid_for(id);
                let o = self.others.iter().find(|o| o.id == id)?.clone();
                self.other_to_nbt(&o, uuid)
            }
            Target::Orb(id) => {
                let uuid = self.uuid_for(id);
                let tag = entity_nbt::orb_to_nbt(self.orbs.iter().find(|o| o.id == id)?, uuid);
                let mut tag = crate::game::persist::with_raw(tag, self.persist.raw.get(&id));
                self.save_portal_cooldown(id, &mut tag);
                tag
            }
            Target::Projectile(id) => {
                let uuid = self.uuid_for(id);
                // A homing bullet's `Target` is the entity's, not the raw
                // compound's, as `save_projectile` writes it.
                let who = self
                    .creatures
                    .projectiles
                    .iter()
                    .find(|p| p.id == id)
                    .and_then(|p| match &p.kind {
                        horizon_client::projectiles::ProjectileKind::ShulkerBullet {
                            target: Some(who),
                            ..
                        } => Some(*who),
                        _ => None,
                    });
                let target = who.and_then(|who| self.save_who_uuid(who));
                let index = self.creatures.projectiles.iter().position(|p| p.id == id)?;
                let mob_owner = self.projectile_owner_uuid(index);
                let p = &self.creatures.projectiles[index];
                let owner = if p.owner == Some(horizon_client::mobs::Who::Player) {
                    player_uuid
                } else {
                    mob_owner
                };
                let in_block = p
                    .arrow
                    .as_ref()
                    .and_then(|a| a.last_state)
                    .map(|s| self.state_to_nbt(s));
                let raw = self.persist.raw.get(&id);
                // Projectile.addAdditionalSaveData stores the retained EntityReference,
                // including an owner that is not currently resolved to a live entity.
                let mut tag =
                    entity_nbt::arrow_to_nbt(p, uuid, p.owner_uuid.or(owner), in_block, raw)
                        .or_else(|| entity_nbt::fireball_to_nbt(p, uuid, owner, raw))
                        .or_else(|| entity_nbt::throwable_to_nbt(p, uuid, owner, raw))
                        .or_else(|| {
                            entity_nbt::spit_or_bullet_to_nbt(p, uuid, owner, target, raw)
                        })?;
                self.save_projectile_portal_cooldown(p, &mut tag);
                tag
            }
            Target::Crystal(id) => {
                let c = self.crystals.iter().find(|c| c.id == id)?;
                let raw = self.persist_anon("minecraft:end_crystal", c.position);
                let uuid = self.persist.uuids.get(&id).copied();
                let tag = c.to_nbt(uuid.unwrap_or_else(random_uuid), raw);
                crate::game::persist::with_raw(tag, self.persist.raw.get(&id))
            }
            Target::Dragon(id) => {
                let d = self.dragon.as_ref().filter(|d| d.id == id)?;
                let raw = self.persist_anon("minecraft:ender_dragon", d.position);
                let uuid = self.persist.uuids.get(&id).copied();
                let tag = d.to_nbt(uuid.unwrap_or_else(random_uuid), raw);
                crate::game::persist::with_raw(tag, self.persist.raw.get(&id))
            }
            Target::Tnt(id) => {
                let i = self.tnts.iter().position(|t| t.id == id)?;
                self.tnt_nbt(i)
            }
            Target::Cushion(id) => {
                let uuid = self.uuid_for(id);
                let c = self.cushions.iter().find(|c| c.id == id)?;
                entity_nbt::cushion_to_nbt(c, uuid, self.persist.raw.get(&id))
            }
            Target::Falling(id) => {
                let f = self.falling.iter().find(|f| f.id == id)?.clone();
                let (uuid, raw) = match &f.saved {
                    Some(saved) => (saved.0, Some(&saved.1)),
                    None => (self.uuid_for(id), None),
                };
                let tag = entity_nbt::falling_block_to_nbt(
                    self.state_to_nbt(f.state),
                    f.position,
                    f.velocity,
                    f.age,
                    f.drop_item,
                    f.damage,
                    f.fall_distance,
                    f.on_ground,
                    f.rotation,
                    uuid,
                );
                crate::game::persist::with_raw(tag, raw)
            }
            Target::Rocket(id) => {
                let uuid = self.uuid_for(id);
                let r = self.rockets.iter().find(|r| r.id == id)?;
                r.to_nbt(uuid, player_uuid, self.persist.raw.get(&id))
            }
            Target::Cloud(id) => {
                let uuid = self.uuid_for(id);
                let c = self.breath_clouds.iter().find(|c| c.id == id)?;
                let [x, y, z] = c.at;
                let [yaw, pitch] = self
                    .persist
                    .raw
                    .get(&id)
                    .map_or([0.0; 2], horizon_client::entity_nbt::loaded_rotation);
                // Read the live cloud, including its current radius and age;
                // the raw compound alone does not contain generated clouds.
                let mut tag = self.other_to_nbt(
                    &super::OtherEntity {
                        attachment_lifetime: Default::default(),
                        join: Default::default(),
                        id,
                        kind: "minecraft:area_effect_cloud".into(),
                        item_transformation: None,
                        interaction: None,
                        knot_check: None,
                        eye: None,
                        position: horizon_core::geometry::Vec3::new(x, y, z),
                        yaw,
                        pitch,
                    },
                    uuid,
                );
                // Entity.saveWithoutId's common fields, also for a cloud never saved.
                crate::game::persist::write_static_entity_fields(&mut tag);
                set_key(&mut tag, "Age", Tag::Int(c.age));
                set_key(&mut tag, "Duration", Tag::Int(c.duration));
                set_key(&mut tag, "Radius", Tag::Float(c.radius.to_bits()));
                let wait = c.potion.as_ref().map_or(20, |p| p.settings.wait_time);
                set_key(&mut tag, "WaitTime", Tag::Int(wait));
                if let Some(p) = &c.potion {
                    set_key(
                        &mut tag,
                        "ReapplicationDelay",
                        Tag::Int(p.settings.reapplication_delay),
                    );
                    set_key(
                        &mut tag,
                        "DurationOnUse",
                        Tag::Int(p.settings.duration_on_use),
                    );
                    set_key(
                        &mut tag,
                        "RadiusOnUse",
                        Tag::Float(p.settings.radius_on_use.to_bits()),
                    );
                    set_key(
                        &mut tag,
                        "RadiusPerTick",
                        Tag::Float(p.radius_per_tick.to_bits()),
                    );
                    if p.settings.duration_scale != 1.0 {
                        set_key(
                            &mut tag,
                            "potion_duration_scale",
                            Tag::Float(p.settings.duration_scale.to_bits()),
                        );
                    } else if let Tag::Compound(c) = &mut tag {
                        c.remove(&"potion_duration_scale".into());
                    }
                }
                tag
            }
            Target::Trident(id) => {
                let uuid = self.uuid_for(id);
                let t = self.tridents.iter().find(|t| t.id == id)?;
                t.to_nbt(uuid, self.pack.assets.registry, self.persist.raw.get(&id))
            }
            Target::Spawner(id) => {
                let s = self.ominous_spawners.iter().find(|s| s.id == id)?;
                let [x, y, z] = s.position;
                entity_nbt::ominous_item_spawner_to_nbt(
                    &s.item,
                    horizon_core::geometry::Vec3::new(x, y, z),
                    s.spawn_item_after,
                    s.uuid,
                    s.raw.as_deref(),
                )
            }
            // LeashFenceKnotEntity saves nothing of its own: the common
            // entity fields, as an explicitly summoned knot's.
            Target::Knot(id) => {
                let fence = self.natural_knot(id)?;
                let uuid = *self.persist.uuids.get(&id)?;
                let knot = super::OtherEntity {
                    attachment_lifetime: Default::default(),
                    // A serialization view, not a second resident entity.
                    join: horizon_client::join_seq::JoinSeq::UNJOINED,
                    id,
                    kind: "minecraft:leash_knot".into(),
                    position: horizon_client::mobs::leash::knot_state(fence).position,
                    yaw: 0.0,
                    pitch: 0.0,
                    item_transformation: None,
                    interaction: None,
                    knot_check: None,
                    eye: None,
                };
                let mut tag = self.other_to_nbt(&knot, uuid);
                // Entity.saveWithoutId writes `remainingFireTicks` always; the
                // knot's never changes (BlockAttachedEntity.tick has no
                // baseTick).
                set_key(&mut tag, "Fire", Tag::Short(0));
                tag
            }
        })
    }
    /// `Entity.load` of new data (`EntityDataAccessor.setData`): the entity is
    /// rebuilt from its compound, keeping its id and UUID. Also what
    /// `TypedEntityData.loadInto` is: a spawn egg's data on the mob it spawned.
    pub(in crate::game) fn apply_entity_nbt(&mut self, t: Target, mut tag: Tag) -> R<()> {
        let stale = || err("commands.data.merge.failed", &[]);
        // `Entity.load` reads `Tags` into the entity's set whatever the kind, and
        // the compound kept below is what commands and saves read it back from.
        Self::normalize_loaded_tags(&mut tag);
        // `Entity.load` keeps only the fields it reads, so vanilla drops a key it
        // does not know on `EntityDataAccessor.setData` (and on
        // `TypedEntityData.loadInto`). `horizon:finalize` is worldgen's, and
        // `Game::load_mob` would run the finalize it asks for on the next load.
        strip_finalize_tree(&mut tag);
        // Entity.load does not read Passengers: the riders stay, and so do the
        // passengers the load kept raw (none, when it kept none).
        if let Tag::Compound(c) = &mut tag {
            c.remove(&"Passengers".into());
            // Tags is a list of strings: the elements that are not strings fail to
            // decode, the others stay. CustomName is a text: another type drops it.
            let kept_tags = match c.get(&"Tags".into()) {
                Some(Tag::List(l)) => Some(
                    l.iter()
                        .filter(|e| matches!(e, Tag::String(_)))
                        .cloned()
                        .collect::<Vec<_>>(),
                ),
                Some(_) => Some(Vec::new()),
                None => None,
            };
            if let Some(kept) = kept_tags {
                if kept.is_empty() {
                    c.remove(&"Tags".into());
                } else {
                    c.insert("Tags".into(), Tag::List(kept));
                }
            }
            let bad_name = c.get(&"CustomName".into()).is_some_and(|t| {
                !matches!(t, Tag::String(_) | Tag::Compound(_) | Tag::List(_))
            });
            if bad_name {
                c.remove(&"CustomName".into());
            }
        }
        match t {
            // EntityDataAccessor.setData: players can't be modified, guests neither.
            Target::Player | Target::Guest(_) => {
                return Err(err("commands.data.entity.invalid", &[]));
            }
            Target::Mob(id) => {
                let uuid = self.uuid_for(id);
                let kind = self
                    .mobs
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.kind.id.clone());
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
                if let Some(k) = kind {
                    set_key(&mut tag, "id", Tag::String(k.as_str().into()));
                }
                let mut new = entity_nbt::mob_from_nbt(
                    &tag,
                    self.res.mob_types(),
                    id,
                    Some(self.pack.assets.registry),
                )
                .ok_or_else(stale)?;
                new.clean_saved_stacks(&tag, &self.items().component_defaults);
                horizon_client::mobs::armor::prepare(&new, &self.motion.attributes);
                self.resolve_loaded_profession(&mut new);
                let unresolved = self
                    .stations()
                    .professions
                    .state_index(&new.extra.profession)
                    .is_none();
                if let Some(slot) = self.mobs.iter_mut().find(|m| m.id == id) {
                    // LivingEntity.readAdditionalSaveData only replaces a decoded
                    // Brain. Keep the Allay's modeled LIKED_PLAYER when the
                    // required root memory map cannot load; valid empty maps clear it.
                    let keep_liked_player = slot.species() == horizon_client::mobs::Species::Allay
                        && !matches!(
                            tag.get("Brain").and_then(|brain| brain.get("memories")),
                            Some(Tag::Compound(_))
                        );
                    // Runtime identity and lifetime stay on the resident owner.
                    new.join = slot.join;
                    new.random = slot.random.clone();
                    let old = horizon_client::join_seq::store_back(slot, new);
                    // Entity.load does not replace the live passenger graph or
                    // the runtime seating state, even for an off-level vehicle.
                    slot.extra.mount = old.extra.mount;
                    slot.extra.rider = old.extra.rider;
                    slot.extra.passenger = old.extra.passenger;
                    slot.extra.vehicle_order = old.extra.vehicle_order;
                    slot.extra.seat = old.extra.seat;
                    slot.extra.vehicle_body = old.extra.vehicle_body;
                    slot.extra.boarding_cooldown = old.extra.boarding_cooldown;
                    slot.rider = old.rider;
                    // Runtime-only state (AI, animation) carries over.
                    // Reset saved armadillo sensors from the resident random.
                    if slot.species() == horizon_client::mobs::Species::Armadillo
                        && tag.get("Brain").is_some()
                    {
                        horizon_client::mobs::armadillo::delay_sensors(slot);
                    }
                    // Entity.load keeps the unsaved Allay.jukeboxPos and
                    // DATA_DANCING of the entity it loads into.
                    if slot.species() == horizon_client::mobs::Species::Allay {
                        slot.extra.flag = old.extra.flag;
                        if let (Some(st), Some(was)) =
                            (slot.extra.allay.as_mut(), old.extra.allay.as_ref())
                        {
                            st.jukebox = was.jukebox;
                        }
                    }
                    if keep_liked_player {
                        slot.extra.tame = old.extra.tame;
                        slot.extra.owner = old.extra.owner;
                        if let (Some(st), Some(was)) =
                            (slot.extra.allay.as_mut(), old.extra.allay.as_ref())
                        {
                            st.liked_player_ttl = was.liked_player_ttl;
                        }
                    }
                    // LivingEntity's damage cooldown and previous-hit amount
                    // are runtime state. Entity's separate immunity window is
                    // loaded from the saved `invulnerable_time` key above.
                    slot.invulnerable = old.invulnerable;
                    slot.last_hurt = old.last_hurt;
                    // Entity.isInPowderSnow isn't saved data either: a skeleton in
                    // powder snow stays afflicted through a merge.
                    slot.in_powder_snow = old.in_powder_snow;
                    // Entity.load updates saved data on the existing entity;
                    // lastTradedPlayer is transient and survives a live NoAI edit.
                    if slot.species() == horizon_client::mobs::Species::Villager {
                        horizon_client::mobs::villager::ext_mut(slot).last_traded_player =
                            horizon_client::mobs::villager::ext(&old)
                                .and_then(|ext| ext.last_traded_player);
                    }
                    if slot.species() == horizon_client::mobs::Species::Shulker {
                        horizon_client::mobs::shulker::keep_eased_peek(slot, &old);
                    }
                    slot.ai = old.ai;
                    // Mob.readAdditionalSaveData updates persistent home fields,
                    // while retaining the rest of the live AI/runtime state.
                    entity_nbt::read_mob_home(slot, &tag);
                    slot.extra.armor_attributes = old.extra.armor_attributes;
                    // LivingEntity.lastEquipmentItems is runtime state Entity.load
                    // keeps: the next tick swaps the archetype modifiers.
                    slot.extra.adopted_body = old.extra.adopted_body;
                    slot.age = old.age;
                    slot.previous = slot.position;
                    // Wolf.readAdditionalSaveData initializes persistent anger at
                    // the live level clock, just as load_mob does on admission.
                    if slot.species() == horizon_client::mobs::Species::Wolf {
                        horizon_client::mobs::adopt_anger_end(slot, self.world.game_time);
                    } else {
                        // `readPersistentAngerSaveData` set the end time as written.
                        slot.extra.anger_stamp = Some((slot.extra.anger, slot.age));
                    }
                }
                if unresolved {
                    self.close_opaque_merchant(id);
                }
            }
            Target::Other(id) => {
                let i = self
                    .others
                    .iter()
                    .position(|o| o.id == id)
                    .ok_or_else(stale)?;
                let slot = &self.others[i];
                let mut new = Self::other_from_nbt(&mut tag, id, &slot.kind).ok_or_else(stale)?;
                new.join = slot.join;
                let is_display = matches!(
                    slot.kind.as_str(),
                    "minecraft:block_display" | "minecraft:item_display" | "minecraft:text_display"
                );
                self.others.update(i, |slot| *slot = new);
                // `EntityDataAccessor.setData` keeps the entity's UUID.
                set_key(&mut tag, "UUID", Tag::IntArray(self.uuid_for(id).to_vec()));
                if is_display {
                    self.persist.force_meta(id, 8);
                }
            }
            Target::Item(id) => {
                let mut new = entity_nbt::item_entity_from_nbt(&tag, id, 0.0).ok_or_else(stale)?;
                self.clean_stack(&mut new.stack);
                if let Some(slot) = self.dropped.iter_mut().find(|e| e.id == id) {
                    new.join = slot.join;
                    new.bob_offset = slot.bob_offset;
                    new.random = slot.random.clone();
                    // The item keeps its place in its section; a `Pos` into another
                    // section files it there after the items already in it.
                    let at = new.position;
                    new.position = slot.position;
                    new.section_order = slot.section_order;
                    new.set_position(at);
                    horizon_client::join_seq::store_back(slot, new);
                }
            }
            Target::Fangs(id) => {
                let owner = self.loaded_fangs_owner(&tag);
                let at = entity_nbt::position(&tag).ok_or_else(stale)?;
                if let Some(i) = self.fangs.list.iter().position(|e| e.id == id) {
                    self.fangs.list.update(i, |f| {
                        f.pos = [at.x, at.y, at.z];
                        f.yaw = entity_nbt::rotation(&tag)[0];
                        f.warmup =
                            horizon_client::save::number(tag.get("Warmup")).unwrap_or(0) as i32;
                        f.owner = owner;
                    });
                }
            }
            Target::Stand(id) => {
                let mut new = entity_nbt::armor_stand_from_nbt(&tag, id).ok_or_else(stale)?;
                new.equipment
                    .iter_mut()
                    .flatten()
                    .for_each(|stack| self.clean_stack(stack));
                if let Some(slot) = self.armor_stands.iter_mut().find(|a| a.id == id) {
                    // Entity.load keeps the existing entity's firstTick state
                    // and its place in the level's join order.
                    new.first_tick = slot.first_tick;
                    new.join = slot.join;
                    new.vehicle = slot.vehicle;
                    horizon_client::join_seq::store_back(slot, new);
                }
            }
            Target::Frame(id) => {
                let mut new = entity_nbt::item_frame_from_nbt(&tag, id).ok_or_else(stale)?;
                if let Some(stack) = new.item.as_mut() {
                    self.clean_stack(stack);
                }
                if let Some(i) = self.item_frames.iter().position(|f| f.id == id) {
                    let old = &self.item_frames[i];
                    // Entity.load cannot change the runtime type; saveWithoutId
                    // deliberately omitted the decoder's type discriminator.
                    new.glow = old.glow;
                    new.join = old.join;
                    // ItemFrame.readAdditionalSaveData: ItemStack.matches includes
                    // count, item and components, before adopting the new stack.
                    // It compares the stack as read; setItem keeps one of it
                    // only after, as `new.item` already does.
                    let mut read = tag.get("Item").and_then(save::item_from_nbt);
                    if let Some(stack) = read.as_mut() {
                        self.clean_stack(stack);
                    }
                    if old.item.as_ref().is_some_and(|a| {
                        read.as_ref()
                            .is_none_or(|b| a.count != b.count || !a.same_item_same_components(b))
                    }) {
                        let old = old.clone();
                        self.remove_framed_map(&old);
                    }
                    let item = new.item.take();
                    new.set_item(item);
                    horizon_client::join_seq::store_back(&mut self.item_frames[i], new);
                }
            }
            Target::Boat(id) => {
                // AbstractBoat.readAdditionalSaveData over Entity.load: the
                // position, rotation, motion, ground and gravity flags, Fire and chest items.
                let (position, velocity, yaw) =
                    entity_nbt::boat_from_nbt(&tag).ok_or_else(stale)?;
                let prototypes = self.items().component_defaults.clone();
                let uuid = self.uuid_for(id);
                let i = self
                    .boats
                    .iter()
                    .position(|b| b.id == id)
                    .ok_or_else(stale)?;
                self.boats.update(i, |b| {
                    b.position = position;
                    b.previous = position;
                    b.velocity = velocity;
                    b.yaw = yaw;
                    b.previous_yaw = yaw;
                    b.pitch = entity_nbt::rotation(&tag)[1];
                    b.no_gravity = entity_nbt::flag(&tag, "NoGravity");
                    b.on_ground = entity_nbt::flag(&tag, "OnGround");
                    b.fire_ticks = crate::game::boats::saved_fire(&tag);
                    b.ticks_frozen = crate::game::boats::saved_ticks_frozen(&tag);
                    if b.chest {
                        b.items =
                            save::decode_items(tag.get("Items"), crate::game::boats::CHEST_SLOTS);
                        horizon_client::item_data::clean_stacks(
                            b.items.iter_mut().flatten(),
                            &prototypes,
                        );
                    }
                });
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Falling(id) => {
                // Use load_falling's existing converters, but mutate the resident
                // instance: loading/spawning would allocate a new id and join.
                let (state, position, velocity, age, fall_distance) =
                    entity_nbt::falling_block_from_nbt(&tag).ok_or_else(stale)?;
                let state = self.state_from_nbt(&state).ok_or_else(stale)?;
                let (no_gravity, drop_item) = entity_nbt::falling_block_flags(&tag);
                let damage = horizon_client::falling_block::Damage::from_nbt(
                    &tag,
                    self.res.facts().get(state).name.ends_with("anvil"),
                );
                let uuid = self.uuid_for(id);
                let index = self
                    .falling
                    .iter()
                    .position(|f| f.id == id)
                    .ok_or_else(stale)?;
                self.falling.update(index, |falling| {
                    falling.state = state;
                    falling.position = position;
                    falling.previous = position;
                    falling.velocity = velocity;
                    falling.rotation = entity_nbt::loaded_rotation(&tag);
                    falling.age = age;
                    falling.no_gravity = no_gravity;
                    falling.drop_item = drop_item;
                    falling.fall_distance = fall_distance;
                    falling.on_ground = entity_nbt::flag(&tag, "OnGround");
                    falling.damage = damage;
                    // Keep id/join, start_pos, portal state and stuck multiplier.
                    set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
                    set_key(
                        &mut tag,
                        "id",
                        Tag::String("minecraft:falling_block".into()),
                    );
                    falling.saved = Some(Box::new((uuid, tag.clone())));
                });
            }
            Target::Tnt(id) => {
                // Entity.load and PrimedTnt.readAdditionalSaveData mutate the
                // resident instance; load_tnt would allocate another id/join.
                let position = entity_nbt::position(&tag).ok_or_else(stale)?;
                let uuid = self.uuid_for(id);
                let block_state = tag
                    .get("block_state")
                    .and_then(|v| entity_nbt::state_from_nbt(self.pack.assets.registry, v));
                let tnt = self
                    .tnts
                    .iter_mut()
                    .find(|tnt| tnt.id == id)
                    .ok_or_else(stale)?;
                tnt.position = position;
                tnt.previous = position;
                tnt.velocity = entity_nbt::motion(&tag);
                tnt.rotation = entity_nbt::loaded_rotation_over(&tag, tnt.rotation);
                tnt.fuse = super::super::persist::tnt_fuse(&tag);
                tnt.on_ground = entity_nbt::flag(&tag, "OnGround");
                tnt.fall_distance =
                    horizon_client::save::float(tag.get("fall_distance")).unwrap_or(0.0);
                tnt.no_gravity = entity_nbt::flag(&tag, "NoGravity");
                tnt.power = entity_nbt::tnt_power(&tag);
                tnt.block_state = block_state;
                self.reload_portal_cooldown(id, &tag);
                // Runtime id/join, owner binding and guest attribution stay live.
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Orb(id) => {
                // Entity.load and ExperienceOrb.readAdditionalSaveData on the
                // resident orb: its runtime id, join and tick count stay.
                let new = entity_nbt::orbs_from_nbt(&tag)
                    .into_iter()
                    .next()
                    .ok_or_else(stale)?;
                let uuid = self.uuid_for(id);
                let orb = self
                    .orbs
                    .iter_mut()
                    .find(|o| o.id == id)
                    .ok_or_else(stale)?;
                orb.rotation = new.rotation;
                orb.set_position(new.position);
                orb.previous = new.previous;
                orb.velocity = new.velocity;
                orb.value = new.value;
                orb.age = new.age;
                orb.on_ground = new.on_ground;
                orb.count = new.count;
                orb.health = new.health;
                orb.no_gravity = new.no_gravity;
                orb.fall_distance = new.fall_distance;
                self.reload_portal_cooldown(id, &tag);
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Trident(id) => {
                let loaded = entity_nbt::trident_from_nbt(&tag).ok_or_else(stale)?;
                let uuid = self.uuid_for(id);
                let trident = self
                    .tridents
                    .iter_mut()
                    .find(|trident| trident.id == id)
                    .ok_or_else(stale)?;
                trident.load_nbt(loaded, &tag, self.pack.assets.registry);
                trident.read_loyalty(&world_stations!(self).enchantments, &mut self.world.random);
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Rocket(id) => {
                let player = self.saved_player_uuid();
                let loaded =
                    entity_nbt::firework_rocket_from_nbt(&tag, player).ok_or_else(stale)?;
                let uuid = self.uuid_for(id);
                self.rockets
                    .iter_mut()
                    .find(|r| r.id == id)
                    .ok_or_else(stale)?
                    .load_nbt(loaded);
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Cart(id) => {
                let uuid = self.uuid_for(id);
                let i = self
                    .carts
                    .iter()
                    .position(|c| c.id == id)
                    .ok_or_else(stale)?;
                let mut cart = self.carts[i].clone();
                cart.load(&tag).ok_or_else(stale)?;
                crate::game::minecarts::forget_unreadable_display(&mut cart, |t| {
                    self.state_from_nbt(t).is_some()
                });
                if !self.store_cart_back(i, cart) {
                    return Err(stale());
                }
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Painting(id) => {
                // Painting.readAdditionalSaveData over HangingEntity's: the
                // facing, the block it hangs on and a known variant
                // (`VariantUtils.readVariant(..).ifPresent`: an unknown or
                // unreadable one keeps the painting's).
                let uuid = self.uuid_for(id);
                let (pos, facing) =
                    entity_nbt::painting_placement_from_nbt(&tag).ok_or_else(stale)?;
                let known = entity_nbt::painting_from_nbt(&tag)
                    .and_then(|(_, _, v)| self.painting_variants.get(&v?).cloned());
                let p = self
                    .paintings
                    .iter_mut()
                    .find(|p| p.id == id)
                    .ok_or_else(stale)?;
                (p.pos, p.facing) = (pos, facing);
                if let Some(v) = known {
                    (p.variant, p.width, p.height) = (v.id, v.width, v.height);
                }
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            Target::Projectile(id) => {
                let uuid = self.uuid_for(id);
                let index = self
                    .creatures
                    .projectiles
                    .iter()
                    .position(|p| p.id == id)
                    .ok_or_else(stale)?;
                self.creatures.projectiles.update(index, |p| {
                    if let Some(pos) = entity_nbt::position(&tag) {
                        p.position = pos;
                        p.previous = pos;
                    }
                    p.velocity = entity_nbt::motion(&tag);
                    let [yaw, pitch] = entity_nbt::rotation(&tag);
                    p.yaw = yaw;
                    p.pitch = pitch;
                    p.no_gravity = entity_nbt::flag(&tag, "NoGravity");
                    p.on_ground = entity_nbt::flag(&tag, "OnGround");
                    // `SpectralArrow.readAdditionalSaveData`: a load reads the glow
                    // `Duration` again (200 when the compound has none), so a merge
                    // restarts the glow the arrow's next hit gives.
                    if let Some(a) = p.arrow.as_mut()
                        && a.is_spectral_type()
                    {
                        a.read_spectral_duration(&tag);
                    }
                });
                // Entity.load reads portalCooldown and leaves the portal
                // process as it is; the read path writes the live value back.
                if let Some(portal) = self.portals.entities.get_mut(&id) {
                    portal.cooldown = tag
                        .get("PortalCooldown")
                        .and_then(horizon_client::nbt_path::int_value)
                        .unwrap_or(0);
                } else {
                    self.restore_portal_cooldown(id, &tag);
                }
                set_key(&mut tag, "UUID", Tag::IntArray(uuid.to_vec()));
            }
            _ => return Err(stale()),
        }
        if let Target::Mob(id)
        | Target::Item(id)
        | Target::Stand(id)
        | Target::Frame(id)
        | Target::Painting(id)
        | Target::Boat(id)
        | Target::Cart(id)
        | Target::Tnt(id)
        | Target::Orb(id)
        | Target::Cushion(id)
        | Target::Trident(id)
        | Target::Rocket(id)
        | Target::Other(id)
        | Target::Fangs(id)
        | Target::Projectile(id) = t
        {
            // Entity.load: only the kinds whose data reads overlay the live
            // counter, so an unrelated merge writes back what it just read.
            if matches!(
                t,
                Target::Item(_) | Target::Stand(_) | Target::Boat(_) | Target::Cart(_)
            ) {
                self.restore_portal_cooldown(id, &tag);
            }
            self.persist.raw.insert(id, tag);
        }
        Ok(())
    }
    /// The block entity part of `BlockInput.place`: load the block entity
    /// from the argument's tag (read; `load_block_entity_nbt` reads SNBT); true when its saved data changed.
    pub(in crate::game) fn load_block_entity_tag(
        &mut self,
        pos: [i32; 3],
        mut tag: horizon_core::nbt::Tag,
    ) -> bool {
        use horizon_core::nbt::Tag;
        self.normalize_command_block_components(pos, &mut tag);
        if self.pot_data(pos).is_some() {
            return self.set_pot_data(pos, &tag).unwrap_or(false);
        }
        if let Some(changed) = self.load_comparator_output(pos, &tag) {
            let changed = changed.unwrap_or(false);
            if changed {
                self.world.modified.insert((pos[0] >> 4, pos[2] >> 4));
            }
            return changed;
        }
        let key = (pos[0], pos[1], pos[2]);
        let was_auto = self.command_block_auto(key);
        let Some(e) = self.world.block_entities.get(&key) else {
            return false;
        };
        let name = self.data_block_name(pos);
        let before = horizon_client::save::block_entity_encode::encode(key, e, &name);
        if let Tag::Compound(c) = &mut tag {
            for k in ["id", "x", "y", "z"] {
                if let Some(v) = before.get(k) {
                    c.insert(k.into(), v.clone());
                }
            }
        }
        let Some((_, mut new)) = self.decode_block_entity_at(key, &tag) else {
            return false;
        };
        let rolled = self.take_loot_table(key, &tag, &mut new);
        let after = horizon_client::save::block_entity_encode::encode(key, &new, &name);
        let metadata_changed = self.world.set_block_entity_metadata(key, &tag);
        let name_changed = self.load_block_name(key, &new, &tag);
        let cooldown_changed = if name == "minecraft:hopper" {
            let state = super::super::machines::HopperState::load(&tag);
            let changed = self.hoppers.get(&key).map_or(-1, |s| s.cooldown) != state.cooldown;
            self.hoppers.insert(key, state);
            changed
        } else {
            false
        };
        let structure_mode = match &new {
            BlockEntity::StructureBlock(b) => Some(b.mode.serialized_name()),
            _ => None,
        };
        if let Some(mode) = structure_mode {
            // `StructureBlockEntity.loadAdditional` calls `updateBlockState()`
            // unconditionally, even when the serialized entity tag is unchanged.
            // State-only sync does not flip `/setblock` into reporting a change.
            self.set_mode_property(key, "minecraft:structure_block", mode);
        }
        if after == before && !rolled && !metadata_changed && !name_changed && !cooldown_changed {
            return false;
        }
        self.world.block_entities.insert(key, new);
        self.update_spawner_display(key);
        self.command_block_loaded(key, was_auto);
        self.world.modified.insert((pos[0] >> 4, pos[2] >> 4));
        true
    }
    fn normalize_command_block_components(&self, pos: [i32; 3], tag: &mut Tag) {
        let key = (pos[0], pos[1], pos[2]);
        if tag.get("components").is_some()
            && !matches!(self.world.block_entities.get(&key), Some(BlockEntity::Mod(_)))
        {
            save::normalize_block_entity_components(tag, &self.ui.registries);
        }
    }
    pub(in crate::game) fn data_block_name(&self, p: [i32; 3]) -> String {
        let state = self.world.block(p[0], p[1], p[2]);
        self.pack
            .assets
            .registry
            .state(state)
            .map_or_else(|| "minecraft:air".into(), |s| s.name.to_string())
    }
    fn raw_mut(&mut self, t: Target) -> Option<&mut Tag> {
        match t {
            Target::Player => Some(self.level.player_extra.get_or_insert_with(empty)),
            Target::Guest(conn) => self
                .lan
                .as_mut()?
                .hub
                .guests
                .saved_data_mut(conn)
                .map(|saved| saved.get_or_insert_with(empty)),
            Target::Mob(id)
            | Target::Item(id)
            | Target::Stand(id)
            | Target::Frame(id)
            | Target::Painting(id)
            | Target::Boat(id)
            | Target::Cart(id)
            // `tags_of` reads a primed TNT's compound; without this arm
            // `/tag` wrote nothing and still reported success.
            | Target::Tnt(id)
            | Target::Cushion(id)
            | Target::Orb(id)
            | Target::Projectile(id)
            | Target::Crystal(id)
            | Target::Dragon(id)
            | Target::Other(id)
            | Target::Fangs(id)
            | Target::Cloud(id) => Some(self.persist.raw.entry(id).or_insert_with(empty)),
            // `tags_of` reads these two from the same map and a falling
            // block from its saved compound; without these arms `/tag`
            // wrote nothing and still reported success.
            Target::Rocket(id) | Target::Trident(id) => {
                Some(self.persist.raw.entry(id).or_insert_with(empty))
            }
            _ => None,
        }
    }
    /// Writes `t`'s `Tags`; false when its kind keeps no saved compound to
    /// write them to.
    pub(in crate::game) fn set_entity_tags(&mut self, t: Target, tags: &[String]) -> bool {
        if let Target::Falling(id) = t {
            let uuid = self.uuid_for(id);
            let Some(i) = self.falling.iter().position(|f| f.id == id) else {
                return false;
            };
            self.falling.update(i, |f| {
                let raw = &mut f.saved.get_or_insert_with(|| Box::new((uuid, empty()))).1;
                set_key(
                    raw,
                    "Tags",
                    Tag::List(
                        tags.iter()
                            .map(|s| Tag::String(s.as_str().into()))
                            .collect(),
                    ),
                );
            });
            return true;
        }
        if let Target::Spawner(id) = t {
            let Some(i) = self.ominous_spawners.iter().position(|s| s.id == id) else {
                return false;
            };
            self.ominous_spawners.update(i, |spawner| {
                let raw = &mut **spawner.raw.get_or_insert_with(|| Box::new(empty()));
                if tags.is_empty() {
                    if let Tag::Compound(map) = raw {
                        map.remove(&"Tags".into());
                    }
                } else {
                    set_key(
                        raw,
                        "Tags",
                        Tag::List(
                            tags.iter()
                                .map(|s| Tag::String(s.as_str().into()))
                                .collect(),
                        ),
                    );
                }
            });
            return true;
        }
        let Some(raw) = self.raw_mut(t) else {
            return false;
        };
        // `Entity.saveWithoutId` writes `Tags` only for a nonempty live set:
        // removing the last tag leaves no key.
        if tags.is_empty() {
            if let Tag::Compound(map) = raw {
                map.remove(&"Tags".into());
            }
            return true;
        }
        let list = tags
            .iter()
            .map(|s| Tag::String(s.as_str().into()))
            .collect();
        set_key(raw, "Tags", Tag::List(list));
        true
    }

    /// Load the comparator's live output and stored component map. The outer
    /// option identifies comparators and the inner one reports whether loading
    /// succeeded and changed the saved data.
    pub(in crate::game) fn load_comparator_output(
        &mut self,
        p: [i32; 3],
        tag: &Tag,
    ) -> Option<Option<bool>> {
        let mut input = self.comparator_data(p)?;
        let before = input.clone();
        for field in ["OutputSignal", "components"] {
            if let Some(value) = tag.get(field) {
                set_key(&mut input, field, value.clone());
            } else if let Tag::Compound(map) = &mut input {
                map.remove(&field.into());
            }
        }
        let Some(mut normalized) = horizon_client::block_entity_nbt::canonical(&input) else {
            return Some(None);
        };
        if let Some(Tag::Int(value)) = normalized.get("OutputSignal") {
            let pos = horizon_core::position::BlockPos::new(p[0], p[1], p[2]);
            self.block_ticks.comparator_outputs.insert(pos, *value);
        }
        if let Tag::Compound(map) = &mut normalized {
            map.remove(&"keepPacked".into());
        }
        let changed = normalized != before;
        if normalized.get("components") != before.get("components") {
            super::super::spill::put_saved_entity(&mut self.world, p, normalized);
        }
        Some(Some(changed))
    }

    /// `ComparatorBlockEntity.saveAdditional`: the circuit holds the live
    /// output, and the chunk's saved block entity holds its explicit components.
    pub(in crate::game) fn comparator_data(&self, p: [i32; 3]) -> Option<Tag> {
        if self.data_block_name(p) != "minecraft:comparator" {
            return None;
        }
        let pos = horizon_core::position::BlockPos::new(p[0], p[1], p[2]);
        let saved = self
            .world
            .chunks
            .get(&(p[0] >> 4, p[2] >> 4))
            .and_then(|chunk| chunk.saved.as_deref())
            .and_then(|saved| {
                saved.block_entities.iter().find(|t| {
                    [t.get("x"), t.get("y"), t.get("z")]
                        .map(|v| save::number(v).unwrap_or(0) as i32)
                        == p
                        && save::text(t.get("id")).as_deref() == Some("minecraft:comparator")
                })
            });
        let output = self
            .block_ticks
            .comparator_outputs
            .get(&pos)
            .copied()
            .or_else(|| {
                let tag = horizon_client::block_entity_nbt::canonical(saved?)?;
                horizon_client::nbt_path::int_value(tag.get("OutputSignal")?)
            })
            .unwrap_or(0);
        let components = saved
            .and_then(|tag| tag.get("components"))
            .filter(|tag| matches!(tag, Tag::Compound(_)))
            .cloned()
            .unwrap_or_else(empty);
        Some(Tag::compound([
            ("id", Tag::String("minecraft:comparator".into())),
            ("x", Tag::Int(p[0])),
            ("y", Tag::Int(p[1])),
            ("z", Tag::Int(p[2])),
            ("components", components),
            ("OutputSignal", Tag::Int(output)),
        ]))
    }

    // ---- accessors -----------------------------------------------------

    /// The `role`th provider of the command (`entity`, `block` or `storage`).
    pub(in crate::game) fn data_ref(&mut self, ctx: &Context, role: usize) -> R<DataRef> {
        let prefix = if role == 0 { "target" } else { "source" };
        self.data_ref_named(ctx, role, prefix)
    }
    /// `PistonMovingBlockEntity.saveAdditional`, with full command metadata.
    fn moving_piston_data(&self, p: [i32; 3]) -> Option<Tag> {
        let pos = horizon_core::position::BlockPos::new(p[0], p[1], p[2]);
        let (_, piston) = self
            .block_ticks
            .moving_pistons
            .iter()
            .find(|(at, _)| *at == pos)?;
        let mut tag = self.moving_piston_to_nbt(pos, piston);
        // BlockEntity.saveWithoutMetadata includes the component map.
        set_key(&mut tag, "components", empty());
        Some(tag)
    }
    pub(in crate::game) fn data_ref_named(
        &mut self,
        ctx: &Context,
        role: usize,
        prefix: &str,
    ) -> R<DataRef> {
        let kind = ctx
            .literals
            .iter()
            .filter(|l| matches!(l.as_str(), "entity" | "block" | "storage"))
            .nth(role)
            .cloned()
            .unwrap_or_default();
        match kind.as_str() {
            "entity" => {
                let Some(Arg::Entity(sel)) = ctx.get(prefix).cloned() else {
                    return Err(err("argument.entity.notfound.entity", &[]));
                };
                let found = self.select(&sel);
                found
                    .first()
                    .map(|t| DataRef::Entity(*t))
                    .ok_or_else(|| err("argument.entity.notfound.entity", &[]))
            }
            "block" => {
                let p = self.block_pos_arg(ctx, &format!("{prefix}Pos"))?;
                if !self.world.block_entities.contains_key(&(p[0], p[1], p[2]))
                    && self.comparator_data(p).is_none()
                    && self.pot_data(p).is_none()
                    && self.moving_piston_data(p).is_none()
                {
                    return Err(err("commands.data.block.invalid", &[]));
                }
                Ok(DataRef::Block(p))
            }
            _ => match ctx.get(prefix) {
                Some(Arg::Resource(id)) => Ok(DataRef::Storage(id.clone())),
                _ => Err(err("command.failed", &[])),
            },
        }
    }
    pub(in crate::game) fn data_of(&mut self, r: &DataRef) -> R<Tag> {
        match r {
            // EntityDataAccessor.getData: Entity.saveWithoutId.
            DataRef::Entity(t) => {
                let mut tag = self
                    .command_target_nbt(*t)
                    .ok_or_else(|| err("argument.entity.notfound.entity", &[]))?;
                if let Tag::Compound(c) = &mut tag {
                    c.remove(&"id".into());
                }
                Ok(tag)
            }
            DataRef::Block(p) => self
                .block_entity_nbt(*p)
                .ok_or_else(|| err("commands.data.block.invalid", &[])),
            DataRef::Storage(id) => Ok(self.score.storage.get(id)),
        }
    }
    /// `BlockEntity.saveWithFullMetadata` of the block entity at `p`: no
    /// chunk-only keepPacked, and the lock and custom name the model does
    /// not hold. `None` where there is no block entity.
    pub(in crate::game) fn block_entity_nbt(&self, p: [i32; 3]) -> Option<Tag> {
        // A live moving piston is the level's block entity there (#9617).
        if let Some(tag) = self.moving_piston_data(p) {
            return Some(tag);
        }
        if let Some(tag) = self.comparator_data(p).or_else(|| self.pot_data(p)) {
            return Some(tag);
        }
        let key = (p[0], p[1], p[2]);
        let name = self.data_block_name(p);
        let e = self.world.block_entities.get(&key)?;
        let mut tag = save::block_entity_data(key, e, &name, self.world.block_lock(key));
        save::write_stored_block_entity_components(
            &mut tag,
            e,
            self.world.block_entity_source(key),
        );
        if name == "minecraft:hopper" {
            set_key(
                &mut tag,
                "TransferCooldown",
                Tag::Int(self.hopper_cooldown(key)),
            );
        }
        if let (Some(custom), Tag::Compound(map)) = (self.world.block_names.get(&key), &mut tag) {
            map.entry("CustomName".into())
                .or_insert_with(|| custom.clone());
        }
        Self::write_pending_loot(&self.world, key, &mut tag);
        Some(tag)
    }
    pub(in crate::game) fn set_data_of(&mut self, r: &DataRef, mut tag: Tag) -> R<()> {
        match r {
            DataRef::Entity(t) => self.apply_entity_nbt(*t, tag),
            DataRef::Block(p) => {
                self.normalize_command_block_components(*p, &mut tag);
                // This view is read-only: never decode a live piston into a
                // second, detached entry in world.block_entities.
                if self.moving_piston_data(*p).is_some() {
                    return Err(err("commands.data.block.invalid", &[]));
                }
                if self.set_pot_data(*p, &tag).is_some() {
                    return Ok(());
                }
                let key = (p[0], p[1], p[2]);
                if let Some(changed) = self.load_comparator_output(*p, &tag) {
                    changed.ok_or_else(|| err("commands.data.block.invalid", &[]))?;
                    self.mark_block_entity_updated(key);
                    return Ok(());
                }
                if let Some((_, mut new)) = self.decode_block_entity_at(key, &tag) {
                    let was_auto = self.command_block_auto(key);
                    if self.data_block_name(*p) == "minecraft:hopper" {
                        self.hoppers
                            .insert(key, super::super::machines::HopperState::load(&tag));
                    }
                    self.take_loot_table(key, &tag, &mut new);
                    self.load_block_name(key, &new, &tag);
                    let structure_mode = match &new {
                        BlockEntity::StructureBlock(b) => Some(b.mode.serialized_name()),
                        _ => None,
                    };
                    if let (Some(BlockEntity::Mod(current)), BlockEntity::Mod(loaded)) =
                        (self.world.block_entities.get_mut(&key), &mut new)
                        && current.id() == loaded.id()
                    {
                        // BlockDataAccessor.setData loads the existing entity.
                        // Replace its saved fields, preserving runtime data and
                        // identity; DerefMut still invalidates content caches.
                        current.nbt = std::mem::take(&mut loaded.nbt);
                        current.items = std::mem::take(&mut loaded.items);
                    } else {
                        self.world.block_entities.insert(key, new);
                    }
                    if let Some(mode) = structure_mode {
                        // `StructureBlockEntity.loadAdditional` calls `updateBlockState()`.
                        self.set_mode_property(key, "minecraft:structure_block", mode);
                    }
                    self.world.set_block_entity_metadata(key, &tag);
                    self.update_spawner_display(key);
                    self.command_block_loaded(key, was_auto);
                    // BlockDataAccessor.setData: setChanged and sendBlockUpdated(3),
                    // even when the block state itself stays the same.
                    self.mark_block_entity_updated(key);
                    let state = self.world.block(p[0], p[1], p[2]);
                    // Redraw what shows the block entity (signs, banners).
                    let _ = self.world.set(p[0], p[1], p[2], state);
                }
                Ok(())
            }
            DataRef::Storage(id) => {
                self.score.storage.set(id, tag);
                Ok(())
            }
        }
    }
    /// `BlockEntity.loadWithComponents` for the block entity at `key` from its full saved
    /// `tag` (id and position included): false when the tag doesn't decode.
    pub(in crate::game) fn load_block_entity_data(
        &mut self,
        key: (i32, i32, i32),
        tag: &Tag,
    ) -> bool {
        let mut normalized;
        let tag = if tag.get("components").is_some() {
            normalized = tag.clone();
            self.normalize_command_block_components([key.0, key.1, key.2], &mut normalized);
            &normalized
        } else {
            tag
        };
        let state = self.world.block(key.0, key.1, key.2);
        let name = &self.res.facts().get(state).name;
        let Some((_, mut new)) = save::decode_block_entity_for_block(tag, name) else {
            return false;
        };
        new.clean_stacks(&self.items().component_defaults);
        self.take_loot_table(key, tag, &mut new);
        self.load_block_name(key, &new, tag);
        self.world.block_entities.insert(key, new);
        self.world.set_block_entity_metadata(key, tag);
        self.update_spawner_display(key);
        true
    }
    /// What `BlockDataAccessor.setData` tells the world after a load: `setChanged` and
    /// `sendBlockUpdated(3)`, even when the block state stays the same.
    pub(in crate::game) fn block_entity_updated(&mut self, key: (i32, i32, i32)) {
        use horizon_client::block_entity_types::{WATER_CAULDRON, type_for};
        if type_for(WATER_CAULDRON).is_some()
            && self.res.facts().get(self.world.block(key.0, key.1, key.2)).name.as_ref()
                == WATER_CAULDRON
        {
            self.after_commit(super::super::transactions::After::CauldronData(key));
            return;
        }
        self.mark_block_entity_updated(key);
        let state = self.world.block(key.0, key.1, key.2);
        // Redraw what shows the block entity (signs, banners).
        let _ = self.world.set(key.0, key.1, key.2, state);
    }
    fn data_name(&self, r: &DataRef) -> Text {
        match r {
            DataRef::Entity(t) => self.target_name(*t),
            DataRef::Block(p) => Text::literal(format!("{}, {}, {}", p[0], p[1], p[2])),
            DataRef::Storage(id) => Text::literal(id.clone()),
        }
    }
    pub(super) fn modified_text(&self, r: &DataRef) -> Text {
        match r {
            DataRef::Entity(_) => {
                Text::translate("commands.data.entity.modified", &[self.data_name(r)])
            }
            DataRef::Block(p) => Text::translate(
                "commands.data.block.modified",
                &[
                    Text::literal(p[0].to_string()),
                    Text::literal(p[1].to_string()),
                    Text::literal(p[2].to_string()),
                ],
            ),
            DataRef::Storage(id) => Text::translate(
                "commands.data.storage.modified",
                &[Text::literal(id.clone())],
            ),
        }
    }
    pub(super) fn query_text(&self, r: &DataRef, data: &Tag, path: Option<&NbtPath>) -> Text {
        // Only a block's writer supplies this provenance: the live piston's
        // fields, or any other block entity's saveWithFullMetadata. The same
        // compound in storage or an entity keeps default order.
        let root = path.is_none_or(|p| p.is_field_path(&[]));
        let piston = if let DataRef::Block(p) = r
            && self.moving_piston_data(*p).is_some()
        {
            match path {
                _ if root => Some(snbt::PistonPart::Entity),
                Some(p) if p.is_field_path(&["blockState"]) => Some(snbt::PistonPart::State),
                Some(p) if p.is_field_path(&["blockState", "properties"]) => {
                    Some(snbt::PistonPart::Properties)
                }
                _ => None,
            }
        } else if matches!(r, DataRef::Block(_)) && root {
            Some(snbt::PistonPart::BlockEntity)
        } else {
            None
        };
        let pretty = piston.map_or_else(|| snbt::pretty(data), |p| snbt::pretty_piston(data, p));
        match r {
            DataRef::Entity(_) => {
                Text::translate("commands.data.entity.query", &[self.data_name(r), pretty])
            }
            DataRef::Block(p) => Text::translate(
                "commands.data.block.query",
                &[
                    Text::literal(p[0].to_string()),
                    Text::literal(p[1].to_string()),
                    Text::literal(p[2].to_string()),
                    pretty,
                ],
            ),
            DataRef::Storage(id) => Text::translate(
                "commands.data.storage.query",
                &[Text::literal(id.clone()), pretty],
            ),
        }
    }
    pub(super) fn get_text(&self, r: &DataRef, path: &NbtPath, scale: f64, value: i32) -> Text {
        let p = Text::literal(path.as_str());
        let (s, v) = (
            data_cmd::scale_text(scale),
            Text::literal(value.to_string()),
        );
        match r {
            DataRef::Entity(_) => {
                Text::translate("commands.data.entity.get", &[p, self.data_name(r), s, v])
            }
            DataRef::Block(b) => Text::translate(
                "commands.data.block.get",
                &[
                    p,
                    Text::literal(b[0].to_string()),
                    Text::literal(b[1].to_string()),
                    Text::literal(b[2].to_string()),
                    s,
                    v,
                ],
            ),
            DataRef::Storage(id) => Text::translate(
                "commands.data.storage.get",
                &[p, Text::literal(id.clone()), s, v],
            ),
        }
    }

    // ---- /data -----------------------------------------------------------

    pub(super) fn path_arg(&self, ctx: &Context, name: &str) -> R<NbtPath> {
        let Some(Arg::Str(text)) = ctx.get(name) else {
            return Err(err("command.failed", &[]));
        };
        NbtPath::parse(text).map_err(path_error)
    }
    pub(super) fn cmd_data(&mut self, id: &str, ctx: &Context) -> R<i32> {
        let target = self.data_ref(ctx, 0)?;
        // An entity in another level is read and written in the level that
        // holds it.
        if let DataRef::Entity(t) = &target {
            let t = *t;
            let target = target.clone();
            return match self.in_read_target_level(t, |g| g.cmd_data_in(id, ctx, target)) {
                Some(r) => r,
                None => Err(err("argument.entity.notfound.entity", &[])),
            };
        }
        self.cmd_data_in(id, ctx, target)
    }
    /// `DataCommands.mergeData`: literal values keep the modern argument
    /// parser's decoded Tag contract through execution.
    fn cmd_data_in(&mut self, id: &str, ctx: &Context, target: DataRef) -> R<i32> {
        horizon_gameplay::commands::data::data_in(&mut DataTarget { game: self, target }, id, ctx)
    }
    /// A message sent without the feedback gamerule check (`sendSuccess(.., false)`).
    pub(super) fn system_feedback(&mut self, message: Text) {
        self.feedback(message);
    }
    /// `DataCommands.manipulateData`: literal sources use the same SNBT
    /// decode contract as command admission; stored sources are unchanged.
    pub(super) fn cmd_data_modify(&mut self, ctx: &Context, target: DataRef) -> R<i32> {
        horizon_gameplay::commands::data::data_modify(&mut DataTarget { game: self, target }, ctx)
    }

    // ---- /tag ------------------------------------------------------------

    pub(super) fn cmd_tag(&mut self, id: &str, ctx: &Context) -> R<i32> {
        let mut host = TagTargets {
            game: self,
            targets: Vec::new(),
        };
        horizon_gameplay::commands::tag::tag(&mut host, id, ctx)
    }

    // ---- /summon ---------------------------------------------------------

    /// Spawn an entity from its compound (`EntityType.loadEntityRecursive`);
    /// returns what was created.
    pub(in crate::game) fn spawn_entity_from_nbt(&mut self, tag: Tag) -> Option<Target> {
        let key = {
            let p = entity_nbt::position(&tag)?;
            ((p.x.floor() as i32) >> 4, (p.z.floor() as i32) >> 4)
        };
        // Only this stack spawns now: the entities of chunks that finished
        // loading wait for the level's entity tick, as in vanilla
        // (PersistentEntitySectionManager.processPendingLoads), and must not
        // take the ids counted as this stack's.
        let mut waiting = std::mem::take(&mut self.world.loaded_entities);
        let before = self.next_entity;
        let mut tag = tag;
        crate::game::persist::mark_fresh(&mut tag);
        self.world.queue_entity_nbt(key, vec![tag]);
        self.spawn_loaded_entities();
        waiting.append(&mut self.world.loaded_entities);
        self.world.loaded_entities = waiting;
        if self.next_entity == before {
            return None;
        }
        // The root of the stack is the first entity spawned.
        let id = before + 1;
        if self
            .resident_entities
            .general
            .rows
            .iter()
            .any(|row| row.id == id)
        {
            Some(Target::General(id))
        } else if self.mobs.iter().any(|m| m.id == id) {
            Some(Target::Mob(id))
        } else if self.dropped.iter().any(|e| e.id == id) {
            Some(Target::Item(id))
        } else if self.armor_stands.iter().any(|a| a.id == id) {
            Some(Target::Stand(id))
        } else if self.item_frames.iter().any(|f| f.id == id) {
            Some(Target::Frame(id))
        } else if self.paintings.iter().any(|p| p.id == id) {
            Some(Target::Painting(id))
        } else if self.boats.iter().any(|b| b.id == id) {
            Some(Target::Boat(id))
        } else if self.carts.iter().any(|c| c.id == id) {
            Some(Target::Cart(id))
        } else if self.others.iter().any(|o| o.id == id) {
            Some(Target::Other(id))
        } else if self.tnts.iter().any(|t| t.id == id) {
            Some(Target::Tnt(id))
        } else if self.crystals.iter().any(|c| c.id == id) {
            Some(Target::Crystal(id))
        } else if self.cushions.iter().any(|c| c.id == id) {
            Some(Target::Cushion(id))
        } else if self.falling.iter().any(|f| f.id == id) {
            Some(Target::Falling(id))
        } else if self.rockets.iter().any(|r| r.id == id) {
            Some(Target::Rocket(id))
        } else if self.tridents.iter().any(|t| t.id == id) {
            Some(Target::Trident(id))
        } else if self.ominous_spawners.iter().any(|s| s.id == id) {
            Some(Target::Spawner(id))
        } else if self.creatures.projectiles.iter().any(|p| p.id == id) {
            Some(Target::Projectile(id))
        } else {
            None
        }
    }
    /// The `summon <entity> <pos> <nbt>` form.
    pub(in crate::game) fn summon_with_nbt(
        &mut self,
        kind: &str,
        pos: [f64; 3],
        nbt: &str,
    ) -> R<Option<Target>> {
        let (mut tag, _) = parse_snbt(nbt).map_err(|e| err("argument.nbt.invalid", &[&e]))?;
        if !matches!(tag, Tag::Compound(_)) {
            return Err(err("argument.nbt.expected.compound", &[]));
        }
        // SummonCommand.createEntity with an NBT argument passes
        // `finalize = false`: the mob is what its compound says, and the
        // `horizon:finalize` marker worldgen leaves on a structure mob is not
        // the player's to set.
        strip_finalize_tree(&mut tag);
        set_key(&mut tag, "id", Tag::String(kind.into()));
        // Turtle.readAdditionalSaveData chooses its home before SummonCommand's snapTo.
        // Preserve that load-stage default while the shared loader receives the final Pos.
        if kind == "minecraft:turtle"
            && !matches!(tag.get("home_pos"), Some(Tag::IntArray(home)) if home.len() == 3)
        {
            let home = entity_nbt::position(&tag).map_or([0; 3], |p| {
                [p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32]
            });
            set_key(&mut tag, "home_pos", Tag::IntArray(home.to_vec()));
        }
        place_summoned(&mut tag, pos);
        // ServerLevel.tryAddFreshEntityWithPassengers: a UUID of the tree that
        // an entity in the level holds refuses the whole tree, before any of
        // it joins (players are not looked at here).
        if self.summon_tree_uuids(&tag).into_iter().any(|u| {
            self.target_with_uuid(u)
                .is_some_and(|t| t != Target::Player)
        }) {
            return Err(err("commands.summon.failed.uuid", &[]));
        }
        let from = self.mobs.len();
        let canceled = self.persist.joins_canceled;
        let target = self.spawn_entity_from_nbt(tag);
        self.native_mobs_joined(from, false);
        // A mod kept the entity out: tryAddFreshEntityWithPassengers is false.
        if self.persist.joins_canceled != canceled
            && target.is_none_or(|t| self.target_position(t).is_none())
        {
            return Err(err("commands.summon.failed.uuid", &[]));
        }
        Ok(target)
    }
}

/// `horizon:finalize` off `tag` and off the riders under its `Passengers`:
/// only worldgen leaves it, for a structure mob the game finishes when its
/// chunk loads (`Game::load_mob`), never for a player to ask for. Taken off the
/// compounds a player's NBT arrives in: `/summon`'s argument, `/data`'s and the
/// `minecraft:entity_data` component's (`Game::apply_entity_nbt`), and
/// `native_summon`, which takes `/summon`'s argument.
pub(in crate::game) fn strip_finalize_tree(tag: &mut Tag) {
    let Tag::Compound(c) = tag else { return };
    c.remove(&"horizon:finalize".into());
    if let Some(Tag::List(passengers)) = c.get_mut(&"Passengers".into()) {
        for passenger in passengers {
            strip_finalize_tree(passenger);
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    

}






#[cfg(test)]
mod saved_tag_tests;









