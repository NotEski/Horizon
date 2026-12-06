//! Commands see the leash knot a restored fence leash ties
//! (`LeashFenceKnotEntity.getOrCreateKnot`), as they see an explicitly
//! summoned one (tools/test_knot_command_view_parity.py measures the same on
//! vanilla 26.3). No server tracks the level here: the knot must exist for
//! commands whether or not anyone observes it.

/// `/kill`, `/tp`, `/rotate`, `/spreadplayers` and `/tag add|remove` leave a natural knot out
/// rather than failing for every target, and find no entity when only knots matched.
#[test]
fn moving_commands_leave_natural_knots_out() {
    use super::commands::{Target, without_knots};
    assert_eq!(
        without_knots(vec![Target::Knot(3), Target::Player]).unwrap(),
        vec![Target::Player]
    );
    assert!(without_knots(vec![Target::Knot(3)]).is_err());
    assert!(without_knots(Vec::new()).unwrap().is_empty());
}
