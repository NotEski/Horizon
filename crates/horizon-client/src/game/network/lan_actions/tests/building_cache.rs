//! The players' boxes the guests' turns of one tick share (`building_cache`):
//! a guest teleported, killed or put in spectator mode in the middle of the
//! tick blocks placement where it is now, as when each turn built the boxes
//! afresh, not at its box from the start of the tick.
use crate::game::lan_actions::{
    HubBodies, bodies_of, building_player, built_bodies, refresh_bodies, shared,
};
use crate::game::*;
use horizon_client::lan::{Joined, PlayerSender, guest::Guest};
use horizon_protocol::packets::configuration::ClientInformation;
use std::sync::{Arc, atomic::AtomicI32, mpsc};




/// A guest list's bodies as bits: what `boxes` and the turns' ancestors read of each.
fn body_bits(bodies: &HubBodies) -> Vec<(Option<u32>, Dim, Option<[u64; 6]>)> {
    bodies
        .iter()
        .map(|cell| {
            let p = cell.get();
            let bits = p.bounds.map(|b| {
                let (lo, hi) = (b.min_position().components(), b.max_position().components());
                [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]].map(f64::to_bits)
            });
            (p.conn, p.dimension, bits)
        })
        .collect()
}

fn listed_guest(conn: u32) -> Guest {
    let (tx, _rx) = mpsc::channel();
    let mut guest = Guest::new(
        Joined {
            conn,
            uuid: u128::from(conn),
            name: format!("G{conn}"),
            properties: Vec::new(),
            info: ClientInformation::new(2),
            brand: "test".into(),
            sender: PlayerSender::new(tx, Arc::default()),
            latency: Arc::new(AtomicI32::new(0)),
            address: "127.0.0.1:25565".parse().unwrap(),
            expected: false,
        },
        conn as i32,
        [f64::from(conn), 100.0, 0.5],
        0,
    );
    guest.placed = true;
    guest.loaded = true;
    guest
}

/// The bodies kept by write (`built_bodies`, then `refresh_bodies` after each burst of writes)
/// are the bodies built afresh from the guests, to the bit, after every burst of whatever the
/// guest list allows: moves, deaths, modes, poses, dimensions, a change of kind, joins, leaves,
/// swaps, replacements and removals (a guest's turn changing another guest included). The
/// cached bodies must be the ones in use for most bursts, or the test would prove nothing.
#[test]
fn bodies_kept_by_write_equal_bodies_built_afresh() {
    use horizon_client::lan::guest::GuestKind;
    use horizon_client::lan::guest_list::GuestList;
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let dimensions = ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"];
    let (mut cached_bursts, mut bursts) = (0, 0);
    for round in 0..40 {
        let mut guests = GuestList::default();
        let mut joined = 0;
        for _ in 0..(3 + next(30)) {
            joined += 1;
            guests.push(listed_guest(joined));
        }
        let mut cache = built_bodies(&guests);
        for burst in 0..60 {
            for _ in 0..next(6) {
                let len = guests.len() as u64;
                if len == 0 {
                    joined += 1;
                    guests.push(listed_guest(joined));
                    continue;
                }
                let i = next(len) as usize;
                match next(24) {
                    0..=7 => guests.update(i, |g| {
                        g.position = [next(50) as f64 * 0.37, 90.0 + next(20) as f64, 1.5];
                    }),
                    8 => guests.update(i, |g| g.dead = !g.dead),
                    9 => guests.update(i, |g| g.loaded = !g.loaded),
                    10 => guests.update(i, |g| g.placed = !g.placed),
                    11 => guests.update(i, |g| g.change_game_mode([0, 1, 2, 3][next(4) as usize])),
                    12 => guests.update(i, |g| g.sneaking = !g.sneaking),
                    13 => guests.update(i, |g| g.sleeping = !g.sleeping),
                    14 => guests.update(i, |g| g.fall_flying = !g.fall_flying),
                    15 => guests.update(i, |g| {
                        g.dimension = dimensions[next(3) as usize].into();
                    }),
                    16 => {
                        let conn = guests[i].conn;
                        guests.update_connection(conn, |g| g.position[0] += 1.0);
                    }
                    17 => guests.update_all(|g| g.position[2] += 0.25),
                    18 => {
                        let conn = guests[i].conn;
                        let _ = guests.motion_mut(conn);
                        let _ = guests.inbox_mut(i);
                    }
                    19 if next(4) == 0 => guests.update(i, |g| {
                        g.kind = if g.kind == GuestKind::Fake {
                            GuestKind::Network
                        } else {
                            GuestKind::Fake
                        };
                    }),
                    20 if next(3) == 0 => {
                        joined += 1;
                        guests.push(listed_guest(joined));
                    }
                    21 if next(3) == 0 => drop(guests.remove(i)),
                    22 if len > 1 => guests.swap(i, next(len) as usize),
                    23 if next(4) == 0 => {
                        joined += 1;
                        drop(guests.replace(i, listed_guest(joined)));
                    }
                    _ => {}
                }
            }
            // The turn ends: the kept bodies catch up, then they are compared with fresh ones.
            refresh_bodies(&guests, &cache);
            let kept = bodies_of(&guests, Some(&cache));
            let fresh = shared(guests.simulation_iter().map(building_player));
            assert_eq!(body_bits(&kept), body_bits(&fresh), "round {round}, burst {burst}");
            bursts += 1;
            if std::rc::Rc::ptr_eq(&kept, &cache.1) {
                cached_bursts += 1;
            } else {
                // The guests came or went: bodies built afresh stand for the rest of the tick.
                cache = built_bodies(&guests);
            }
        }
    }
    assert!(
        cached_bursts * 3 > bursts,
        "the cached bodies served most bursts ({cached_bursts} of {bursts})"
    );
}


