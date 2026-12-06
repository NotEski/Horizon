//! State flags of a living entity for native server mods, through a
//! `LivingRef` (docs/modding/src/how-to/native-mods.md, "Entity and level
//! handles"): the glide (`LivingEntity.isFallFlying` and `stopFallFlying`),
//! the sleep of a player or a villager (`isSleeping`, `getSleepingPos`,
//! `startSleeping`, `stopSleeping`, `setSleepingPos` and `clearSleepingPos`),
//! the jump of the player in place (`isJumping`, `setJumping`), climbing
//! (`LivingEntity.onClimbable`), the baby age (`LivingEntity.isBaby` and
//! `Mob.setBaby`) and the mob flags `Mob.isNoAi`/`setNoAi`,
//! `isPersistenceRequired`/`setPersistenceRequired` and
//! `requiresCustomPersistence`. Reads return `None` and writes `false` for a
//! stale handle, and for a kind Horizon keeps no such state for (each doc
//! says which).
use super::{Game, commands::Target};
use horizon_client::mobs::villager;
use horizon_core::geometry::Vec3;
use horizon_core::position::BlockPos;
use horizon_world::climbing::{self, ClimbingWorld};
use horizon_world::registry::BlockStateId;
use mod_api::LivingRef;

impl Game<'_> {
    /// Run a player sleep write in the authoritative body. An acting player's
    /// hub record is displaced until its turn ends; only inactive guests enter
    /// another turn, in the level already in place. Fake players never sleep.
    pub(super) fn native_player_sleep_write(
        &mut self,
        target: Target,
        write: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        match target {
            Target::Player => !self.lan_acting_fake && write(self),
            Target::Guest(conn) => {
                let Some(gi) = self.guest_index(conn) else {
                    return false;
                };
                // The entity resolver includes players in other levels, but a
                // body swap does not swap the world a bed write would touch.
                if self.lan.as_ref().unwrap().hub.guests[gi].dimension != self.dim.id() {
                    return false;
                }
                self.as_guest_at(gi, conn, |game| !game.lan_acting_fake && write(game))
                    .unwrap_or(false)
            }
            _ => false,
        }
    }

    /// The ticks the entity has glided (`LivingEntity.getFallFlyingTicks`),
    /// counted from 0 again the tick after the glide ends. Players (including
    /// inactive guests) and mobs read their own stored body counter. None
    /// for an armor stand or the dragon.
    pub(super) fn living_gliding_ticks(&self, living: LivingRef) -> Option<i32> {
        match self.native_living_read_target(living)? {
            Target::Player => Some(self.player.as_ref()?.fall_fly_ticks),
            Target::Guest(conn) => Some(
                self.command_guest(conn)?
                    .motion
                    .as_ref()
                    .map_or(0, |m| m.fall_fly_ticks),
            ),
            Target::Mob(id) => Some(
                self.mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)?
                    .extra
                    .fall_fly_ticks,
            ),
            _ => None,
        }
    }
    /// Whether the entity glides on elytra (`LivingEntity.isFallFlying`;
    /// Paper's `LivingEntity#isGliding`). The player in place and the guests
    /// answer from their fall-flying flag, a mob from its own. None for an
    /// armor stand or the dragon: the game keeps no glide for them.
    pub(super) fn living_is_gliding(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            Target::Player => Some(self.player.as_ref()?.fall_flying),
            Target::Guest(conn) => Some(self.command_guest(conn)?.fall_flying),
            Target::Mob(id) => Some(
                self.mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)?
                    .extra
                    .fall_flying,
            ),
            _ => None,
        }
    }
    /// `LivingEntity.stopFallFlying`: clears the glide flag, so the glide's
    /// wear and sound stop and the next fall is a fall. The players around
    /// learn it with the entity's next flag sync, as they do when a glide
    /// ends on its own. True for a player, a guest or a mob; false for an
    /// armor stand or the dragon.
    pub(super) fn living_stop_gliding(&mut self, living: LivingRef) -> bool {
        match self.native_living_target(living) {
            Some(Target::Player) => {
                let Some(p) = self.player.as_mut() else {
                    return false;
                };
                p.fall_flying = false;
                true
            }
            Some(Target::Guest(conn)) => self
                .lan
                .as_mut()
                .and_then(|h| h.hub.update_guest(conn, |g| g.fall_flying = false))
                .is_some(),
            Some(Target::Mob(id)) => {
                let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                m.extra.fall_flying = false;
                true
            }
            _ => false,
        }
    }

    /// Whether the entity sleeps in a bed (`LivingEntity.isSleeping`): the
    /// player in place, a guest, or a villager or wandering trader asleep in
    /// its bed. Other mobs never sleep. None for an armor stand or the
    /// dragon.
    pub(super) fn living_is_sleeping(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            Target::Player => Some(self.sleeping.is_some()),
            Target::Guest(conn) => Some(self.command_guest(conn)?.sleeping),
            Target::Mob(id) => Some(
                self.mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)
                    .map(villager::sleeping)
                    .unwrap_or(false),
            ),
            _ => None,
        }
    }
    /// The head of the bed the entity sleeps in (`LivingEntity.getSleepingPos`),
    /// as the block position it lies at. A guest keeps the bed it last slept
    /// in while it sleeps, a villager or wandering trader its own. None for
    /// an awake entity, another mob, an armor stand or the dragon.
    pub(super) fn living_sleeping_pos(&self, living: LivingRef) -> Option<[i32; 3]> {
        match self.native_living_read_target(living)? {
            Target::Player => self.sleeping,
            Target::Guest(conn) => {
                let g = self.command_guest(conn)?;
                g.bed.filter(|_| g.sleeping)
            }
            Target::Mob(id) => {
                villager::sleeping_pos(self.mobs.iter().find(|m| m.id == id && !m.removed)?)
            }
            _ => None,
        }
    }
    /// `LivingEntity.startSleeping`: the entity lies in the bed whose head
    /// `pos` names, with the effect the game's own sleep has. The player in
    /// place is moved onto the bed, put to sleep and occupies it; a
    /// villager or wandering trader takes a valid, unoccupied bed. Normal
    /// integrated-owner, LAN and dedicated guests use their server body,
    /// inside or outside their own turn, in the level in place. False for
    /// a guest in another level, a fake player, another
    /// mob, an armor stand or the dragon, or a bed without a sleep shape.
    pub(super) fn living_start_sleeping(&mut self, living: LivingRef, pos: [i32; 3]) -> bool {
        match self.native_living_target(living) {
            Some(target @ (Target::Player | Target::Guest(_))) => {
                self.native_player_sleep_write(target, |game| game.lie_in_bed(pos))
            }
            Some(Target::Mob(id)) => {
                let Some(m) = self.mobs.iter().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                if !matches!(
                    m.species(),
                    horizon_client::mobs::Species::Villager
                        | horizon_client::mobs::Species::WanderingTrader
                ) {
                    return false;
                }
                // The internal brain helper assumes its target is a bed. Validate
                // the public target and its sleep shape before any mutation.
                let Some(at) = self.sleeping_position(pos) else {
                    return false;
                };
                let mut mobs = self.mobs.lift();
                #[cfg(test)]
                super::entity::taken_pass_tests::after_take(self);
                let w = self.mob_world_base(&[]);
                let mut events = Vec::new();
                let slept = mobs.iter_mut().find(|m| m.id == id).is_some_and(|m| {
                    let slept = villager::start_sleeping(m, pos, &w, &mut events);
                    if slept {
                        m.position = at;
                    }
                    slept
                });
                self.mobs
                    .restore(mobs, horizon_client::join_seq::RestoreOrder::SurvivorsFirst);
                let _ = self.handle_mob_events(events);
                slept
            }
            _ => false,
        }
    }
    /// `LivingEntity.stopSleeping`: the sleeper stands up beside the bed, as
    /// the game's own waking does, with its pose and packets. True when the
    /// entity slept; false for a fake player, another mob, an armor stand
    /// or the dragon. Normal server guests in the level in place use the
    /// same wake-up path; guests in another level are refused.
    pub(super) fn living_stop_sleeping(&mut self, living: LivingRef) -> bool {
        match self.native_living_target(living) {
            Some(target @ (Target::Player | Target::Guest(_))) => {
                self.native_player_sleep_write(target, |game| {
                    let slept = game.sleeping.is_some();
                    if slept {
                        game.wake_up(true, true);
                    }
                    slept
                })
            }
            Some(Target::Mob(id)) => {
                let Some(m) = self.mobs.iter().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                if !villager::sleeping(m) {
                    return false;
                }
                let mut mobs = self.mobs.lift();
                #[cfg(test)]
                super::entity::taken_pass_tests::after_take(self);
                let w = self.mob_world_base(&[]);
                let mut events = Vec::new();
                if let Some(m) = mobs.iter_mut().find(|m| m.id == id) {
                    villager::stop_sleeping(m, &w, &mut events);
                }
                self.mobs
                    .restore(mobs, horizon_client::join_seq::RestoreOrder::SurvivorsFirst);
                let _ = self.handle_mob_events(events);
                true
            }
            _ => false,
        }
    }
    /// `LivingEntity.setSleepingPos`: the bed `pos` names becomes the one
    /// the player sleeps in, without moving them; the next entity sync
    /// tells the players around they sleep there, as it tells them the
    /// game's own sleep. The villagers' beds belong to the evening's bed
    /// path (`start_sleeping`). Normal server guests in the level in place
    /// are supported; guests in another level, fake players, mobs, armor
    /// stands and the dragon are refused. This only
    /// changes the sleeping position/pose, not bed occupancy.
    pub(super) fn living_set_sleeping_pos(&mut self, living: LivingRef, pos: [i32; 3]) -> bool {
        let Some(target) = self.native_living_target(living) else {
            return false;
        };
        self.native_player_sleep_write(target, |game| {
            game.sleeping = Some(pos);
            if let Some(p) = game.player.as_mut() {
                let _ = p.set_sleeping(true);
            }
            true
        })
    }
    /// `LivingEntity.clearSleepingPos`: the player no longer names a bed, so
    /// `is_sleeping` is false and the next entity sync stands them up.
    /// Normal server guests in the level in place are supported; guests in
    /// another level, fake players, mobs, armor stands and the dragon are
    /// refused. This does not run the wake-up animation
    /// or move the player; use `stop_sleeping` to stand beside the bed.
    pub(super) fn living_clear_sleeping_pos(&mut self, living: LivingRef) -> bool {
        let Some(target) = self.native_living_target(living) else {
            return false;
        };
        self.native_player_sleep_write(target, |game| {
            game.sleeping = None;
            if let Some(p) = game.player.as_mut() {
                let _ = p.set_sleeping(false);
            }
            true
        })
    }
    /// Whether the entity jumps (`LivingEntity.isJumping`; Paper's
    /// `LivingEntity#isJumping`): the player in place answers from their
    /// own jump state. The guests' jump is their client's, and a mob has no
    /// jump controller in the game's own AI, so both read false. None for
    /// an armor stand or the dragon.
    pub(super) fn living_is_jumping(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            Target::Player => Some(self.player.as_ref()?.jumping),
            Target::Guest(_) => Some(false),
            Target::Mob(_) => Some(false),
            _ => None,
        }
    }
    /// `LivingEntity.setJumping`: whether the player in place's next step
    /// jumps, as their own key does. False for a guest outside its turn,
    /// whose client holds its own jump, a mob, an armor stand or the
    /// dragon.
    pub(super) fn living_set_is_jumping(&mut self, living: LivingRef, jumping: bool) -> bool {
        match self.native_living_target(living) {
            Some(Target::Player) => {
                let Some(p) = self.player.as_mut() else {
                    return false;
                };
                p.jumping = jumping;
                true
            }
            _ => false,
        }
    }
    /// Whether the entity is on a climbable block this tick
    /// (`LivingEntity.onClimbable`; Paper's `LivingEntity#isClimbing`), by
    /// the block at its feet: a ladder, a vine, a scaffold or an open
    /// trapdoor above a ladder. A spectator never climbs; a gliding entity
    /// ignores blocks tagged to glide through, such as vines. None for an
    /// armor stand or the dragon.
    pub(super) fn living_is_climbing(&self, living: LivingRef) -> Option<bool> {
        let target = self.native_living_read_target(living)?;
        let (position, spectator, gliding) = match target {
            Target::Player => {
                let p = self.player.as_ref()?;
                (p.position, p.spectator, p.fall_flying)
            }
            Target::Guest(conn) => {
                let g = self.command_guest(conn)?;
                (
                    Vec3::new(g.position[0], g.position[1], g.position[2]),
                    g.spectator(),
                    g.fall_flying,
                )
            }
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                (m.position, false, m.extra.fall_flying)
            }
            _ => return None,
        };
        let mut world = FlagClimbing {
            world: &self.world,
            context: &self.loop_context,
            entity: living.id(),
            position: BlockPos::containing(position),
            spectator,
            gliding,
        };
        Some(climbing::on_climbable(&mut world, &self.motion.climbing).unwrap_or(false))
    }
    /// `Player.onClimbable` at the current player's feet (never while flying).
    pub(super) fn player_on_climbable(&self) -> bool {
        let Some(p) = self.player.as_ref() else {
            return false;
        };
        if p.flying {
            return false;
        }
        let mut world = FlagClimbing {
            world: &self.world,
            context: &self.loop_context,
            entity: self.native_acting_entity(),
            position: BlockPos::containing(p.position),
            spectator: p.spectator,
            gliding: p.fall_flying,
        };
        climbing::on_climbable(&mut world, &self.motion.climbing).unwrap_or(false)
    }
    /// The climbing decision for a mob currently lent out of the game's list.
    pub(super) fn native_mob_is_climbing(&self, mob: &horizon_client::mobs::Mob) -> bool {
        let mut world = FlagClimbing {
            world: &self.world,
            context: &self.loop_context,
            entity: mob.id,
            position: BlockPos::containing(mob.position),
            spectator: false,
            gliding: mob.extra.fall_flying,
        };
        climbing::on_climbable(&mut world, &self.motion.climbing).unwrap_or(false)
    }

    /// Whether the entity is a baby (`LivingEntity.isBaby`): a mob answers
    /// from its age, negative until it grows up. A player, an armor stand
    /// and the dragon are never babies.
    pub(super) fn living_baby(&self, living: LivingRef) -> Option<bool> {
        match self.native_living_read_target(living)? {
            Target::Mob(id) => Some(
                self.mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)?
                    .extra
                    .age
                    < 0,
            ),
            Target::Player | Target::Guest(_) | Target::Stand(_) | Target::Dragon(_) => Some(false),
            _ => None,
        }
    }
}

/// `LivingEntity.onClimbable` reads the world through `ClimbingWorld`; this
/// walks the level the flag's entity stands in, at its feet.
struct FlagClimbing<'a> {
    world: &'a horizon_client::world::World,
    context: &'a horizon_world::native_load_context::LoopContext,
    entity: u32,
    position: BlockPos,
    spectator: bool,
    gliding: bool,
}

impl ClimbingWorld for FlagClimbing<'_> {
    type Error = std::convert::Infallible;
    fn is_spectator(&mut self) -> Result<bool, Self::Error> {
        Ok(self.spectator)
    }
    fn is_fall_flying(&mut self) -> Result<bool, Self::Error> {
        Ok(self.gliding)
    }
    fn block_position(&mut self) -> Result<BlockPos, Self::Error> {
        Ok(self.position)
    }
    fn in_block_state(&mut self) -> Result<BlockStateId, Self::Error> {
        self.block_state(self.position)
    }
    fn block_state(&mut self, p: BlockPos) -> Result<BlockStateId, Self::Error> {
        Ok(self.world.block(p.x, p.y, p.z))
    }
    fn set_last_climbable_position(&mut self, _: BlockPos) {}
    fn adjust_ladder(&mut self, position: BlockPos, state: BlockStateId, tagged: bool) -> bool {
        let mut ladder = tagged;
        horizon_client::motion::native_is_ladder(
            self.context,
            self.entity,
            position,
            state,
            &mut ladder,
        );
        ladder
    }
    fn adjust_trapdoor_ladder(
        &mut self,
        position: BlockPos,
        state: BlockStateId,
        trapdoor: BlockStateId,
        ladder: bool,
    ) -> bool {
        let mut climbable = ladder;
        horizon_client::motion::ladder::native_makes_open_trapdoor_above_climbable(
            self.context,
            state,
            position,
            trapdoor,
            &mut climbable,
        );
        climbable
    }
}

#[cfg(test)]
pub(in crate::game) mod tests {
    
    
    
    
    
    
    













}
