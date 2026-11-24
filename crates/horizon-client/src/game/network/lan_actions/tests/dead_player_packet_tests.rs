//! What a packet from a dead player does, handler by handler
//! (`ServerGamePacketListenerImpl`): the handlers behind `hasClientLoaded` ignore
//! it, `handleContainerClick` resyncs, and the rest run as for a living player.
use super::*;

#[test]
fn a_dead_players_packets_go_where_vanillas_handlers_send_them() {
    let cases = [
        (
            S::ContainerClick(play::ContainerClick {
                container: 0,
                state: 1,
                slot: 36,
                button: 0,
                input: 0,
                changed: Vec::new(),
                carried: None,
            }),
            DeadPacket::Resync,
        ),
        (
            S::SignUpdate(play::SignUpdate {
                pos: [0, 64, 0],
                lines: Default::default(),
                front: true,
            }),
            DeadPacket::Handle,
        ),
        (
            S::SetCarriedItem(play::SetCarriedItem { slot: 4 }),
            DeadPacket::Handle,
        ),
        (
            S::SetCreativeModeSlot(play::SetCreativeModeSlot {
                slot: 36,
                item: None,
            }),
            DeadPacket::Handle,
        ),
        (
            S::SetCreativeModeSlot(play::SetCreativeModeSlot {
                slot: -1,
                item: None,
            }),
            DeadPacket::Ignore,
        ),
        (
            S::PlayerAction(play::PlayerAction {
                action: 0,
                pos: [0, 64, 0],
                direction: 1,
                sequence: 1,
            }),
            DeadPacket::Ignore,
        ),
        (S::Attack(play::Attack { id: 7 }), DeadPacket::Ignore),
        (
            S::ContainerClose(play::ContainerClose { container: 0 }),
            DeadPacket::Ignore,
        ),
    ];
    for (packet, expected) in cases {
        assert_eq!(dead_player_packet(&packet), expected, "{packet:?}");
    }
}
