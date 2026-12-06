use super::*;



#[test]
fn the_player_who_fed_either_animal_is_credited() {
    let mut love = std::collections::HashMap::from([(1, Some(7)), (2, Some(9))]);
    // The parent's feeder first, and both animals are spent.
    assert_eq!(breeding_credit(&mut love, 1, 2), Some(Some(7)));
    assert!(love.is_empty());
    // Only the partner was fed: still credited.
    let mut love = std::collections::HashMap::from([(2, None)]);
    assert_eq!(breeding_credit(&mut love, 1, 2), Some(None));
    // Neither was fed by a player (a bred pair loaded from a save).
    assert_eq!(breeding_credit(&mut love, 1, 2), None);
}
