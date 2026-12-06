//! `EnderDragon.knockBack` and `hurt` for living mobs.
//! The dragon lives outside the normal mob array; its contacts must still reach them.
// Contact rules compared with the installed vanilla Java 26.3 EnderDragon.
use crate::health::DamageLevel;
use crate::mobs::{Damage, DamageKind, Mob, Who};
use horizon_core::geometry::{Aabb, Vec3};

pub struct Frame {
    pub dragon_id: u32,
    pub origin: Vec3,
    pub center: (f64, f64),
    pub wings: [Aabb; 2],
    pub heads: [Aabb; 2],
    pub sitting: bool,
    pub recently_hurt: bool,
}

/// Wings push even while perched and even when teams forbid damage.
/// The normal mob damage handler owns armor, invulnerability frames and last-attacker bookkeeping.
pub fn contact(level: &mut DamageLevel<'_>, m: &mut Mob, f: &Frame, teams_allow: bool) {
    for part in 0..4 {
        contact_part(level, m, f, teams_allow, part);
    }
}
/// `EnderDragon.knockBack` / `hurt`: one wing or head contact; true when it runs post-attack effects,
/// even if the hurt cooldown refused the damage.
pub fn contact_part(
    level: &mut DamageLevel<'_>,
    m: &mut Mob,
    f: &Frame,
    teams_allow: bool,
    part: usize,
) -> bool {
    if f.recently_hurt || m.removed || m.id == f.dragon_id {
        return false;
    }
    let bounds = m.bounds();
    let source = Damage {
        kind: DamageKind::MobAttack,
        attacker: Some(Who::Mob(f.dragon_id)),
        from: Some([f.origin.x, f.origin.y, f.origin.z]),
        attacker_species: None,
    };
    if part < 2 {
        if f.wings[part].intersects(bounds) {
            let dx = m.position.x - f.center.0;
            let dz = m.position.z - f.center.1;
            let dd = (dx * dx + dz * dz).max(0.1);
            m.velocity.x += dx / dd * 4.0;
            m.velocity.y += f64::from(0.2_f32);
            m.velocity.z += dz / dd * 4.0;
            if !f.sitting
                && teams_allow
                && m.ai.last_hurt_by_time < (m.age as i32).saturating_sub(2)
            {
                m.damage(level, 5.0, source);
                return true;
            }
        }
    } else if teams_allow && f.heads[part - 2].intersects(bounds) {
        m.damage(level, 10.0, source);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn box_at(x: f64) -> Aabb {
        Aabb::new(Vec3::new(x, -1.0, -1.0), Vec3::new(x + 2.0, 3.0, 1.0))
    }
    fn setup() -> (Mob, Frame) {
        let mut m = Mob::new(
            22,
            crate::mobs::sensor_scan_tests::kind(),
            Vec3::new(1.0, 0.0, 0.0),
            0.0,
        );
        m.health = 40.0;
        m.age = 100;
        let f = Frame {
            dragon_id: 99,
            origin: Vec3::ZERO,
            center: (0.0, 0.0),
            wings: [box_at(0.0), box_at(100.0)],
            heads: [box_at(100.0), box_at(100.0)],
            sitting: false,
            recently_hurt: false,
        };
        (m, f)
    }
    #[test]
    fn flying_wing_hurts_and_names_the_dragon() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let (mut m, f) = setup();
        contact(level, &mut m, &f, true);
        assert_eq!(m.health, 35.0);
        assert_eq!(m.ai.last_hurt_by, Some(Who::Mob(99)));
    }
    #[test]
    fn perched_wing_pushes_without_damage() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let (mut m, mut f) = setup();
        f.sitting = true;
        contact(level, &mut m, &f, true);
        assert_eq!(m.health, 40.0);
        assert_eq!(m.velocity, Vec3::new(4.0, f64::from(0.2_f32), 0.0));
    }
    #[test]
    fn team_protection_keeps_push_but_blocks_damage() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let (mut m, f) = setup();
        contact(level, &mut m, &f, false);
        assert_eq!(m.health, 40.0);
        assert_eq!(m.velocity, Vec3::new(4.0, f64::from(0.2_f32), 0.0));
    }
    #[test]
    fn hurt_dragon_does_not_contact_mobs() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let (mut m, mut f) = setup();
        f.recently_hurt = true;
        contact(level, &mut m, &f, true);
        assert_eq!(m.health, 40.0);
        assert_eq!(m.velocity, Vec3::ZERO);
    }
    #[test]
    fn head_hurts_even_when_perched() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let (mut m, mut f) = setup();
        f.sitting = true;
        f.wings = [box_at(100.0), box_at(100.0)];
        f.heads[0] = box_at(0.0);
        contact(level, &mut m, &f, true);
        assert_eq!(m.health, 30.0);
    }
    #[test]
    fn recent_mob_attack_suppresses_wing_damage() {
        let mut test_level = crate::health::TestLevel::new(0);
        let level = &mut test_level.level();
        let (mut m, f) = setup();
        m.ai.last_hurt_by_time = 99;
        contact(level, &mut m, &f, true);
        assert_eq!(m.health, 40.0);
        assert_eq!(m.velocity, Vec3::new(4.0, f64::from(0.2_f32), 0.0));
    }
}
