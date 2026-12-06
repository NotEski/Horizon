//! An entity's saved data, tags and name for native server mods, through an
//! `EntityRef` (docs/modding/src/how-to/native-mods.md, "Entity and level handles", #7387): what
//! `/data` and `/tag` read and change, its custom name, its type's category
//! and whether it is in its level. They return `None` (or `false`) for a
//! stale handle or on a client, which the server sends no saved data or tags;
//! only the name reads there.
use super::{Game, commands::Target};
use horizon_client::{entity_nbt::flag, scoreboard::json_to_tag, text::Text};
use horizon_core::nbt::{Compound, Tag};
use mod_api::{EntityRef, MobCategory};

/// The most tags an entity holds (`Entity.addTag`).
const MAX_TAGS: usize = 1024;

impl Game<'_> {
    /// The entity's data as `/data get entity` shows it
    /// (`Entity.saveWithoutId`): its compound without `id`. An entity with no
    /// UUID yet gets the one it will be saved with. API 386.
    pub(super) fn entity_nbt(&mut self, entity: EntityRef) -> Option<Compound> {
        if self.remote.is_some() {
            return None;
        }
        let t = self.native_entity_target(entity)?;
        match self.command_target_nbt(t)? {
            Tag::Compound(mut c) => {
                c.remove(&"id".into());
                Some(c)
            }
            _ => None,
        }
    }
    /// Merges `nbt` into the entity's data and loads the entity from it, as
    /// `/data merge entity` does (`EntityDataAccessor.setData`): true when it
    /// changed. False for a player (vanilla refuses them too), a kind Horizon
    /// can't reload yet (only mobs, dropped items, armor stands and item
    /// frames), data nested too deep, or data that changes nothing. API
    /// 386.
    pub(super) fn entity_merge_nbt(&mut self, entity: EntityRef, nbt: Compound) -> bool {
        if self.remote.is_some() {
            return false;
        }
        let Some(t) = self.native_entity_target(entity) else {
            return false;
        };
        let Some(old) = self.entity_nbt(entity).map(Tag::Compound) else {
            return false;
        };
        let nbt = Tag::Compound(nbt);
        if horizon_client::nbt_path::too_deep(&nbt, 0) {
            return false;
        }
        let merged = horizon_client::data_cmd::merged(&old, &nbt);
        merged != old && self.apply_entity_nbt(t, merged).is_ok()
    }
    /// Keeps the entity out of the level's saves (`saved` false) or puts it
    /// back in (true, what every entity starts as): the autosave and the save
    /// of its chunk's unload write the level without it, so it is gone at the
    /// next start. For an entity a mod owns and removes itself (a display that
    /// follows another entity, a floating number): call it right after
    /// `summon`, so a crash or an unload before the mod's own cleanup leaves
    /// nothing behind. Whatever rides it is saved under it, so goes unsaved
    /// with it; an entity that rides another is saved with its vehicle, so
    /// keep the vehicle out. False for a player, a stale handle and on a
    /// client.
    pub(super) fn entity_set_saved(&mut self, entity: EntityRef, saved: bool) -> bool {
        if !self.is_logical_server() {
            return false;
        }
        let Some(t) = self.native_entity_target(entity) else {
            return false;
        };
        if matches!(t, Target::Player | Target::Guest(_)) {
            return false;
        }
        let Some(id) = super::native_entities::target_id(t) else {
            return false;
        };
        if saved {
            self.persist.unsaved.remove(&id);
        } else {
            // The save finds the entity by the UUID it writes: fix one.
            self.uuid_for(id);
            self.persist.unsaved.insert(id);
        }
        true
    }
    /// The entity's tags (`Entity.getTags`), as `/tag <entity> list` shows
    /// them. API 386.
    pub(super) fn entity_tags(&self, entity: EntityRef) -> Option<Vec<String>> {
        if self.remote.is_some() {
            return None;
        }
        Some(self.tags_of(self.native_entity_target(entity)?))
    }
    /// Adds tag `tag` (`Entity.addTag`): false when it has it already, holds
    /// 1024, its kind can't store tags yet, or the handle is stale. API 386.
    pub(super) fn entity_add_tag(&mut self, entity: EntityRef, tag: &str) -> bool {
        if self.remote.is_some() {
            return false;
        }
        let Some(t) = self.native_entity_target(entity) else {
            return false;
        };
        let mut tags = self.tags_of(t);
        if tags.len() >= MAX_TAGS || tags.iter().any(|x| x == tag) {
            return false;
        }
        tags.push(tag.to_owned());
        // False, not a silent no-op, for a kind with no saved compound to
        // write tags to (a natural leash knot).
        self.set_entity_tags(t, &tags)
    }
    /// Removes tag `tag` (`Entity.removeTag`): false when it didn't have it.
    /// API 386.
    pub(super) fn entity_remove_tag(&mut self, entity: EntityRef, tag: &str) -> bool {
        if self.remote.is_some() {
            return false;
        }
        let Some(t) = self.native_entity_target(entity) else {
            return false;
        };
        let mut tags = self.tags_of(t);
        let before = tags.len();
        tags.retain(|x| x != tag);
        tags.len() != before && self.set_entity_tags(t, &tags)
    }
    /// The entity's name as plain text (`Entity.getName`): its custom name,
    /// a player's name, else its type's name. On a client (API
    /// @API:client_entity_refs@), from the custom name the server synced
    /// (`Entity.DATA_CUSTOM_NAME`) and a player's profile name. API
    /// 386.
    pub(super) fn entity_name(&self, entity: EntityRef) -> Option<String> {
        let t = self.native_entity_read_target(entity)?;
        if let Some(r) = &self.remote {
            let id = i32::try_from(entity.id()).ok()?;
            if let Some((_, Some(name))) = r.level_player(id) {
                return Some(name.to_owned());
            }
            if let Target::Stand(id) = t
                && let Some(name) = self
                    .armor_stands
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.custom_name.as_ref())
            {
                return Some(name.plain());
            }
        }
        Some(self.target_name(t).plain())
    }
    /// Names the entity (`Entity.setCustomName`), or takes its name away
    /// with `None`: its name, its saved `CustomName` and, for a mob or an
    /// armor stand, what the players tracking it are sent. False for a
    /// player, a kind whose name Horizon keeps nowhere yet (projectiles, the
    /// dragon and crystals, primed TNT, falling blocks, experience orbs,
    /// ominous item spawners), a stale handle or on a client.
    pub(super) fn entity_set_custom_name(&mut self, entity: EntityRef, name: Option<Text>) -> bool {
        let Some(id) = self.name_holder(entity) else {
            return false;
        };
        let saved = name.as_ref().map(|n| json_to_tag(&n.component()));
        if let Some(m) = self.mobs.iter_mut().find(|m| m.id == id) {
            m.custom_name = name.as_ref().map(Text::plain);
            m.custom_name_text = name;
        } else if let Some(a) = self.armor_stands.iter_mut().find(|a| a.id == id) {
            a.custom_name = name;
        } else if let Some(f) = self.item_frames.iter_mut().find(|f| f.id == id) {
            f.custom_name = saved.clone();
        }
        self.put_saved(id, "CustomName", saved);
        true
    }
    /// Whether the entity's name shows over it at any distance
    /// (`Entity.isCustomNameVisible`); false for the kinds that keep no name.
    pub(super) fn entity_custom_name_visible(&self, entity: EntityRef) -> Option<bool> {
        let t = self.native_entity_target(entity)?;
        let Some(id) = named_id(t) else {
            return Some(false);
        };
        Some(match t {
            Target::Mob(_) => self.mobs.iter().any(|m| m.id == id && m.name_visible),
            Target::Stand(_) => self
                .armor_stands
                .iter()
                .any(|a| a.id == id && a.name_visible),
            _ => self
                .persist_raw(id)
                .is_some_and(|r| flag(r, "CustomNameVisible")),
        })
    }
    /// Shows the entity's name at any distance, or only when looked at
    /// (`Entity.setCustomNameVisible`): saved, and sent to the players
    /// tracking a mob or an armor stand. False where `set_custom_name` is.
    pub(super) fn entity_set_custom_name_visible(
        &mut self,
        entity: EntityRef,
        visible: bool,
    ) -> bool {
        let Some(id) = self.name_holder(entity) else {
            return false;
        };
        if let Some(m) = self.mobs.iter_mut().find(|m| m.id == id) {
            m.name_visible = visible;
        } else if let Some(a) = self.armor_stands.iter_mut().find(|a| a.id == id) {
            a.name_visible = visible;
        }
        // `Entity.saveWithoutId` writes the flag only when set.
        let flag = visible.then_some(Tag::Byte(1));
        self.put_saved(id, "CustomNameVisible", flag);
        true
    }
    /// The category of the entity's type (`EntityType.getCategory`): a mob's
    /// from its type, `Monster` for the dragon, `Misc` for every other kind.
    pub(super) fn entity_classification(&self, entity: EntityRef) -> Option<MobCategory> {
        Some(match self.native_entity_target(entity)? {
            Target::Mob(id) => match self.mobs.iter().find(|m| m.id == id)?.category() {
                "monster" => MobCategory::Monster,
                "creature" => MobCategory::Creature,
                "ambient" => MobCategory::Ambient,
                "axolotls" => MobCategory::Axolotls,
                "underground_water_creature" => MobCategory::UndergroundWaterCreature,
                "water_creature" => MobCategory::WaterCreature,
                "water_ambient" => MobCategory::WaterAmbient,
                _ => MobCategory::Misc,
            },
            Target::Dragon(_) => MobCategory::Monster,
            _ => MobCategory::Misc,
        })
    }
    /// Whether the entity is in its level: from when `entity_join_level` let
    /// it in (false while that hook runs for it and before) until it
    /// leaves or a mod removes it. Players, and the kinds that hook doesn't
    /// tell (displays, markers, interactions, evoker fangs, area effect
    /// clouds, ominous item spawners), are in it while the handle names them.
    /// False for a stale handle or on a client.
    pub(super) fn entity_added_to_level(&self, entity: EntityRef) -> bool {
        match self.native_entity_target(entity) {
            None => false,
            Some(
                Target::Player
                | Target::Guest(_)
                | Target::Other(_)
                | Target::Fangs(_)
                | Target::Cloud(_)
                | Target::Spawner(_),
            ) => true,
            Some(_) => self
                .persist
                .live
                .binary_search_by_key(&entity.id(), |l| l.0)
                .is_ok(),
        }
    }
    /// The id of the entity a custom-name write changes, or None for a kind
    /// that keeps no name, a stale handle or on a client.
    fn name_holder(&self, entity: EntityRef) -> Option<u32> {
        if self.remote.is_some() {
            return None;
        }
        named_id(self.native_entity_target(entity)?)
    }
    /// Sets (or with `None` removes) `key` in entity `id`'s saved compound.
    fn put_saved(&mut self, id: u32, key: &str, value: Option<Tag>) {
        match value {
            Some(v) => {
                let raw = (self.persist.raw)
                    .entry(id)
                    .or_insert_with(|| Tag::Compound(Compound::new()));
                if let Tag::Compound(c) = raw {
                    c.insert(key.into(), v);
                }
            }
            None => {
                if let Some(Tag::Compound(c)) = self.persist.raw.get_mut(&id) {
                    c.remove(&key.into());
                }
            }
        }
    }
}

/// The id of an entity whose custom name the game keeps and saves
/// (`target_name` reads it): the struct's own for mobs, armor stands and
/// item frames, the saved compound's for the rest.
fn named_id(t: Target) -> Option<u32> {
    match t {
        Target::Mob(id)
        | Target::Stand(id)
        | Target::Frame(id)
        | Target::Item(id)
        | Target::Painting(id)
        | Target::Boat(id)
        | Target::Cart(id)
        | Target::Other(id)
        | Target::Fangs(id)
        | Target::Cloud(id) => Some(id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    

}
