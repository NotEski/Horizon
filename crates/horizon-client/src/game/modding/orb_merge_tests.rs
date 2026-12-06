//! The experience orb's saved form (docs: `entity_nbt::orb_to_nbt`) and the exact-total
//! write boundary that keeps a merge's result reloadable.
use horizon_client::entities::ExperienceOrb;
use horizon_client::entity_nbt::{orb_to_nbt, orbs_from_nbt};
use horizon_core::geometry::Vec3;

fn orb(id: u32, value: i32, count: u32) -> ExperienceOrb {
    let at = Vec3::new(0.5, 70.0, 0.5);
    ExperienceOrb {
        attachment_lifetime: Default::default(),
        fall_distance: 0.0,
        rotation: [0.0, 0.0],
        join: Default::default(),
        section_order: 0,
        id,
        position: at,
        previous: at,
        velocity: Vec3::ZERO,
        value,
        age: 0,
        on_ground: true,
        count,
        fire_ticks: 0,
        ticks: 0,
        health: 5,
        air: 300,
        no_gravity: true,
        following: None,
    }
}

/// Every pair `set_experience_orb` accepts reloads unchanged: `Value` is a short and
/// `Count` an int in the save.
#[test]
fn every_accepted_orb_value_and_count_survives_save_and_reload() {
    for (value, count) in [(11, 1), (32767, i32::MAX as u32), (-32768, 1)] {
        let back = orbs_from_nbt(&orb_to_nbt(&orb(1, value, count), [0; 4]));
        assert_eq!((back[0].value, back[0].count), (value, count));
    }
}
