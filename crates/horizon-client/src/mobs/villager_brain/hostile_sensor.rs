// Included in villager_brain.rs to retain its private sensor scope.
/// `VillagerHostilesSensor.ACCEPTABLE_DISTANCE_FROM_HOSTILES`.
/// `VillagerHostilesSensor`, its distances from `neoforge:acceptable_villager_distances`.
fn sense_hostiles(m: &mut Mob, w: &MobWorld) {
    let hostile = find_closest(m, w, |m, who| {
        let (entity_type, position) = match who {
            Who::Mob(id) => {
                let Some(seen) = w.seen(id) else { return false };
                (seen.kind.id.as_str(), seen.position)
            }
            Who::Player => {
                let Some(player) = w.selected_player() else {
                    return false;
                };
                ("minecraft:player", player.position)
            }
        };
        w.mob_maps
            .villager_distance(entity_type)
            .is_some_and(|distance| m.distance_sqr(position) <= f64::from(distance * distance))
    });
    mem(m).nearest_hostile.set_opt(hostile);
}

