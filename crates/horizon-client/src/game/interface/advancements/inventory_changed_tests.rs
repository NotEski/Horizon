//! Run alone with private prepared resources: installs process-wide trait mods.
use crate::game::*;



#[test]
fn the_slots_follow_inventory_numbering() {
    let mut inventory = vec![None; 36];
    inventory[0] = Some(ItemStack::new("minecraft:stone", 1));
    let armor = [
        Some(ItemStack::new("minecraft:iron_helmet", 1)),
        None,
        None,
        Some(ItemStack::new("minecraft:iron_boots", 1)),
    ];
    let offhand = Some(ItemStack::new("minecraft:shield", 1));
    let slots = super::inventory_slots(&inventory, &armor, &offhand);
    assert_eq!(slots.len(), 41);
    assert_eq!(slots[0].as_ref().map(|s| &*s.item), Some("minecraft:stone"));
    assert_eq!(
        slots[36].as_ref().map(|s| &*s.item),
        Some("minecraft:iron_boots")
    );
    assert_eq!(
        slots[39].as_ref().map(|s| &*s.item),
        Some("minecraft:iron_helmet")
    );
    assert_eq!(
        slots[40].as_ref().map(|s| &*s.item),
        Some("minecraft:shield")
    );
    // A short inventory is padded, never shifted into the armour.
    assert_eq!(super::inventory_slots(&[], &armor, &None).len(), 41);
}

#[test]
fn empty_inventory_hashes_to_zero_and_starts_unseen() {
    use std::hash::{Hash, Hasher};
    let mut h = horizon_core::fast_hash::FxHasher::default();
    for _ in 0..41 {
        Option::<(&str, u32)>::None.hash(&mut h);
    }
    assert_eq!(h.finish(), 0);
    let state = super::AdvState::default();
    assert_eq!(state.last_inventory, None);
    assert_ne!(state.last_inventory, Some(0));
}
