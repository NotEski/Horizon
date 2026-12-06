//! Primed TNT (`PrimedTnt`): 80-tick fuse, gravity and drag, explosion of
//! power 4, `TntRenderer` swell and white flash, and `TntBlock.useItemOn`
//! (flint and steel / fire charge).
use super::{Game, ray_box};
use horizon_client::lan::playerdata::uuid_ints;
use horizon_client::{Result, items::ItemStack, mesher::Vertex, mobs::Who, text::Text};
use horizon_core::{
    geometry::{Aabb, Vec3},
    position::BlockPos,
    random::RandomSource,
};
use horizon_world::level::flags as level_flags;

pub(super) use horizon_gameplay::tnt::PrimedTnt;

impl Game<'_> {
    /// `LocalPlayer.pick`: a live, tracked primed TNT is pickable using its own box.
    pub(super) fn primed_tnt_hit(&self, reach: f64) -> Option<(&PrimedTnt, f64)> {
        let (eye, direction) = self.aim()?;
        let camera = self.remote_camera_id();
        self.tnts
            .iter()
            .filter(|tnt| tnt.id != 0 && Some(tnt.id) != camera && Some(tnt.id) != self.riding)
            .filter_map(|tnt| {
                let distance = ray_box(eye, direction, reach, tnt.bounds())?;
                (distance < reach).then_some((tnt, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// `Player.attack` reaches TNT, but `PrimedTnt.hurtServer` always declines damage.
    pub(super) fn attack_primed_tnt(&mut self, id: u32) {
        let ((_, scale, _, _), admitted) =
            self.melee_damage_with_admission("minecraft:tnt", false, Some(id));
        // `Player.onAttack` resets the server's charge even on a refused hit.
        self.attack_ticks = 0;
        if admitted {
            if scale > 0.9 && self.player.as_ref().is_some_and(|p| p.sprinting) {
                self.play_at_feet("minecraft:entity.player.attack.knockback");
            }
            self.sweep_decision(scale, false, "minecraft:tnt");
            self.play_at_feet("minecraft:entity.player.attack.nodamage");
        }
    }

    /// Asks the mods whether the TNT at `pos` may be primed
    /// (`native_tnt_primed`); the acting guest, if any, is its player.
    pub(super) fn tnt_prime_allowed(&mut self, pos: BlockPos) -> bool {
        let mut cancel = false;
        self.native_tnt_primed(self.lan_acting_uuid, [pos.x, pos.y, pos.z], &mut cancel);
        // `TntBlock.prime` leaves the block alone with `tnt_explodes` off, for
        // redstone, fire and an unstable block breaking alike.
        !cancel
            && self
                .ui
                .rules
                .bool_at(horizon_client::gamerules::vanilla::TNT_EXPLODES)
    }
    /// Primes TNT a level event announced, or, when the mods refuse, puts
    /// back the block the fire or signal had already taken out.
    pub(super) fn prime_tnt_event(&mut self, pos: BlockPos, rot: f64) {
        if self.tnt_prime_allowed(pos) {
            self.add_primed_tnt(pos, rot, 80, None, None);
            return;
        }
        // Refused: the level queued the fuse sound and the game event right
        // after the prime; they are dropped as they come up.
        self.tnt_refused = Some(pos);
        let Some(tnt) = self.pack.assets.registry.default_state("minecraft:tnt") else {
            return;
        };
        if self.world.block(pos.x, pos.y, pos.z) == self.world.air {
            let flags = level_flags::UPDATE_CLIENTS | level_flags::UPDATE_SKIP_ON_PLACE;
            self.with_level(|b, level, ticks| b.set_block(level, ticks, pos, tnt, flags));
        }
    }
    /// `new PrimedTnt(level, x + 0.5, y, z + 0.5, owner)`; `short` applies
    /// `wasExploded`'s random short fuse. Plays `entity.tnt.primed` for primes.
    pub(super) fn spawn_primed_tnt(
        &mut self,
        pos: BlockPos,
        short: bool,
        owner: Option<Who>,
        guest: Option<u32>,
    ) {
        // PrimedTnt: the fuse is lit.
        let who = self.sculk_actor();
        self.post_block_game_event("minecraft:prime_fuse", [pos.x, pos.y, pos.z], who, None);
        let r = &mut self.world.random;
        let rot = r.next_double() * f64::from(std::f32::consts::TAU);
        let fuse = if short {
            // PrimedTnt.getRandomShortFuse
            r.next_int_bound(20).unwrap_or(0) + 10
        } else {
            self.audio.play(
                "minecraft:entity.tnt.primed",
                Some([
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y),
                    f64::from(pos.z) + 0.5,
                ]),
                1.0,
                1.0,
            );
            80
        };
        self.add_primed_tnt(pos, rot, fuse, owner, guest);
    }
    /// Adds primed TNT at the block's bottom centre, pushed along `rot`.
    pub(super) fn add_primed_tnt(
        &mut self,
        pos: BlockPos,
        rot: f64,
        fuse: i32,
        owner: Option<Who>,
        guest: Option<u32>,
    ) {
        let position = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        );
        // An id from the entity counter at once, so a command can name it.
        self.next_entity += 1;
        // Entity: the UUID is the first two draws of the TNT's own random.
        let uuid =
            horizon_client::save::insecure_uuid(&mut horizon_client::random_source::entity());
        self.persist.uuids.insert(self.next_entity, uuid);
        self.tnts.push(PrimedTnt {
            attachment_lifetime: Default::default(),
            rotation: [0.0, 0.0],
            join: Default::default(),
            no_gravity: false,
            id: self.next_entity,
            position,
            previous: position,
            velocity: Vec3::new(-rot.sin() * 0.02, f64::from(0.2f32), -rot.cos() * 0.02),
            fuse,
            on_ground: false,
            fall_distance: 0.0,
            stuck: Vec3::ZERO,
            in_water: false,
            owner,
            guest,
            // PrimedTnt's constructor: 4 when nothing sets it.
            power: 4.0,
            used_portal: false,
            block_state: None,
        });
    }
    /// The end of a piston's `Entity.move(MoverType.PISTON, …)` for primed TNT
    /// `i`, after restitution, for a step of `moved` from `from` (which it
    /// skipped if tiny): its fall and the block speed factor, then
    /// `moveEntityByPiston`'s `applyEffectsFromBlocks(previousPos, position)`,
    /// so powder snow it was pushed into makes it stuck.
    pub(super) fn finish_tnt_piston_move(&mut self, i: usize, from: Vec3, moved: Vec3) {
        let t = &mut self.tnts[i];
        if let Some(fall) = t.check_fall_damage(moved.y) {
            let (id, position, bounds) = (t.id, t.position, t.bounds());
            self.non_living_fall_on(id, position, bounds, fall);
            self.post_landing_event(position, bounds, false);
        }
        let t = &mut self.tnts[i];
        let factor = horizon_client::motion::block_speed_factor_at(
            &self.world,
            &self.res.motion().blocks,
            &self.loop_context,
            t.position,
            None,
        );
        t.velocity = horizon_world::entity_move::scale_by_block_speed(t.velocity, factor);
        self.tnt_piston_block_effects(i, from);
    }
    /// `moveEntityByPiston`'s `applyEffectsFromBlocks(previousPos, position)`
    /// for primed TNT `i`, also run when `limitPistonMovement` left no push.
    pub(super) fn tnt_piston_block_effects(&mut self, i: usize, from: Vec3) {
        let t = &mut self.tnts[i];
        let known = t.velocity;
        let tops = t.apply_effects_from_blocks(
            &self.world,
            &self.pack.assets,
            self.res.facts(),
            self.collision,
            from,
            None,
        );
        let (to, bounds) = (t.position, t.bounds());
        self.entity_powder_snow_particles(from, to, bounds, known, false);
        for pos in tops {
            self.bubble_column_particles(pos);
        }
    }
    /// `PrimedTnt.tick` for every primed TNT, in order; an expired fuse
    /// explodes immediately (later TNT in the list feel its knockback this
    /// tick). TNT primed by an explosion starts ticking next tick.
    /// One primed TNT's `tick`: it moves, and explodes when its fuse is out.
    /// `i` is its place in the list; the caller has checked it is ticking.
    /// `entities` are the boxes that stop its move (`Game::item_entity_collisions`).
    pub(super) fn tick_one_tnt(&mut self, i: usize, entities: &[Aabb]) -> Result<()> {
        let t = &mut self.tnts[i];
        let (tops, landed) = t.tick_among(
            &self.world,
            self.collision,
            &self.pack.assets,
            self.res.facts(),
            &self.res.motion().fluids,
            &self.loop_context,
            Some(self.border.geometry()),
            Some(&self.res.motion().blocks),
            entities,
        )?;
        let (id, snow) = (t.id, (t.previous, t.position, t.bounds(), t.velocity));
        // Entity.applyEffectsFromBlocks: TNT is fire immune, so it is never
        // `isOnFire` and its fire ticks are set to `-getFireImmuneTicks()`, 0.
        if let Some(horizon_core::nbt::Tag::Compound(raw)) = self.persist.raw.get_mut(&id)
            && let Some(fire) = raw.get_mut(&"Fire".into())
        {
            *fire = horizon_core::nbt::Tag::Short(0);
        }
        // Entity.checkFallDamage: fallOn and HIT_GROUND after a fall, during the move.
        if let Some(fall) = landed {
            self.non_living_fall_on(id, snow.1, snow.2, fall);
            self.post_landing_event(snow.1, snow.2, false);
        }
        self.entity_powder_snow_particles(snow.0, snow.1, snow.2, snow.3, false);
        // Its move is filed at once, also for one about to explode.
        let (from, to) = (snow.0, snow.1);
        self.entity_section_step(id, [from.x, from.y, from.z], [to.x, to.y, to.z]);
        for pos in tops {
            self.bubble_column_particles(pos);
        }
        if self.tnts[i].fuse <= 0 {
            self.explode_primed_tnt(i)?;
        }
        Ok(())
    }
    /// `PrimedTnt.explode`: removes primed TNT `i` and explodes it where it stands, with its
    /// power, owner, silence and the TNT drop rule. Runs when its fuse ends, and for
    /// `entity_detonate`. Nothing explodes while the `tnt_explodes` rule is off.
    pub(in crate::game) fn explode_primed_tnt(&mut self, i: usize) -> Result<()> {
        let t = &self.tnts[i];
        let center = [
            t.position.x,
            t.position.y + PrimedTnt::SIZE * 0.0625,
            t.position.z,
        ];
        let bounds = t.bounds();
        let (id, owner, guest, power) = (t.id, t.owner, t.guest, t.power);
        let used_portal = t.used_portal;
        let silent = self.entity_silent(id);
        let (owner, guest) = self.tnt_owner(id, owner, guest);
        let in_water = self.bounds_in_water(bounds);
        self.tnts.remove(i);
        // PrimedTnt.tick: with `tnt_explodes` off it goes away without exploding.
        if !self
            .ui
            .rules
            .bool_at(horizon_client::gamerules::vanilla::TNT_EXPLODES)
        {
            return Ok(());
        }
        // ExplosionInteraction.TNT: the tnt_explosion_drop_decay rule.
        let interaction =
            self.destroy_type(horizon_client::gamerules::vanilla::TNT_EXPLOSION_DROP_DECAY);
        self.combat.explosion_in_water = in_water;
        self.combat.explosion_direct = Some(id);
        self.set_blast_owner(owner, guest);
        let result = self.with_hive_emptying_blast(|g| {
            g.server_explode_from(
                center,
                power,
                interaction,
                false,
                super::explosion::ExplosionSource::default()
                    .with_silence(silent)
                    .with_portal_proof(used_portal)
                    .with_entity(id, "minecraft:tnt"),
            )
        });
        self.combat.blast_owner = None;
        self.combat.blast_owner_player = false;
        self.combat.blast_guest = None;
        self.combat.explosion_in_water = false;
        self.combat.explosion_direct = None;
        result?;
        Ok(())
    }

    /// The saved compound of primed TNT `i`: chunk saves, `/data get`, portals.
    pub(super) fn tnt_nbt(&mut self, i: usize) -> horizon_core::nbt::Tag {
        let id = self.tnts[i].id;
        let uuid = self.uuid_for(id);
        let owner = self.tnt_owner_uuid(self.tnts[i].owner, self.tnts[i].guest);
        let t = &self.tnts[i];
        let mut tag = horizon_client::entity_nbt::tnt_to_nbt(
            t.position,
            t.velocity,
            t.on_ground,
            t.fall_distance,
            t.fuse,
            t.power,
            t.block_state_nbt(self.pack.assets.registry),
            t.rotation,
            uuid,
            owner,
            self.persist.raw.get(&id),
        );
        // Entity.saveWithoutId: the live `PortalCooldown`.
        self.save_portal_cooldown(id, &mut tag);
        tag
    }
    /// `EntityReference.of(owner)`: the UUID of the player or mob that lit it.
    fn tnt_owner_uuid(&mut self, owner: Option<Who>, guest: Option<u32>) -> Option<[i32; 4]> {
        match owner? {
            Who::Player => match guest {
                Some(conn) => self
                    .lan
                    .as_ref()?
                    .hub
                    .guest(conn)
                    .map(|g| uuid_ints(g.uuid)),
                None => self.level.player_uuid,
            },
            Who::Mob(id) if self.mobs.iter().any(|m| m.id == id) => Some(self.uuid_for(id)),
            Who::Mob(id) => self.persist.uuids.get(&id).copied(),
        }
    }
    /// `PrimedTnt.getOwner` for the TNT `id` whose own owner is `owner`: else
    /// the one it was loaded with.
    fn tnt_owner(
        &self,
        id: u32,
        owner: Option<Who>,
        guest: Option<u32>,
    ) -> (Option<Who>, Option<u32>) {
        match owner {
            Some(_) => (owner, guest),
            None => self
                .loaded_tnt_owner(id)
                .map_or((None, None), |(w, g)| (Some(w), g)),
        }
    }
    /// `Explosion.getIndirectSourceEntity` of the primed TNT `id` that a
    /// blast names as its source: its owner, as `set_blast_owner` sets it.
    pub(super) fn set_tnt_blast_owner(&mut self, id: u32) {
        let (owner, guest) = self
            .tnts
            .iter()
            .find(|t| t.id == id)
            .map_or((None, None), |t| (t.owner, t.guest));
        let (owner, guest) = self.tnt_owner(id, owner, guest);
        self.set_blast_owner(owner, guest);
    }
    /// `Explosion.getIndirectSourceEntity`: a blast whose cause is `owner`
    /// (a TNT's igniter, a player's projectile, a player) names it, which
    /// `blast_attacker`, the damage type and kill credit read. A player is the
    /// one on `guest`, the player in place without one.
    pub(super) fn set_blast_owner(&mut self, owner: Option<Who>, guest: Option<u32>) {
        self.combat.blast_guest = guest;
        self.combat.blast_owner = tnt_blast_owner(
            owner,
            || match guest {
                Some(_) => self.player_attacker(guest),
                None => self
                    .player
                    .as_ref()
                    .map(|p| (p.entity_id as u32, self.player_display_name())),
            },
            |id| self.mob_display_name(id),
        );
        self.combat.blast_owner_player =
            owner == Some(Who::Player) && self.combat.blast_owner.is_some();
    }
    /// The attack a player-owned blast's hits land in: its causing player's,
    /// so a mob it kills is that player's kill.
    pub(super) fn blast_owner_attack(&self) -> horizon_client::health::Attack {
        let id = self
            .combat
            .blast_owner
            .as_ref()
            .map_or(0, |(id, _)| *id as i32);
        let mut attack = self.attack_of(id);
        attack.player_uuid = self.player_uuid_of(self.combat.blast_guest);
        attack
    }
    /// `PrimedTnt.getOwner` for TNT loaded with an `owner`: looked up when
    /// asked, so a player who joined or a mob loaded since is found.
    fn loaded_tnt_owner(&self, id: u32) -> Option<(Who, Option<u32>)> {
        let uuid = horizon_client::entity_nbt::tnt_owner(self.persist.raw.get(&id)?)?;
        let guest = self.lan.as_ref().and_then(|host| {
            let mut guests = host.hub.guests.iter();
            guests.find(|g| uuid_ints(g.uuid) == uuid).map(|g| g.conn)
        });
        if guest.is_some() {
            return Some((Who::Player, guest));
        }
        if self.level.player_uuid == Some(uuid) {
            return Some((Who::Player, None));
        }
        self.mob_by_uuid(uuid).map(|m| (Who::Mob(m), None))
    }
    /// `TntBlock.useItemOn`: flint and steel or a fire charge primes TNT.
    pub(super) fn ignite_tnt(&mut self, stack: &ItemStack) -> Result<bool> {
        let item = &*stack.item;
        if item != "minecraft:flint_and_steel" && item != "minecraft:fire_charge" {
            return Ok(false);
        }
        let Some(hit) = self.pick() else {
            return Ok(false);
        };
        let state = self.world.block(hit.pos[0], hit.pos[1], hit.pos[2]);
        if &*self.res.facts().get(state).name != "minecraft:tnt" {
            return Ok(false);
        }
        let pos = BlockPos::new(hit.pos[0], hit.pos[1], hit.pos[2]);
        if !self
            .ui
            .rules
            .bool_at(horizon_client::gamerules::vanilla::TNT_EXPLODES)
        {
            // TntBlock.useItemOn: the rule is off, the acting player's overlay
            // says so, and PASS lets the item's own useOn light a fire there.
            let message = Text::translate("block.minecraft.tnt.disabled", &[]);
            self.send_overlay_message(message);
            return Ok(false);
        }
        // `TntBlock.prime`: an adventure player lights TNT only with a stack
        // whose `can_break` matches it. The refused click is still SUCCESS: the
        // arm swings, and neither the block, the stack nor the fuse changes.
        if !self.may_build() && !self.can_break_in_adventure(hit.pos) {
            self.swing_arm();
            return Ok(true);
        }
        if !self.tnt_prime_allowed(pos) {
            return Ok(true);
        }
        let guest = self.lan_acting;
        self.spawn_primed_tnt(pos, false, Some(Who::Player), guest);
        let air = self.world.air;
        self.with_level(|b, level, ticks| {
            b.set_block(level, ticks, pos, air, level_flags::UPDATE_ALL_IMMEDIATE)
        });
        self.process_level_events()?;
        self.swing_arm();
        if item == "minecraft:flint_and_steel" {
            self.damage_held(1);
        } else {
            self.consume_held();
        }
        self.award_stat("used", item, 1);
        Ok(true)
    }
    /// `TntRenderer`: the block centred on the entity, swelling over the last
    /// 10 ticks and flashing white every 5 ticks.
    pub(super) fn tnt_geometry(&self, camera: glam::DVec3, alpha: f64, out: &mut Vec<Vertex>) {
        if self.tnts.is_empty() {
            return;
        }
        let Some(state) = self.pack.assets.registry.default_state("minecraft:tnt") else {
            return;
        };
        // Face sprites from the block model: up, down, north, south, west, east.
        let Ok(models) = self
            .pack
            .render
            .model_catalog
            .collect(state, BlockPos::new(0, 0, 0))
        else {
            return;
        };
        let mut sprites = [None; 6];
        for face in models.iter().flat_map(|(_, m)| m.faces.iter()) {
            use horizon_assets::model::Direction as D;
            let index = match face.quad.facing {
                D::Up => 0,
                D::Down => 1,
                D::North => 2,
                D::South => 3,
                D::West => 4,
                D::East => 5,
            };
            if sprites[index].is_none() {
                sprites[index] = self
                    .pack
                    .layer_names
                    .get(&face.layer)
                    .and_then(|name| self.gui.atlas.sprites.get(name).copied());
            }
        }
        let range = super::entity_culling::default_range(
            glam::DVec3::splat(PrimedTnt::SIZE),
            self.view_scale(),
        );
        for t in &self.tnts {
            // LevelExtractor: the camera entity is not drawn from its own eyes.
            if self.hides_as_camera(t.id) {
                continue;
            }
            // EntityRenderer.shouldRender.
            let Some(sight) = self.standing_entity_sight(
                camera,
                super::entity_culling::at(t.previous),
                super::entity_culling::at(t.position),
                alpha,
                PrimedTnt::SIZE,
                PrimedTnt::SIZE,
                range,
                0.0,
            ) else {
                continue;
            };
            let start = out.len();
            self.mark_motion(start, Self::MOTION_OBJECT | u64::from(t.id));
            let fuse = t.fuse as f32 - alpha as f32 + 1.0;
            let scale = if fuse < 10.0 {
                let g = (1.0 - fuse / 10.0).clamp(0.0, 1.0);
                1.0 + g * g * g * g * 0.3
            } else {
                1.0
            };
            let lit = fuse >= 0.0 && (fuse / 5.0) as i32 % 2 == 0;
            let base = glam::DVec3::new(
                t.previous.x + (t.position.x - t.previous.x) * alpha,
                t.previous.y + (t.position.y - t.previous.y) * alpha + 0.5,
                t.previous.z + (t.position.z - t.previous.z) * alpha,
            ) - camera;
            let o = base.as_vec3();
            let light = self.world.light(
                t.position.x.floor() as i32,
                (t.position.y + 0.5).floor() as i32,
                t.position.z.floor() as i32,
            );
            let packed = (u32::from(light >> 4) * 16) | ((u32::from(light & 15) * 16) << 8);
            let v = |x: f32, y: f32, z: f32| o + glam::Vec3::new(x - 0.5, y - 0.5, z - 0.5) * scale;
            let faces = [
                (
                    [v(0., 1., 1.), v(1., 1., 1.), v(1., 1., 0.), v(0., 1., 0.)],
                    1.0,
                ),
                (
                    [v(0., 0., 0.), v(1., 0., 0.), v(1., 0., 1.), v(0., 0., 1.)],
                    0.5,
                ),
                (
                    [v(1., 0., 0.), v(0., 0., 0.), v(0., 1., 0.), v(1., 1., 0.)],
                    0.8,
                ),
                (
                    [v(0., 0., 1.), v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.)],
                    0.8,
                ),
                (
                    [v(0., 0., 0.), v(0., 0., 1.), v(0., 1., 1.), v(0., 1., 0.)],
                    0.6,
                ),
                (
                    [v(1., 0., 1.), v(1., 0., 0.), v(1., 1., 0.), v(1., 1., 1.)],
                    0.6,
                ),
            ];
            for ((corners, shade), sprite) in faces.into_iter().zip(sprites) {
                let Some(r) = sprite else { continue };
                let c = (255.0 * shade) as u32;
                let color = 0xFF00_0000 | c << 16 | c << 8 | c;
                for (p, uv) in
                    corners
                        .iter()
                        .zip([[r.u0, r.v1], [r.u1, r.v1], [r.u1, r.v0], [r.u0, r.v0]])
                {
                    // Overlay 5: OverlayTexture white flash.
                    out.push(Vertex {
                        normal: [0; 4],
                        pos: p.to_array(),
                        uv,
                        layer: if lit { 5 } else { 0 },
                        color,
                        light: packed,

                        glint_uv: [0.0, 0.0],
                    });
                }
            }
            if !sight.camera {
                self.ray_only(out, start);
            }
        }
    }
}

impl Game<'_> {
    /// `positionRider` for the mobs riding primed TNT: the passenger attachment
    /// (the top of its 0.98 box), less the rider's own vehicle attachment.
    pub(super) fn seat_tnt_mobs(&mut self, riders: &super::passengers::Riders) {
        for i in 0..self.tnts.len() {
            let (id, pos, prev) = (
                self.tnts[i].id,
                self.tnts[i].position,
                self.tnts[i].previous,
            );
            let Some(js) = riders.get(&id).filter(|_| id != 0) else {
                continue;
            };
            let tnt_box = self.tnts[i].bounds();
            for &j in js {
                let m = &mut self.mobs[j];
                // Primed TNT's box is 0.98 wide.
                let offset = horizon_client::mobs::riders::vehicle_attachment(m, 0.98);
                m.seated(id, offset, tnt_box);
                m.position = tnt_seat(pos, offset);
                m.previous = tnt_seat(prev, offset);
                m.velocity = Vec3::ZERO;
                m.fall_distance = 0.0;
                m.on_ground = false;
                m.extra.passenger = true;
                m.ai.nav.stop();
            }
        }
    }
}

/// `PrimedTnt.getOwner` as the blast's causing entity: the player, or a mob
/// that is still in the level (null once it is gone).
fn tnt_blast_owner(
    owner: Option<Who>,
    player: impl FnOnce() -> Option<(u32, Text)>,
    mob_name: impl Fn(u32) -> Option<Text>,
) -> Option<(u32, Text)> {
    match owner? {
        Who::Player => player(),
        Who::Mob(id) => mob_name(id).map(|name| (id, name)),
    }
}

fn tnt_seat(tnt: Vec3, rider_offset: f64) -> Vec3 {
    Vec3::new(tnt.x, tnt.y + PrimedTnt::SIZE - rider_offset, tnt.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_block_state_follows_the_model_instead_of_raw_input() {
        use {
            horizon_core::nbt::Tag,
            horizon_world::registry::{BlockRegistry, BlockStateId},
        };
        let unstable = Tag::compound([
            ("id", Tag::String("minecraft:tnt".into())),
            (
                "properties",
                Tag::compound([("unstable", Tag::String("true".into()))]),
            ),
        ]);
        let registry = BlockRegistry::from_nbt(&Tag::compound([
            ("DataVersion", Tag::Int(horizon_world::DATA_VERSION)),
            (
                "states",
                Tag::List(vec![
                    Tag::String("minecraft:tnt".into()),
                    Tag::String("minecraft:stone".into()),
                    unstable.clone(),
                ]),
            ),
            (
                "defaults",
                Tag::compound([
                    ("minecraft:tnt", Tag::Int(0)),
                    ("minecraft:stone", Tag::Int(1)),
                ]),
            ),
        ]))
        .unwrap();
        let mut tnt = PrimedTnt {
            attachment_lifetime: Default::default(),
            rotation: [0.0, 0.0],
            join: Default::default(),
            id: 1,
            position: Vec3::ZERO,
            previous: Vec3::ZERO,
            velocity: Vec3::ZERO,
            fuse: 400,
            on_ground: false,
            fall_distance: 0.0,
            stuck: Vec3::ZERO,
            in_water: false,
            owner: None,
            guest: None,
            no_gravity: true,
            power: 4.0,
            used_portal: false,
            block_state: Some(BlockStateId(1)),
        };
        let raw = Tag::compound([("block_state", Tag::String("audit_missing:block".into()))]);
        for (state, expected) in [
            (Some(BlockStateId(1)), Tag::String("minecraft:stone".into())),
            (Some(BlockStateId(2)), unstable),
            (None, Tag::String("minecraft:tnt".into())),
        ] {
            tnt.block_state = state;
            let saved = horizon_client::entity_nbt::tnt_to_nbt(
                tnt.position,
                tnt.velocity,
                tnt.on_ground,
                tnt.fall_distance,
                tnt.fuse,
                tnt.power,
                tnt.block_state_nbt(&registry),
                [0.0, 0.0],
                [221, 0, 0, 1],
                None,
                Some(&raw),
            );
            assert_eq!(saved.get("block_state"), Some(&expected));
        }
    }

    #[test]
    fn a_tnt_lit_by_a_skeletons_arrow_names_the_skeleton_as_its_cause() {
        let name = || Text::translate("entity.minecraft.skeleton", &[]);
        let by_mob = tnt_blast_owner(Some(Who::Mob(7)), || None, |id| (id == 7).then(name));
        assert_eq!(by_mob, Some((7, name())));
        // The skeleton died before the blast: `getOwner` is null.
        assert_eq!(tnt_blast_owner(Some(Who::Mob(7)), || None, |_| None), None);
        let player = Text::literal("Steve");
        let by_player = tnt_blast_owner(Some(Who::Player), || Some((1, player.clone())), |_| None);
        assert_eq!(by_player, Some((1, player)));
        assert_eq!(tnt_blast_owner(None, || None, |_| None), None);
    }

    #[test]
    fn a_rider_sits_on_top_of_the_tnt_less_its_own_attachment() {
        // 64 + 0.98F (the box's top, `EntityAttachment.PASSENGER` at its
        // height) - 0.14 (a rider's vehicle attachment).
        let seat = tnt_seat(Vec3::new(1.5, 64.0, -2.5), 0.14);
        assert_eq!((seat.x, seat.z), (1.5, -2.5));
        assert!((seat.y - (64.0 + f64::from(0.98_f32) - 0.14)).abs() < 1e-9);
    }

    #[test]
    fn a_piston_slime_bounce_launches_primed_tnt() {
        use horizon_core::geometry::Direction;
        use horizon_world::piston_push::bounce_velocity;
        let mut tnt = PrimedTnt {
            attachment_lifetime: Default::default(),
            rotation: [0.0, 0.0],
            join: Default::default(),
            no_gravity: false,
            id: 0,
            position: Vec3::new(0.5, 1.0, 0.5),
            previous: Vec3::new(0.5, 1.0, 0.5),
            velocity: Vec3::ZERO,
            fuse: 80,
            on_ground: true,
            fall_distance: 0.0,
            stuck: Vec3::ZERO,
            in_water: false,
            owner: None,
            guest: None,
            power: 4.0,
            used_portal: false,
            block_state: None,
        };
        tnt.velocity = bounce_velocity(Direction::Up, tnt.velocity);
        tnt.on_ground = false;
        assert_eq!(tnt.velocity.y, 1.0);
        assert!(!tnt.on_ground);
    }

    /// `Entity.collectColliders` (#7080): the world border's wall stops primed
    /// TNT. A border of size 10 around (20, 20) has its east wall at x = 25;
    /// the TNT starts at x = 24 on the test scene's flat ground, 1.5 east.
    #[test]
    fn the_world_border_stops_primed_tnt() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        if !root.join("movement-properties.nbt").exists() {
            return;
        }
        let assets = horizon_client::assets::Assets::load(&root).unwrap();
        let render = assets
            .reload(&horizon_assets::resource_source::ResourceRoot::directory(
                root.to_path_buf(),
            ))
            .unwrap();
        let facts = horizon_client::blocks::BlockFacts::load(&root, assets.registry).unwrap();
        let fluids = horizon_client::motion::FluidResources::new(&assets, &facts).unwrap();
        let collision = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let world = horizon_client::world::World::test_scene(&assets, &render, 3).unwrap();
        let border =
            horizon_core::geometry::border::BorderGeometry::new([20.0, 20.0], 10.0, 29_999_984)
                .unwrap();
        for bordered in [false, true] {
            let at = Vec3::new(24.0, 4.0, 20.5);
            let mut tnt = PrimedTnt {
                attachment_lifetime: Default::default(),
                rotation: [0.0, 0.0],
                join: Default::default(),
                no_gravity: false,
                id: 0,
                position: at,
                previous: at,
                velocity: Vec3::new(1.5, 0.0, 0.0),
                fuse: 80,
                on_ground: true,
                fall_distance: 0.0,
                stuck: Vec3::ZERO,
                in_water: false,
                owner: None,
                guest: None,
                power: 4.0,
                used_portal: false,
                block_state: None,
            };
            let border = bordered.then_some(&border);
            tnt.tick(
                &world,
                &collision,
                &assets,
                &facts,
                &fluids,
                &crate::game::test_server_load()
                    .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
                border,
                None,
            )
            .unwrap();
            let east = tnt.bounds().max_position().x;
            if bordered {
                assert!(
                    (east - 25.0).abs() < 1.0e-7,
                    "stops on the wall, got {east}"
                );
            } else {
                assert!(east > 25.0, "no border: goes on, got {east}");
            }
        }
    }

    /// `Entity.move`'s last step, `getBlockSpeedFactor`: primed TNT sliding
    /// over soul sand or honey keeps 40% of the horizontal speed it keeps over
    /// stone. Skips quietly without the vanilla data (CI has none).
    #[test]
    fn primed_tnt_on_soul_sand_or_honey_is_slowed_by_the_move() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        if !root.join("movement-properties.nbt").exists() {
            return;
        }
        let assets = horizon_client::assets::Assets::load(&root).unwrap();
        let render = assets
            .reload(&horizon_assets::resource_source::ResourceRoot::directory(
                root.to_path_buf(),
            ))
            .unwrap();
        let facts = horizon_client::blocks::BlockFacts::load(&root, assets.registry).unwrap();
        let fluids = horizon_client::motion::FluidResources::new(&assets, &facts).unwrap();
        let collision = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let motion = horizon_client::motion::MotionResources::load(&root, &assets).unwrap();
        let mut after = Vec::new();
        // The tops of the blocks: stone 1, soul sand 7/8, honey 15/16.
        for (block, top) in [
            ("minecraft:stone", 4.0),
            ("minecraft:soul_sand", 3.875),
            ("minecraft:honey_block", 3.9375),
        ] {
            let mut world = horizon_client::world::World::test_scene(&assets, &render, 3).unwrap();
            let id = assets.registry.default_state(block).unwrap();
            for x in 18..=23 {
                for z in 19..=21 {
                    world.set(x, 3, z, id).unwrap();
                }
            }
            let at = Vec3::new(19.5, top, 20.5);
            let mut tnt = PrimedTnt {
                attachment_lifetime: Default::default(),
                rotation: [0.0, 0.0],
                join: Default::default(),
                no_gravity: false,
                id: 0,
                position: at,
                previous: at,
                velocity: Vec3::new(0.2, 0.0, 0.0),
                fuse: 80,
                on_ground: true,
                fall_distance: 0.0,
                stuck: Vec3::ZERO,
                in_water: false,
                owner: None,
                guest: None,
                power: 4.0,
                used_portal: false,
                block_state: None,
            };
            tnt.tick(
                &world,
                &collision,
                &assets,
                &facts,
                &fluids,
                &crate::game::test_server_load()
                    .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
                None,
                Some(&motion.blocks),
            )
            .unwrap();
            after.push(tnt.velocity.x);
        }
        let (stone, soul, honey) = (after[0], after[1], after[2]);
        assert!(stone > 0.0);
        assert!(
            (soul - stone * f64::from(0.4_f32)).abs() < 1.0e-9,
            "soul sand {soul} vs stone {stone}"
        );
        assert!(
            (honey - stone * f64::from(0.4_f32)).abs() < 1.0e-9,
            "honey {honey} vs stone {stone}"
        );
    }

    #[test]
    fn primed_tnt_follows_water_currents_after_moving() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        if !root.join("movement-properties.nbt").exists() {
            return;
        }
        let assets = horizon_client::assets::Assets::load(&root).unwrap();
        let render = assets
            .reload(&horizon_assets::resource_source::ResourceRoot::directory(
                root.to_path_buf(),
            ))
            .unwrap();
        let facts = horizon_client::blocks::BlockFacts::load(&root, assets.registry).unwrap();
        let fluids = horizon_client::motion::FluidResources::new(&assets, &facts).unwrap();
        let collision = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let mut world = horizon_client::world::World::test_scene(&assets, &render, 3).unwrap();
        let stone = assets.registry.default_state("minecraft:stone").unwrap();
        let water = assets.registry.default_state("minecraft:water").unwrap();
        let mut state = assets.registry.state(water).unwrap().clone();
        state.properties.insert("level".into(), "1".into());
        let flowing = assets.registry.resolve(&state).unwrap();
        for x in 19..=22 {
            for z in 19..=21 {
                world.set(x, 3, z, stone).unwrap();
            }
        }
        world.set(20, 4, 20, water).unwrap();
        world.set(21, 4, 20, flowing).unwrap();
        let at = Vec3::new(20.5, 4.0, 20.5);
        let mut tnt = PrimedTnt {
            attachment_lifetime: Default::default(),
            rotation: [0.0, 0.0],
            join: Default::default(),
            no_gravity: false,
            id: 0,
            position: at,
            previous: at,
            velocity: Vec3::ZERO,
            fuse: 80,
            on_ground: false,
            fall_distance: 0.0,
            stuck: Vec3::ZERO,
            in_water: false,
            owner: None,
            guest: None,
            power: 4.0,
            used_portal: false,
            block_state: None,
        };
        tnt.tick(
            &world,
            &collision,
            &assets,
            &facts,
            &fluids,
            &crate::game::test_server_load()
                .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            tnt.position.x, at.x,
            "current is applied after motion, not before"
        );
        assert!(
            (tnt.velocity.x - 0.014).abs() < 1e-12,
            "water must push primed TNT east: {:?}",
            tnt.velocity
        );
        assert_eq!(tnt.fuse, 79);
        tnt.tick(
            &world,
            &collision,
            &assets,
            &facts,
            &fluids,
            &crate::game::test_server_load()
                .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
            None,
            None,
        )
        .unwrap();
        assert!((tnt.position.x - at.x - 0.014).abs() < 1e-12);
        assert!(tnt.on_ground);
        tnt.position = at;
        tnt.velocity = Vec3::ZERO;
        tnt.fuse = 1;
        tnt.tick(
            &world,
            &collision,
            &assets,
            &facts,
            &fluids,
            &crate::game::test_server_load()
                .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
            None,
            None,
        )
        .unwrap();
        assert_eq!(tnt.fuse, 0);
        assert_eq!(
            tnt.velocity.x, 0.0,
            "expired TNT must not receive a current"
        );
        world.set(21, 4, 20, water).unwrap();
        tnt.position = at;
        tnt.velocity = Vec3::ZERO;
        tnt.fuse = 80;
        tnt.tick(
            &world,
            &collision,
            &assets,
            &facts,
            &fluids,
            &crate::game::test_server_load()
                .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            tnt.velocity.x, 0.0,
            "still water must not add horizontal motion"
        );
        world
            .set(
                20,
                3,
                20,
                assets.registry.default_state("minecraft:air").unwrap(),
            )
            .unwrap();
        tnt.on_ground = false;
        tnt.velocity = Vec3::ZERO;
        tnt.tick(
            &world,
            &collision,
            &assets,
            &facts,
            &fluids,
            &crate::game::test_server_load()
                .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
            None,
            None,
        )
        .unwrap();
        assert!(
            tnt.position.y < at.y && tnt.velocity.y < 0.0,
            "TNT sinks; water does not add buoyancy"
        );
    }

    #[test]
    fn a_soul_sand_bubble_column_lifts_primed_tnt() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        if !root.join("movement-properties.nbt").exists() {
            return;
        }
        let assets = horizon_client::assets::Assets::load(&root).unwrap();
        let render = assets
            .reload(&horizon_assets::resource_source::ResourceRoot::directory(
                root.to_path_buf(),
            ))
            .unwrap();
        let facts = horizon_client::blocks::BlockFacts::load(&root, assets.registry).unwrap();
        let fluids = horizon_client::motion::FluidResources::new(&assets, &facts).unwrap();
        let collision = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let mut world = horizon_client::world::World::test_scene(&assets, &render, 3).unwrap();
        let water = assets.registry.default_state("minecraft:water").unwrap();
        let soul_sand = assets
            .registry
            .default_state("minecraft:soul_sand")
            .unwrap();
        // Soul sand makes an up-pushing column (`drag=false`); the block's
        // default state is the down-dragging one.
        let drag_down = assets
            .registry
            .default_state("minecraft:bubble_column")
            .unwrap();
        let mut up = assets.registry.state(drag_down).unwrap().clone();
        up.properties.insert("drag".into(), "false".into());
        let column = assets.registry.resolve(&up).unwrap();
        for y in 3..=8 {
            world.set(20, y, 20, column).unwrap();
        }
        world.set(20, 2, 20, soul_sand).unwrap();
        world.set(20, 9, 20, water).unwrap();
        // BubbleColumnBlock.entityInside: the columns its box touches lift it
        // (Entity.handleOnInsideBubbleColumn / handleOnAboveBubbleColumn).
        let at = Vec3::new(20.5, 6.0, 20.5);
        let mut tnt = PrimedTnt {
            attachment_lifetime: Default::default(),
            rotation: [0.0, 0.0],
            join: Default::default(),
            no_gravity: false,
            id: 0,
            position: at,
            previous: at,
            velocity: Vec3::ZERO,
            fuse: 80,
            on_ground: false,
            fall_distance: 0.0,
            stuck: Vec3::ZERO,
            in_water: false,
            owner: None,
            guest: None,
            power: 4.0,
            used_portal: false,
            block_state: None,
        };
        for _ in 0..10 {
            tnt.tick(
                &world,
                &collision,
                &assets,
                &facts,
                &fluids,
                &crate::game::test_server_load()
                    .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
                None,
                None,
            )
            .unwrap();
        }
        assert!(
            tnt.velocity.y > 0.0,
            "soul sand lifts primed TNT, got {:?}",
            tnt.velocity
        );
        assert!(
            tnt.position.y > at.y,
            "the column carries it up, got {}",
            tnt.position.y
        );
        // Without the column the same TNT only falls.
        for y in 3..=8 {
            world.set(20, y, 20, water).unwrap();
        }
        tnt.position = at;
        tnt.velocity = Vec3::ZERO;
        tnt.on_ground = false;
        for _ in 0..4 {
            tnt.tick(
                &world,
                &collision,
                &assets,
                &facts,
                &fluids,
                &crate::game::test_server_load()
                    .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
                None,
                None,
            )
            .unwrap();
        }
        assert!(
            tnt.position.y < at.y,
            "water alone does not lift it, got {}",
            tnt.position.y
        );
    }

    /// #16279: `Entity.checkInsideBlocks` follows the move, Y first, so a
    /// column the TNT leaves sideways still pushes it that tick, and one it
    /// crosses in a move over a block long pushes it though its box ends
    /// beyond it.
    #[test]
    fn a_bubble_column_on_the_way_pushes_primed_tnt() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        if !root.join("movement-properties.nbt").exists() {
            return;
        }
        let assets = horizon_client::assets::Assets::load(&root).unwrap();
        let render = assets
            .reload(&horizon_assets::resource_source::ResourceRoot::directory(
                root.to_path_buf(),
            ))
            .unwrap();
        let facts = horizon_client::blocks::BlockFacts::load(&root, assets.registry).unwrap();
        let collision = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let mut world = horizon_client::world::World::test_scene(&assets, &render, 3).unwrap();
        let water = assets.registry.default_state("minecraft:water").unwrap();
        let default = assets
            .registry
            .default_state("minecraft:bubble_column")
            .unwrap();
        let mut up = assets.registry.state(default).unwrap().clone();
        up.properties.insert("drag".into(), "false".into());
        let column = assets.registry.resolve(&up).unwrap();
        for y in 3..=8 {
            world.set(20, y, 20, column).unwrap();
        }
        world.set(20, 9, 20, water).unwrap();
        let pushed = |from: Vec3, to: Vec3| {
            let mut tnt = PrimedTnt {
                attachment_lifetime: Default::default(),
                used_portal: false,
                rotation: [0.0, 0.0],
                join: Default::default(),
                no_gravity: false,
                id: 0,
                position: to,
                previous: from,
                velocity: Vec3::ZERO,
                fuse: 80,
                on_ground: false,
                fall_distance: 3.0,
                stuck: Vec3::ZERO,
                in_water: false,
                owner: None,
                guest: None,
                power: 4.0,
                block_state: None,
            };
            let original = Some(to.subtract(from));
            tnt.apply_effects_from_blocks(&world, &assets, &facts, &collision, from, original);
            (tnt.velocity.y, tnt.fall_distance)
        };
        // Four blocks west in one move, through the column: its box ends
        // clear of it.
        let (lift, fall) = pushed(Vec3::new(22.5, 6.0, 20.5), Vec3::new(18.5, 6.0, 20.5));
        assert!(lift > 0.0, "the column it crossed lifts it, got {lift}");
        assert_eq!(fall, 0.0);
        // Up and out to the east in a short move: the Y step is still in it.
        let (lift, _) = pushed(Vec3::new(20.5, 6.0, 20.5), Vec3::new(21.5, 6.5, 20.5));
        assert!(lift > 0.0, "the column it left lifts it, got {lift}");
        // A move beside the column is not pushed.
        let (lift, fall) = pushed(Vec3::new(22.5, 6.0, 20.5), Vec3::new(21.5, 6.0, 20.5));
        assert_eq!((lift, fall), (0.0, 3.0));
    }

    /// `Entity.onAboveBubbleColumn` sends the surface particles only from the top of
    /// a column: `tick` names the column block it is at the top of, and none while
    /// the column has water above it.
    #[test]
    fn primed_tnt_reports_the_surface_of_a_bubble_column() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        if !root.join("movement-properties.nbt").exists() {
            return;
        }
        let assets = horizon_client::assets::Assets::load(&root).unwrap();
        let render = assets
            .reload(&horizon_assets::resource_source::ResourceRoot::directory(
                root.to_path_buf(),
            ))
            .unwrap();
        let facts = horizon_client::blocks::BlockFacts::load(&root, assets.registry).unwrap();
        let fluids = horizon_client::motion::FluidResources::new(&assets, &facts).unwrap();
        let collision = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let mut world = horizon_client::world::World::test_scene(&assets, &render, 3).unwrap();
        let water = assets.registry.default_state("minecraft:water").unwrap();
        let soul_sand = assets
            .registry
            .default_state("minecraft:soul_sand")
            .unwrap();
        let default = assets
            .registry
            .default_state("minecraft:bubble_column")
            .unwrap();
        let mut up = assets.registry.state(default).unwrap().clone();
        up.properties.insert("drag".into(), "false".into());
        let column = assets.registry.resolve(&up).unwrap();
        for y in 3..=8 {
            world.set(20, y, 20, column).unwrap();
        }
        world.set(20, 2, 20, soul_sand).unwrap();
        let at = Vec3::new(20.5, 6.0, 20.5);
        let primed = || PrimedTnt {
            attachment_lifetime: Default::default(),
            rotation: [0.0, 0.0],
            join: Default::default(),
            no_gravity: false,
            id: 0,
            position: at,
            previous: at,
            velocity: Vec3::ZERO,
            fuse: 80,
            on_ground: false,
            fall_distance: 0.0,
            stuck: Vec3::ZERO,
            in_water: false,
            owner: None,
            guest: None,
            power: 4.0,
            used_portal: false,
            block_state: None,
        };
        let mut tops = Vec::new();
        let mut tnt = primed();
        for _ in 0..30 {
            tops.extend(
                tnt.tick(
                    &world,
                    &collision,
                    &assets,
                    &facts,
                    &fluids,
                    &crate::game::test_server_load()
                        .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
                    None,
                    None,
                )
                .unwrap(),
            );
        }
        assert!(!tops.is_empty(), "it reaches the top of the column");
        assert!(
            tops.iter().all(|p| *p == BlockPos::new(20, 8, 20)),
            "only the surface block, got {tops:?}"
        );
        // Water above the top block: it is no longer the surface.
        world.set(20, 9, 20, water).unwrap();
        let mut tnt = primed();
        for _ in 0..10 {
            assert!(
                tnt.tick(
                    &world,
                    &collision,
                    &assets,
                    &facts,
                    &fluids,
                    &crate::game::test_server_load()
                        .loop_context(horizon_world::native_load_context::LoopSide::Server, []),
                    None,
                    None,
                )
                .unwrap()
                .is_empty()
            );
        }
    }

    /// A server's game on the prepared resources with the chunk at the origin
    /// loaded, as `native_machines`' tests make one; None without them.
    fn server_game<'a>(
        resources: &'a mut Option<std::sync::Arc<crate::game::Resources>>,
    ) -> Option<Box<Game<'a>>> {
        use crate::game::*;
        let root = std::env::var_os("HORIZON_TEST_RESOURCES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.local/horizon-client")
                    .join(horizon_core::VANILLA_VERSION)
            });
        if !root.join("movement-properties.nbt").exists() {
            return None;
        }
        let settings = Settings::default();
        let loaded = load_resources(
            horizon_assets::resource_source::ResourceRoot::directory(root.clone()),
            Vec::new(),
            None,
            &root,
            &settings,
            std::time::Instant::now(),
            false,
            execution_role::ExecutionRole::IntegratedServer,
            &Progress::new(),
            &mut |_, _| unreachable!(),
        )
        .unwrap();
        let mut options = Options::parse(std::iter::empty()).unwrap().unwrap();
        options.resources = root.clone();
        options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
        let res = resources.insert(loaded.resources);
        // Keep nested fixture helpers from copying the large Game value
        // through several test-thread stack frames.
        let mut game = Box::new(
            Game::new(
                res,
                loaded.pack,
                loaded.gui.unwrap(),
                options,
                settings,
                Audio::silent(&horizon_assets::resource_source::ResourceSource::directory(
                    root.clone(),
                )),
                None,
            )
            .unwrap(),
        );
        game.options.dedicated = Some(Vec::new());
        // Entity ticking waits for every chunk within 2 columns
        // (`ChunkMap.prepareEntityTickingChunk`).
        for z in -2..=2 {
            for x in -2..=2 {
                game.world.chunks.insert(
                    (x, z),
                    std::sync::Arc::new(horizon_client::chunk::Chunk::empty(x, z)),
                );
            }
        }
        game.streaming.forced.insert((0, 0));
        Some(game)
    }

    /// #13201: a dispensed potion or bottle is a level entity
    /// (`ProjectileDispenseBehavior` → `Projectile.spawnProjectileUsingShoot`
    /// → `level.addFreshEntity`), so selectors, `/data get` and `/kill` find
    /// it while it flies.
    #[test]
    #[ignore = "daily"]
    fn h13201_a_dispensed_potion_is_a_level_entity() {
        let mut resources = None;
        let Some(mut game) = server_game(&mut resources) else {
            return;
        };
        // An operator's commands.
        game.ui.registries.permission = 4;
        use crate::game::commands::Target;
        use horizon_core::nbt::Tag;
        for kind in ["splash_potion", "lingering_potion", "experience_bottle"] {
            let stack = ItemStack::new(&format!("minecraft:{kind}"), 1);
            // The dispenser at (8, 100, 8) facing south.
            game.shoot_projectile_item(
                Vec3::new(8.5, 100.2, 9.2),
                [0.0, 0.1, 1.0],
                &stack,
                1.1,
                6.0,
            );
            let id = game.creatures.projectiles.last().unwrap().id;
            let selector = format!("@e[type=minecraft:{kind},x=8.5,y=100,z=8.5,distance=..12]");
            // Found as shot and again after it flew a tick.
            for _ in 0..2 {
                let found = game.run_command(&format!("execute if entity {selector}"));
                assert!(found, "{kind}");
                assert_eq!(game.level_entity(id as i32), Some(Target::Projectile(id)));
                let saved = game.command_target_nbt(Target::Projectile(id)).unwrap();
                let id_tag = Tag::String(format!("minecraft:{kind}").as_str().into());
                assert_eq!(saved.get("id"), Some(&id_tag));
                assert!(saved.get("Item").is_some() && saved.get("Motion").is_some());
                game.tick_creature_entities().unwrap();
            }
            assert!(game.run_command(&format!("kill {selector}")), "{kind}");
            assert!(!game.creatures.projectiles.iter().any(|p| p.id == id));
        }
    }

    /// #10063: TNT lit between level ticks (flint and steel, a command) has its
    /// first tick in the next level tick, so its fuse reads 79 after it, and it
    /// explodes on the 80th (`PrimedTnt.tick`). Horizon held every TNT that
    /// joined during a tick back one more: the late pass compared its join
    /// against an `announced` already raised past it.
    #[test]
    #[ignore = "daily"]
    fn lit_tnt_ticks_on_the_next_level_tick_and_explodes_on_the_80th() {
        let mut resources = None;
        let Some(mut game) = server_game(&mut resources) else {
            return;
        };
        game.add_primed_tnt(BlockPos::new(8, 64, 8), 0.0, 80, None, None);
        // Hang it in the empty chunk, so it neither falls out nor lands.
        game.tnts[0].no_gravity = true;
        game.tnts[0].velocity = Vec3::ZERO;
        game.tick_world(true).unwrap();
        assert_eq!(game.tnts.len(), 1);
        assert_eq!(
            game.tnts[0].fuse, 79,
            "its first tick is the next level tick"
        );
        let mut exploded_on = None;
        for tick in 2..=90 {
            game.tick_world(true).unwrap();
            if game.tnts.is_empty() {
                exploded_on = Some(tick);
                break;
            }
        }
        assert_eq!(exploded_on, Some(80), "explodes on the 80th tick");
    }

    #[test]
    #[ignore = "daily"]
    fn silent_tnt_keeps_the_blast_without_its_sound() {
        on_big_stack(|| {
            let mut resources = None;
            let Some(mut game) = source_silence_game(&mut resources) else {
                return;
            };
            let mut rows = Vec::new();
            for silent in [false, true, false] {
                let glass = game
                    .pack
                    .assets
                    .registry
                    .default_state("minecraft:glass")
                    .unwrap();
                game.world.set(8, 64, 8, glass).unwrap();
                game.audio.heard.clear();
                game.add_primed_tnt(BlockPos::new(8, 64, 8), 0.0, 1, None, None);
                game.tnts[0].no_gravity = true;
                game.tnts[0].velocity = Vec3::ZERO;
                let id = game.tnts[0].id;
                set_silent(&mut game, id, silent);
                let before = particle_count(&game);
                game.tick_one_tnt(0, &[]).unwrap();
                rows.push(format!(
                    "explosion {silent} {} {}",
                    particle_count(&game) > before,
                    sound_count(&game, "minecraft:entity.generic.explode") != 0
                ));
                assert!(game.tnts.is_empty(), "the fuse still expires");
                assert!(
                    game.res.facts().is_air(game.world.block(8, 64, 8)),
                    "silence keeps block destruction"
                );
                assert!(particle_count(&game) > before, "the blast remains visible");
                assert_eq!(
                    sound_count(&game, "minecraft:entity.generic.explode"),
                    u32::from(!silent),
                    "direct source Silent={silent}"
                );
                game.audio.heard.clear();
                game.server_explode(
                    [8.5, 64.0, 8.5],
                    0.0,
                    super::super::explosion::BlockInteraction::Keep,
                    false,
                )
                .unwrap();
                assert_eq!(
                    game.audio.heard.get("minecraft:entity.generic.explode"),
                    Some(&1),
                    "a source-free blast stays audible"
                );
            }
            write_silence_output("explosion", &rows);
        });
    }

    #[test]
    #[ignore = "daily"]
    fn silent_potions_keep_the_splash_without_its_sound() {
        on_big_stack(|| {
            use horizon_client::projectiles::{Hit, Projectile, ProjectileKind};
            let mut resources = None;
            let Some(mut game) = source_silence_game(&mut resources) else {
                return;
            };
            let mut rows = Vec::new();
            for kind in ["splash_potion", "lingering_potion"] {
                for potion in ["awkward", "swiftness", "healing"] {
                    for silent in [false, true] {
                        game.audio.heard.clear();
                        let stack = ItemStack::new(&format!("minecraft:{kind}"), 1)
                            .with_potion(&format!("minecraft:{potion}"));
                        let mut projectile = Projectile::new(
                            ProjectileKind::potion(stack),
                            Vec3::new(8.5, 64.0, 8.5),
                            None,
                        );
                        projectile.id = game.take_entity_id();
                        set_silent(&mut game, projectile.id, silent);
                        let before = particle_count(&game);
                        let clouds = game.breath_clouds.len();
                        game.projectile_hit(
                            &projectile,
                            Hit::Block {
                                pos: [8, 63, 8],
                                at: projectile.position,
                                face: [0, 1, 0],
                            },
                        )
                        .unwrap();
                        rows.push(format!(
                            "{kind} {potion} {silent} {} {}",
                            particle_count(&game) > before,
                            sound_count(&game, "minecraft:entity.splash_potion.break") != 0
                        ));
                        assert!(
                            particle_count(&game) > before,
                            "{kind} {potion} Silent={silent}: visible splash"
                        );
                        assert_eq!(
                            sound_count(&game, "minecraft:entity.splash_potion.break"),
                            u32::from(!silent),
                            "{kind} {potion} Silent={silent}"
                        );
                        assert_eq!(
                            game.breath_clouds.len() - clouds,
                            usize::from(kind == "lingering_potion" && potion != "awkward"),
                            "silence leaves the lingering cloud intact"
                        );
                    }
                }
            }
            write_silence_output("potions", &rows);
        });
    }

    #[test]
    #[ignore = "daily"]
    fn silent_creeper_keeps_the_blast_after_its_source_is_removed() {
        on_big_stack(|| {
            let mut resources = None;
            let Some(mut game) = source_silence_game(&mut resources) else {
                return;
            };
            for silent in [false, true, false] {
                let id = game
                    .spawn_mob(
                        "minecraft:creeper",
                        [8.5, 64.0, 8.5],
                        true,
                        super::super::creatures::SpawnSite::Plain,
                    )
                    .unwrap();
                let mob = game.mobs.iter_mut().find(|m| m.id == id).unwrap();
                mob.silent = silent;
                mob.swell = mob.max_swell;
                mob.extra.flag = true;
                let mut events = Vec::new();
                horizon_client::mobs::hostile::creeper_tick(mob, &mut events);
                assert!(mob.removed);
                game.mobs.retain(|m| m.id != id);
                game.audio.heard.clear();
                let particles = particle_count(&game);
                game.handle_mob_events(events).unwrap();
                assert!(particle_count(&game) > particles);
                assert_eq!(
                    sound_count(&game, "minecraft:entity.generic.explode"),
                    u32::from(!silent)
                );
            }
        });
    }

    #[test]
    #[ignore = "daily"]
    fn silent_launched_potions_and_bottles_keep_their_impact() {
        on_big_stack(|| {
            let mut resources = None;
            let Some(mut game) = source_silence_game(&mut resources) else {
                return;
            };
            let stone = game
                .pack
                .assets
                .registry
                .default_state("minecraft:stone")
                .unwrap();
            game.world.set(8, 63, 8, stone).unwrap();
            for kind in ["splash_potion", "lingering_potion", "experience_bottle"] {
                for silent in [false, true, false] {
                    let mut shot = crate::game::potions::thrown_projectile(
                        ItemStack::new(&format!("minecraft:{kind}"), 1)
                            .with_potion("minecraft:swiftness"),
                        Vec3::new(8.5, 64.1, 8.5),
                        false,
                    );
                    shot.velocity = Vec3::new(0.0, -1.0, 0.0);
                    game.add_projectile(shot);
                    let id = game.creatures.projectiles.last().unwrap().id;
                    set_silent(&mut game, id, silent);
                    game.audio.heard.clear();
                    let particles = particle_count(&game);
                    let clouds = game.breath_clouds.len();
                    let xp: u32 = game.orbs.iter().map(|o| o.points() * o.count).sum();
                    game.tick_creature_entities().unwrap();
                    assert!(!game.creatures.projectiles.iter().any(|p| p.id == id));
                    assert!(particle_count(&game) > particles, "{kind} keeps its splash");
                    assert_eq!(
                        sound_count(&game, "minecraft:entity.splash_potion.break"),
                        u32::from(!silent),
                        "{kind} Silent={silent}"
                    );
                    assert_eq!(
                        game.breath_clouds.len() - clouds,
                        usize::from(kind == "lingering_potion")
                    );
                    let gained = game.orbs.iter().map(|o| o.points() * o.count).sum::<u32>() - xp;
                    if kind == "experience_bottle" {
                        assert!((3..=11).contains(&gained), "silence keeps the experience");
                    }
                }
            }
        });
    }

    #[test]
    #[ignore = "daily"]
    fn silent_bottles_preserve_xp_and_the_server_random_stream() {
        on_big_stack(|| {
            use horizon_client::projectiles::{Hit, Projectile, ProjectileKind};
            let mut resources = None;
            let Some(mut game) = source_silence_game(&mut resources) else {
                return;
            };
            let mut rows = Vec::new();
            for seed in [0, 1, -1, 42, i64::MIN, i64::MAX] {
                let mut audible = None;
                for silent in [false, true] {
                    game.world.random.set_seed(seed);
                    game.orbs.clear();
                    let mut projectile = Projectile::new(
                        ProjectileKind::ExperienceBottle,
                        Vec3::new(8.5, 64.0, 8.5),
                        None,
                    );
                    projectile.id = game.take_entity_id();
                    set_silent(&mut game, projectile.id, silent);
                    game.projectile_hit(
                        &projectile,
                        Hit::Block {
                            pos: [8, 63, 8],
                            at: projectile.position,
                            face: [0, 1, 0],
                        },
                    )
                    .unwrap();
                    let xp: u32 = game.orbs.iter().map(|o| o.points() * o.count).sum();
                    let next = game.world.random.next_long();
                    assert!((3..=11).contains(&xp));
                    if let Some((audible_xp, audible_next)) = audible {
                        assert_eq!(
                            (xp, next),
                            (audible_xp, audible_next),
                            "Silent must not change XP or level RNG"
                        );
                        rows.push(format!(
                            "bottle_rng {seed} {} {}",
                            xp == audible_xp,
                            next == audible_next
                        ));
                    } else {
                        audible = Some((xp, next));
                    }
                }
            }
            write_silence_output("bottles", &rows);
        });
    }

    fn write_silence_output(name: &str, rows: &[String]) {
        if let Some(root) = std::env::var_os("HORIZON_SOURCE_SILENCE_OUTPUT") {
            std::fs::write(
                std::path::Path::new(&root).join(format!("{name}.txt")),
                rows.join("\n") + "\n",
            )
            .unwrap();
        }
    }

    fn set_silent(game: &mut Game<'_>, id: u32, silent: bool) {
        game.remember_tags(
            id,
            &horizon_core::nbt::Tag::Compound(
                [(
                    "Silent".into(),
                    horizon_core::nbt::Tag::Byte(i8::from(silent)),
                )]
                .into_iter()
                .collect(),
            ),
        );
    }

    fn sound_count(game: &Game<'_>, event: &str) -> u32 {
        game.audio.heard.get(event).copied().unwrap_or(0)
    }

    /// Runs `test` on a thread with an 8 MiB stack. A Game's explosion and potion-impact paths
    /// need more than the 2 MiB test thread in a Windows debug build, where those tests
    /// overflowed it (4 MiB is enough).
    fn on_big_stack(test: impl FnOnce() + Send + 'static) {
        let thread = std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(test)
            .unwrap();
        if let Err(panic) = thread.join() {
            std::panic::resume_unwind(panic);
        }
    }

    fn source_silence_game(
        resources: &mut Option<std::sync::Arc<crate::game::Resources>>,
    ) -> Option<Box<Game<'_>>> {
        let mut game = server_game(resources)?;
        // Observe the server's real emission requests without a camera or render tick.
        game.particles.requested = Some(Vec::new());
        Some(game)
    }

    fn particle_count(game: &Game<'_>) -> usize {
        game.particles.requested.as_ref().unwrap().len()
    }
}

