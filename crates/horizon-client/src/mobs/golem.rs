//! Golems: iron golems (fighting monsters, the heavy swing that throws its
//! target up, cracks as they weaken, iron repairs and poppies for villagers)
//! and snow golems (snowballs at monsters, the snow trail, melting).
use super::{
    Mob, MobEvent, MobWorld, Species, Who,
    anim::{Poses, State},
    goals::{
        Cx, Goal, HurtByTarget, LOOK, LookAtPlayer, MOVE, MeleeAttack, NearestTarget, Prey,
        RandomLookAround, Stroll, goal_clone, reduced,
    },
    villager_brain::{
        closest_section, occupied_pois_in_range, others_tickets, sections_to_village,
        village_sections,
    },
};
use crate::projectiles::{Projectile, ProjectileKind};
use horizon_core::{geometry::Vec3, random::RandomSource};

/// `Enemy` monsters an iron golem goes after (never creepers).
pub(super) fn golem_prey(s: &super::Seen) -> bool {
    s.hostile && s.species != Species::Creeper
}
/// `ResetUniversalAngerTargetGoal` with `alertOthersOfSameType` false (the
/// iron golem's): with the `universal_anger` rule on, a golem whose latest
/// attacker is a player, hit after the one it last handled, forgets its
/// target and starts its anger timer over.
#[derive(Clone, Debug, Default)]
pub struct ResetUniversalAnger {
    /// `lastHurtByPlayerTimestamp`.
    timestamp: i32,
}
impl Goal for ResetUniversalAnger {
    goal_clone!();
    fn name(&self) -> &'static str {
        "ResetUniversalAngerTargetGoal"
    }
    fn flags(&self) -> u8 {
        0
    }
    /// The rule and `wasHurtByPlayer`.
    fn can_use(&mut self, m: &mut Mob, cx: &mut Cx) -> bool {
        cx.w.universal_anger
            && m.ai.last_hurt_by == Some(Who::Player)
            && m.ai.last_hurt_by_time > self.timestamp
    }
    /// `NeutralMob.forgetCurrentTargetAndRefreshUniversalAnger`:
    /// `stopBeingAngry`, then `startPersistentAngerTimer`.
    fn start(&mut self, m: &mut Mob, cx: &mut Cx) {
        self.timestamp = m.ai.last_hurt_by_time;
        // setLastHurtByMob(null) also stamps the time.
        m.ai.forget_hurt_by(m.age as i32);
        m.set_ai_target(cx.w, None);
        m.extra.angry_at = None;
        // `TimeUtil.rangeOfSeconds(20, 39)`.
        m.extra.anger = 400 + m.random.next_int_bound(381).unwrap_or(0);
    }
}
/// `IronGolem.registerGoals`.
pub fn register_iron(m: &mut Mob) {
    let g = &mut m.ai.goals;
    g.add(1, MeleeAttack::new(1.0, true));
    g.add(
        2,
        MoveTowardsTarget {
            speed: 0.9,
            within: 32.0,
            wanted: [0.0; 3],
        },
    );
    let mut back = Stroll::new(0.6)
        .interval(10)
        .named("MoveBackToVillageGoal")
        .gate(outside_village)
        .position(back_to_village_position);
    back.check_no_action = false;
    g.add(2, back);
    let mut stroll = Stroll::new(0.6)
        .interval(240)
        .named("GolemRandomStrollInVillageGoal")
        .position(village_stroll_position);
    stroll.check_no_action = false;
    g.add(4, stroll);
    g.add(
        5,
        OfferFlower {
            ticks: 0,
            villager: None,
        },
    );
    g.add(7, LookAtPlayer::new(6.0));
    g.add(8, RandomLookAround::default());
    m.ai.targets.add(1, DefendVillage);
    m.ai.targets.add(2, HurtByTarget::new());
    m.ai.targets.add(
        3,
        NearestTarget::player(true)
            .interval(10)
            .when(super::tame::angry_at_player),
    );
    m.ai.targets.add(
        3,
        NearestTarget::new(Prey::Filter(golem_prey), false).interval(5),
    );
    m.ai.targets.add(4, ResetUniversalAnger::default());
}
/// `SectionPos.of`: the section a position is in.
fn section_of(p: Vec3) -> [i32; 3] {
    [
        (p.x.floor() as i32) >> 4,
        (p.y.floor() as i32) >> 4,
        (p.z.floor() as i32) >> 4,
    ]
}
/// `SectionPos.center` as `Vec3.atBottomCenterOf` reads it.
fn section_center(s: [i32; 3]) -> [f64; 3] {
    [
        f64::from(s[0] * 16 + 8) + 0.5,
        f64::from(s[1] * 16 + 8),
        f64::from(s[2] * 16 + 8) + 0.5,
    ]
}
/// `MoveBackToVillageGoal.canUse`: only a golem outside the village
/// (`ServerLevel.isVillage` at its feet, at most 1 section from a village
/// section) goes back to it.
fn outside_village(m: &Mob, w: &MobWorld) -> bool {
    sections_to_village(&village_sections(m, w), section_of(m.position)) > 1
}
/// `MoveBackToVillageGoal.getPosition`: toward the section within 2 that
/// is closest to a village, a quarter turn either side; none when the
/// golem's own section already is.
fn back_to_village_position(m: &mut Mob, cx: &mut Cx) -> Option<[f64; 3]> {
    let villages = village_sections(m, cx.w);
    let here = section_of(m.position);
    let best = closest_section(&villages, here, 2);
    if best == here {
        return None;
    }
    m.default_random_pos_towards(
        cx.w,
        10,
        7,
        section_center(best),
        f64::from(std::f32::consts::FRAC_PI_2),
    )
}
/// `GolemRandomStrollInVillageGoal.getPosition`: now and then anywhere
/// (3 in 10); else toward a villager who wants a golem or toward a spot in
/// a village section (7 in 10 the villager first), and anywhere if neither
/// is found. The picks draw from the level's random.
fn village_stroll_position(m: &mut Mob, cx: &mut Cx) -> Option<[f64; 3]> {
    if cx.level.random().next_float() < 0.3 {
        return m.land_random_pos(cx.w, 10, 7);
    }
    let target = if cx.level.random().next_float() < 0.7 {
        towards_villager_who_wants_golem(m, cx).or_else(|| towards_poi(m, cx))
    } else {
        towards_poi(m, cx).or_else(|| towards_villager_who_wants_golem(m, cx))
    };
    target.or_else(|| m.land_random_pos(cx.w, 10, 7))
}
/// `GolemRandomStrollInVillageGoal.getPositionTowardsVillagerWhoWantsGolem`:
/// one of the villagers within 32 blocks that want a golem, picked from
/// the level's random.
fn towards_villager_who_wants_golem(m: &mut Mob, cx: &mut Cx) -> Option<[f64; 3]> {
    let area = m.bounds().inflate(Vec3::new(32.0, 32.0, 32.0));
    let now = cx.w.game_time;
    let villagers: Vec<Vec3> =
        cx.w.others_near(area)
            .filter(|s| {
                s.species == Species::Villager
                    && s.bounds.intersects(area)
                    && s.villager.as_ref().is_some_and(|v| v.wants_golem(now))
            })
            .map(|s| s.position)
            .collect();
    if villagers.is_empty() {
        return None;
    }
    let at = villagers[cx
        .level
        .random()
        .next_int_bound(villagers.len() as i32)
        .unwrap_or(0) as usize];
    m.land_random_pos_towards(cx.w, 10, 7, [at.x, at.y, at.z])
}
/// `GolemRandomStrollInVillageGoal.getPositionTowardsPoi`: a taken point of
/// interest within 8 blocks of the centre of a random village section
/// (`getRandomVillageSection`, `getRandomPoiWithinSection`) among those
/// within 2 sections of the golem.
fn towards_poi(m: &mut Mob, cx: &mut Cx) -> Option<[f64; 3]> {
    let villages = village_sections(m, cx.w);
    let here = section_of(m.position);
    let mut sections = Vec::new();
    for z in here[2] - 2..=here[2] + 2 {
        for y in here[1] - 2..=here[1] + 2 {
            for x in here[0] - 2..=here[0] + 2 {
                if sections_to_village(&villages, [x, y, z]) == 0 {
                    sections.push([x, y, z]);
                }
            }
        }
    }
    if sections.is_empty() {
        return None;
    }
    let s = sections[cx
        .level
        .random()
        .next_int_bound(sections.len() as i32)
        .unwrap_or(0) as usize];
    let taken = others_tickets(m, cx.w);
    let pois = occupied_pois_in_range(
        cx.w,
        &taken,
        [s[0] * 16 + 8, s[1] * 16 + 8, s[2] * 16 + 8],
        8,
    );
    if pois.is_empty() {
        return None;
    }
    let p = pois[cx
        .level
        .random()
        .next_int_bound(pois.len() as i32)
        .unwrap_or(0) as usize];
    m.land_random_pos_towards(
        cx.w,
        10,
        7,
        [
            f64::from(p[0]) + 0.5,
            f64::from(p[1]),
            f64::from(p[2]) + 0.5,
        ],
    )
}
/// `DefendVillageTargetGoal`: a player that a villager nearby has no
/// good word for (reputation of -100 or worse) is attacked on sight.
#[derive(Clone, Debug)]
struct DefendVillage;
impl Goal for DefendVillage {
    goal_clone!();
    fn flags(&self) -> u8 {
        super::goals::TARGET
    }
    fn can_use(&mut self, m: &mut Mob, cx: &mut Cx) -> bool {
        let Some(p) = cx.w.selected_player() else {
            return false;
        };
        if !p.alive || p.creative || p.spectator || m.spares_players(cx.w) {
            return false;
        }
        // The box around the golem: 10 across, 8 up and down.
        let b = m.bounds().inflate(Vec3::new(10.0, 8.0, 10.0));
        let range = (64.0 * p.visibility_percent(m.species())).max(2.0);
        if !b.intersects(p.bounds) || m.position.distance_squared(p.position) > range * range {
            return false;
        }
        // A position inside `b` puts the box's bottom face there (one block
        // wider, as the box test is strict).
        let near = b.inflate(Vec3::new(1.0, 1.0, 1.0));
        // Villager.getPlayerReputation of the player this golem sees: the
        // villager's gossips about that player's own UUID. The villagers come
        // through the same `attackTargeting` (`forCombat().range(64)`), so the
        // golem must see them too.
        let bad = cx.w.others_near(near).any(|s| {
            s.species == Species::Villager
                && s.alive
                && s.villager
                    .as_ref()
                    .is_some_and(|v| v.gossips.reputation(p.uuid) <= -100)
                && b.contains(s.position)
                && s.position.distance_squared(m.position) <= 64.0 * 64.0
                && m.sees(cx.w, Who::Mob(s.id))
        });
        bad && m.sees(cx.w, Who::Player)
    }
    fn can_continue(&mut self, m: &mut Mob, cx: &mut Cx) -> bool {
        let spares = m.spares_players(cx.w);
        m.target_info(cx.w).is_some_and(|t| {
            t.alive
                && !(t.is_player && (t.creative || spares))
                && m.position.distance_squared(t.position) <= 64.0 * 64.0
        })
    }
    fn start(&mut self, m: &mut Mob, cx: &mut Cx) {
        m.set_ai_target(cx.w, Some(Who::Player));
    }
    fn stop(&mut self, m: &mut Mob, cx: &mut Cx) {
        m.set_ai_target(cx.w, None);
    }
}
/// `MoveTowardsTargetGoal`: close in on a target within range.
#[derive(Clone, Debug)]
struct MoveTowardsTarget {
    speed: f64,
    within: f64,
    /// The spot `canUse` picked, which `start` walks to.
    wanted: [f64; 3],
}
impl Goal for MoveTowardsTarget {
    goal_clone!();
    fn flags(&self) -> u8 {
        MOVE
    }
    fn can_use(&mut self, m: &mut Mob, cx: &mut Cx) -> bool {
        let Some(t) = m.ai.target.and_then(|t| cx.w.target_info(t)) else {
            return false;
        };
        if m.distance_sqr(t.position) > self.within * self.within {
            return false;
        }
        // MoveTowardsTargetGoal.canUse: a spot up to 16 blocks out and 7 up or
        // down, within a quarter turn of the target's own position.
        let Some(p) = m.default_random_pos_towards(
            cx.w,
            16,
            7,
            [t.position.x, t.position.y, t.position.z],
            std::f64::consts::FRAC_PI_2,
        ) else {
            return false;
        };
        self.wanted = p;
        true
    }
    fn start(&mut self, m: &mut Mob, cx: &mut Cx) {
        // MoveTowardsTargetGoal.start: `PathNavigation.moveTo(x, y, z, speed)`.
        m.nav_move_to(cx.w, self.wanted, self.speed);
    }
    fn can_continue(&mut self, m: &mut Mob, cx: &mut Cx) -> bool {
        !m.ai.nav.is_done()
            && m.ai
                .target
                .and_then(|t| cx.w.target_info(t))
                .is_some_and(|t| t.alive && m.distance_sqr(t.position) < self.within * self.within)
    }
    fn stop(&mut self, m: &mut Mob, _: &mut Cx) {
        m.nav_stop();
    }
}
impl Mob {
    /// `IronGolem.mobInteract`: the repair sound's pitch comes from the
    /// golem's own random, not the level's.
    pub fn golem_repair_pitch(&mut self) -> f32 {
        1.0 + (self.random.next_float() - self.random.next_float()) * 0.2
    }
}
/// `Level.isBrightOutside`: a fixed-time dimension (the End) is never bright.
fn bright_outside(w: &MobWorld) -> bool {
    w.daylight && !w.dimension_type.has_fixed_time
}
/// `OfferFlowerGoal.getNearestEntity`: the nearest of
/// #candidate_for_iron_golem_gift (villagers and copper golems) in the golem's
/// box inflated by (6, 2, 6) that passes `forNonCombat().range(6.0)`: within
/// six blocks and in sight.
fn gift_candidate(m: &mut Mob, w: &MobWorld) -> Option<u32> {
    let area = m.bounds().inflate(Vec3::new(6.0, 2.0, 6.0));
    let mut best: Option<(f64, u32)> = None;
    for s in w.others_near(area) {
        if !matches!(s.species, Species::Villager | Species::CopperGolem)
            || !s.alive
            || !area.intersects(s.bounds)
        {
            continue;
        }
        let d = s.position.distance_squared(m.position);
        if d > 36.0 || best.is_some_and(|(b, _)| d >= b) || !m.sees(w, Who::Mob(s.id)) {
            continue;
        }
        best = Some((d, s.id));
    }
    best.map(|(_, id)| id)
}
/// `OfferFlowerGoal`: by day, now and then, hold out a poppy to a villager.
#[derive(Clone, Debug)]
struct OfferFlower {
    ticks: i32,
    villager: Option<u32>,
}
impl Goal for OfferFlower {
    goal_clone!();
    fn flags(&self) -> u8 {
        MOVE | LOOK
    }
    fn can_use(&mut self, m: &mut Mob, cx: &mut Cx) -> bool {
        if !bright_outside(cx.w) || m.random.next_int_bound(8000).unwrap_or(1) != 0 {
            return false;
        }
        self.villager = gift_candidate(m, cx.w);
        self.villager.is_some()
    }
    fn can_continue(&mut self, _: &mut Mob, _: &mut Cx) -> bool {
        self.ticks > 0
    }
    fn start(&mut self, m: &mut Mob, cx: &mut Cx) {
        // adjustedTickDelay(400): the goal ticks every other game tick.
        self.ticks = reduced(400);
        m.extra.counter = 400;
        // IronGolem.offerFlower(true): entity event 11.
        entity_event(m, 11, cx);
    }
    fn stop(&mut self, m: &mut Mob, cx: &mut Cx) {
        m.extra.counter = 0;
        // IronGolem.offerFlower(false): entity event 34.
        entity_event(m, 34, cx);
        // A copper golem the offer ran out beside takes the poppy on its
        // antenna (#accepts_iron_golem_gift) when it has none.
        if self.ticks == 0
            && let Some(v) = self.villager.and_then(|v| cx.w.seen(v))
            && v.species == Species::CopperGolem
        {
            let b = m.bounds();
            let (lo, hi) = (b.min_position(), b.max_position());
            let (vlo, vhi) = (v.bounds.min_position(), v.bounds.max_position());
            if lo.x - 6.0 < vhi.x
                && hi.x + 6.0 > vlo.x
                && lo.y - 2.0 < vhi.y
                && hi.y + 2.0 > vlo.y
                && lo.z - 6.0 < vhi.z
                && hi.z + 6.0 > vlo.z
            {
                cx.events.push(MobEvent::Gift {
                    target: v.id,
                    item: "minecraft:poppy",
                });
            }
        }
        self.villager = None;
    }
    fn tick(&mut self, m: &mut Mob, cx: &mut Cx) {
        if let Some(v) = self.villager.and_then(|v| cx.w.seen(v)) {
            m.look_at_speed([v.position.x, v.eye_y, v.position.z], 30.0, 30.0);
        }
        self.ticks -= 1;
    }
}
/// `IronGolem.doHurtTarget`: half to one and a half times the damage, and
/// the target is thrown upward.
pub fn iron_hurt_target(m: &mut Mob, who: Who, cx: &mut Cx) {
    m.extra.anim_ticks = 10;
    entity_event(m, 4, cx);
    let attack = m.attrs.attack_damage;
    let amount = if attack as i32 > 0 {
        attack / 2.0 + m.random.next_int_bound(attack as i32).unwrap_or(0) as f32
    } else {
        attack
    };
    let from = [m.position.x, m.position.y, m.position.z];
    // The hit, then the toss only if it landed (game/creatures.rs).
    cx.events
        .push(cx.w.route_player_event(MobEvent::IronGolemHit {
            target: who,
            amount,
            source: super::Damage::mob(m.id, from),
        }));
    cx.events.push(MobEvent::Sound(
        "entity.iron_golem.attack",
        m.center(),
        1.0,
        1.0,
    ));
}
/// `Level.broadcastEntityEvent` for an iron golem (guests run `client_event`).
fn entity_event(m: &Mob, event: i8, cx: &mut Cx) {
    cx.events.push(MobEvent::EntityEvent {
        mob: m.id,
        event,
        at: [m.position.x, m.position.y, m.position.z],
    });
}
/// `IronGolem.handleEntityEvent` on a client: 4 the swing, 11 and 34 the
/// poppy offer starting and stopping.
pub fn client_event(m: &mut Mob, event: u8) {
    match event {
        4 => m.extra.anim_ticks = 10,
        11 => m.extra.counter = 400,
        34 => m.extra.counter = 0,
        _ => {}
    }
}
/// The swing and offer clocks of `IronGolem.aiStep` on a client.
pub fn client_tick(m: &mut Mob) {
    if m.extra.anim_ticks > 0 {
        m.extra.anim_ticks -= 1;
    }
    if m.extra.counter > 0 {
        m.extra.counter -= 1;
    }
}
/// `IronGolem.aiStep` timers and anger: `updatePersistentAnger(level, true)`,
/// as a wolf's, so any target (a monster too) restarts the anger timer with a
/// draw of the golem's random every tick it is held.
pub fn iron_ai_step(m: &mut Mob, w: &MobWorld) {
    if m.extra.anim_ticks > 0 {
        m.extra.anim_ticks -= 1;
    }
    if m.extra.counter > 0 {
        m.extra.counter -= 1;
    }
    super::tame::update_persistent_anger(m, w);
}
/// `Crackiness.GOLEM` texture for the health left.
pub fn crackiness(m: &Mob) -> Option<&'static str> {
    let f = m.health / m.attrs.max_health;
    if f < 0.25 {
        Some("entity/iron_golem/iron_golem_crackiness_high")
    } else if f < 0.5 {
        Some("entity/iron_golem/iron_golem_crackiness_medium")
    } else if f < 0.75 {
        Some("entity/iron_golem/iron_golem_crackiness_low")
    } else {
        None
    }
}
fn triangle_wave(x: f32, period: f32) -> f32 {
    ((x % period) - period * 0.5).abs() / (period * 0.5) * 2.0 - 1.0
}
/// `IronGolemModel.setupAnim`.
pub fn iron_anim(m: &Mob, s: &State, p: &mut Poses) {
    let attack = if m.extra.anim_ticks > 0 {
        m.extra.anim_ticks as f32 - s.partial
    } else {
        0.0
    };
    let (pos, speed) = (s.pos, s.speed);
    if attack > 0.0 {
        p.xrot("right_arm", -2.0 + 1.5 * triangle_wave(attack, 10.0));
        p.xrot("left_arm", -2.0 + 1.5 * triangle_wave(attack, 10.0));
    } else if m.extra.counter > 0 {
        p.xrot(
            "right_arm",
            -0.8 + 0.025 * triangle_wave(m.extra.counter as f32, 70.0),
        );
        p.xrot("left_arm", 0.0);
    } else {
        p.xrot("right_arm", (-0.2 + 1.5 * triangle_wave(pos, 13.0)) * speed);
        p.xrot("left_arm", (-0.2 - 1.5 * triangle_wave(pos, 13.0)) * speed);
    }
    p.yrot("head", s.y_rot.to_radians());
    p.xrot("head", s.x_rot.to_radians());
    p.xrot("right_leg", -1.5 * triangle_wave(pos, 13.0) * speed);
    p.xrot("left_leg", 1.5 * triangle_wave(pos, 13.0) * speed);
    p.yrot("right_leg", 0.0);
    p.yrot("left_leg", 0.0);
}

pub fn register_snow(m: &mut Mob) {
    // `new WaterAvoidingRandomStrollGoal(this, 1.0, 1.0000001E-5F)`: the probability of a plain
    // stroll is the constructor's third argument, not the default 0.001.
    let mut stroll = Stroll::avoiding_water(1.0);
    stroll.water_avoiding = Some(1.000_000_1e-5);
    let g = &mut m.ai.goals;
    g.add(
        1,
        super::witch::RangedAttack::new(1.25, 20, 20, 10.0, snowball_attack),
    );
    g.add(2, stroll);
    g.add(3, LookAtPlayer::new(6.0));
    g.add(4, RandomLookAround::default());
    m.ai.targets.add(
        1,
        NearestTarget::new(Prey::Filter(|s| s.hostile), true).interval(10),
    );
}
/// `SnowGolem.performRangedAttack`.
fn snowball_attack(m: &mut Mob, who: Who, _power: f32, cx: &mut Cx) {
    let Some(t) = cx.w.target_info(who) else {
        return;
    };
    // ThrowableItemProjectile starts at getEyeY() - 0.1F; the aim uses 1.1F
    // and 0.2F: all floats widened.
    let start = Vec3::new(m.position.x, m.eye_y() - f64::from(0.1_f32), m.position.z);
    let xd = t.position.x - m.position.x;
    let yd = t.eye_y - f64::from(1.1_f32);
    let zd = t.position.z - m.position.z;
    let yo = (xd * xd + zd * zd).sqrt() * f64::from(0.2_f32);
    let mut p = Projectile::new(ProjectileKind::Snowball, start, Some(Who::Mob(m.id)));
    // SnowGolem.rangedAttackUncertainty: 12 on every difficulty.
    p.shoot_own([xd, yd + yo - start.y, zd], 1.6, 12.0);
    cx.events.push(MobEvent::Projectile(p));
    let pitch = 0.4 / (m.random.next_float() * 0.4 + 0.8);
    cx.events.push(MobEvent::Sound(
        "entity.snow_golem.shoot",
        m.center(),
        1.0,
        pitch,
    ));
}
/// `SnowGolem.aiStep`: melting in hot biomes, the snow trail.
pub fn snow_ai_step(m: &mut Mob, w: &MobWorld, events: &mut Vec<MobEvent>) {
    let (x, y, z) = (
        m.position.x.floor() as i32,
        m.position.y.floor() as i32,
        m.position.z.floor() as i32,
    );
    // EnvironmentAttributes.SNOW_GOLEM_MELTS: the hot biomes and the Nether.
    if w.dimension_type.snow_golem_melts || w.temperature(x, y, z) > 1.0 {
        events.push(MobEvent::HurtSelf {
            mob: m.id,
            kind: super::DamageKind::OnFire,
            amount: 1.0,
        });
    }
    if !w.can_grief(m.id) {
        return;
    }
    let mut placed = Vec::new();
    for i in 0..4 {
        let xx = (m.position.x + f64::from((i % 2 * 2 - 1) as f32 * 0.25)).floor() as i32;
        let zz = (m.position.z + f64::from((i / 2 % 2 * 2 - 1) as f32 * 0.25)).floor() as i32;
        let below_state = w.world.block(xx, y - 1, zz);
        let below = w.facts.get(below_state);
        // SnowLayerBlock.canSurvive: the two snow-layer tags decide first,
        // then a full top face (or a full snow layer) supports the snow.
        let in_tag = |tag: &str| {
            w.block_tags
                .get(tag)
                .is_some_and(|t| t.contains(&*below.name))
        };
        let supported = if in_tag("minecraft:cannot_support_snow_layer") {
            false
        } else {
            in_tag("minecraft:support_override_snow_layer")
                || w.top_face_full([xx, y - 1, zz])
                || (&*below.name == "minecraft:snow"
                    && w.prop(xx, y - 1, zz, "layers") == Some("8"))
        };
        if w.facts.is_air(w.world.block(xx, y, zz))
            && supported
            && !placed.contains(&[xx, y, zz])
            && let Some(state) = w.registry.default_state("minecraft:snow")
        {
            placed.push([xx, y, zz]);
            events.push(MobEvent::PlaceBlock {
                mob: m.id,
                pos: [xx, y, zz],
                state,
            });
            if let Some(state) = w.registry.default_state("minecraft:snow") {
                events.push(MobEvent::GameEvent {
                    event: "minecraft:block_place",
                    at: [f64::from(xx) + 0.5, f64::from(y) + 0.5, f64::from(zz) + 0.5],
                    source: m.id,
                    state,
                });
            }
        }
    }
    let _ = z;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobs::world::{test_player, with_test_world};
    use std::sync::Arc;

    fn mob(id: u32, species: Species, at: Vec3) -> Mob {
        let mut kind = (*crate::mobs::sensor_scan_tests::kind()).clone();
        kind.species = species;
        Mob::new(id, Arc::new(kind), at, 0.0)
    }

    /// The golems' target predicates test `instanceof Enemy`: the zombie
    /// horse, camel husk and sulfur cube share the monster category but are
    /// not `Enemy`.
    #[test]
    fn mounts_in_the_monster_category_are_not_golem_prey() {
        let prey = |sp| {
            let mut m = mob(2, sp, Vec3::new(0.5, 64.0, 0.5));
            let mut kind = (*m.kind).clone();
            kind.category = "monster".into();
            m.kind = Arc::new(kind);
            golem_prey(&m.seen(None, &crate::items::Items::empty()))
        };
        assert!(prey(Species::Zombie));
        assert!(!prey(Species::Creeper));
        assert!(!prey(Species::ZombieHorse));
        assert!(!prey(Species::CamelHusk));
        assert!(!prey(Species::SulfurCube));
    }

    /// `DefendVillageTargetGoal` finds players with
    /// `TargetingConditions.forCombat().range(64)`, whose range is scaled by
    /// visibility: an invisible player at 9.5 blocks is out of reach.
    #[test]
    #[ignore = "daily"]
    fn an_invisible_player_does_not_make_a_golem_defend_the_village() {
        use crate::gossip::{GossipType, Gossips};
        let mut outcomes = Vec::new();
        if !with_test_world(&[], |w, _| {
            for invisible in [false, true] {
                let mut world = w.clone();
                let mut p = test_player(Vec3::new(9.5, 64.0, 0.5));
                p.invisible = invisible;
                world.player = Some(p.clone());
                let mut villager = mob(2, Species::Villager, Vec3::new(2.5, 64.0, 0.5));
                let mut gossips = Gossips::default();
                gossips.add(p.uuid, GossipType::MajorNegative, 100);
                villager.extra.villager = Some(Box::new(crate::mobs::villager::Ext {
                    gossips,
                    ..Default::default()
                }));
                let seen = [villager.seen(None, &crate::items::Items::empty())];
                let world = crate::mobs::MobWorld {
                    others: &seen,
                    ..world
                };
                let mut golem = mob(1, Species::IronGolem, Vec3::new(0.5, 64.0, 0.5));
                golem.ai.targets.add(1, DefendVillage);
                let mut lr = crate::health::TestLevel::new(0);
                let mut events = Vec::new();
                let mut cx = Cx {
                    w: &world,
                    level: &mut lr.level(),
                    events: &mut events,
                };
                let mut goals = std::mem::take(&mut golem.ai.targets);
                goals.tick(&mut golem, &mut cx);
                outcomes.push(goals.is_running("DefendVillage"));
                golem.ai.targets = goals;
            }
        }) {
            return;
        }
        assert_eq!(
            outcomes,
            vec![true, false],
            "a visible hostile player is defended against; an invisible one is not"
        );
    }
}

#[cfg(test)]
mod crack_sound_tests {
    use super::*;
    use crate::mobs::Damage;
    use std::sync::Arc;

    /// An iron golem of its 100 health, from a made-up type.
    fn golem() -> Mob {
        let mut kind = crate::mobs::sensor_scan_tests::kind();
        let k = Arc::make_mut(&mut kind);
        k.id = "minecraft:iron_golem".into();
        k.species = Species::IronGolem;
        k.max_health = 100.0;
        Mob::new(1, kind, Vec3::ZERO, 0.0)
    }
    /// `LivingEntity.actuallyHurt`: absorbed damage from a player is credited in
    /// tenths; other attackers and a hit with nothing absorbed credit nothing.
    #[test]
    fn player_hit_credits_dealt_absorbed() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let mut m = golem();
        // Absorption I: max_absorption 4, which a hit clamps the amount to.
        m.add_effect("absorption", 600, 0);
        m.absorption = 4.0;
        assert!(m.damage(level, 1.5, Damage::player([0.0, 0.0, 1.0])));
        assert_eq!(m.dealt_absorbed, 15);
        m.invulnerable = 0;
        assert!(m.damage(level, 10.0, Damage::player([0.0, 0.0, 1.0])));
        assert_eq!(m.dealt_absorbed, 15 + 25);
        m.invulnerable = 0;
        m.damage(level, 2.0, Damage::player([0.0, 0.0, 1.0]));
        assert_eq!(m.dealt_absorbed, 40);
        let mut other = golem();
        other.add_effect("absorption", 600, 0);
        other.absorption = 4.0;
        other.damage(level, 1.5, Damage::of(crate::mobs::DamageKind::Generic));
        assert_eq!(other.dealt_absorbed, 0);
    }
    /// One hit of `amount` past the golem's hurt frames: how often it played
    /// `entity.iron_golem.damage`.
    fn cracks(level: &mut crate::health::DamageLevel<'_>, m: &mut Mob, amount: f32) -> usize {
        m.outbox.clear();
        m.invulnerable = 0;
        assert!(m.damage(level, amount, Damage::player([0.0, 0.0, 1.0])));
        m.outbox
            .iter()
            .filter(|e| matches!(e, MobEvent::Sound("entity.iron_golem.damage", ..)))
            .count()
    }

    /// `IronGolem.hurtServer`: a hit that leaves the golem in a new
    /// `Crackiness.Level` (`Crackiness.GOLEM` is 0.75, 0.5, 0.25) plays
    /// `entity.iron_golem.damage` once, and hits inside one level play none.
    #[test]
    fn a_crack_is_heard_once_at_the_threshold() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let mut m = golem();
        assert_eq!(cracks(level, &mut m, 30.0), 1, "100 to 70 crosses 0.75");
        assert_eq!(
            cracks(level, &mut m, 10.0),
            0,
            "70 to 60 stays at the same crack"
        );
        assert_eq!(cracks(level, &mut m, 20.0), 1, "60 to 40 crosses 0.5");
        assert_eq!(
            cracks(level, &mut m, 10.0),
            0,
            "40 to 30 stays at the same crack"
        );
        assert_eq!(cracks(level, &mut m, 10.0), 1, "30 to 20 crosses 0.25");
    }
}

#[cfg(test)]
mod snow_golem_stroll_tests {
    use super::*;
    use std::sync::Arc;

    /// A snow golem of a made-up type: only its goals matter here.
    fn snow_golem() -> Mob {
        let mut kind = crate::mobs::sensor_scan_tests::kind();
        Arc::make_mut(&mut kind).id = "minecraft:snow_golem".into();
        Mob::new(1, kind, Vec3::ZERO, 0.0)
    }

    /// `SnowGolem.registerGoals` adds `new WaterAvoidingRandomStrollGoal(this, 1.0, 1.0000001E-5F)`
    /// (the bytecode's float constant): the chance of a plain stroll instead of a land one is
    /// that, not the two-argument constructor's default 0.001.
    #[test]
    fn a_snow_golem_strolls_with_the_rare_probability() {
        let mut m = snow_golem();
        // The made-up type brings goals of its own.
        m.ai.goals.clear();
        register_snow(&mut m);
        let goals = format!("{:?}", m.ai.goals);
        let rare = format!("water_avoiding: {:?}", Some(1.000_000_1e-5_f32));
        let default = format!("water_avoiding: {:?}", Some(0.001_f32));
        assert!(goals.contains(&rare), "{goals}");
        assert!(!goals.contains(&default), "{goals}");
        // One stroll goal, not two.
        assert_eq!(goals.matches("water_avoiding:").count(), 1, "{goals}");
    }
}
