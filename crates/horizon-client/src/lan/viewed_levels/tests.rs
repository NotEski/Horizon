//! The hub's side of viewed levels: what a viewing client is sent, the linger, the refusals, and
//! that an area is never one of a level's players.
use super::areas::{ChunkArea, ChunkAreaMode};
use crate::lan::{
    Out,
    data::SyncData,
    guest::Guest,
    hub::{Hub, HubConfig, TickCtx},
};
use crate::world::World;
use horizon_protocol::{
    buf::Reader,
    packets::play::Clientbound as C,
    viewed_levels::{self, Answer, CHANNEL, Message},
};
use std::sync::mpsc::Receiver;

const NETHER: &str = "minecraft:the_nether";
/// The Nether's index in the Login packet's levels (overworld, the_end, the_nether).
const NETHER_INDEX: i32 = 2;

/// A hub with the players `uuids`, each placed in the Overworld at (0.5, 64, 0.5) with a client
/// that views up to `max_levels` other levels and a batch quota of 9; each one's packets. The
/// client is of revision 3, which names a viewed level by its Login index ([`got`] reads that
/// form); [`hub_bound`] has clients of revision 4.
fn hub_with(uuids: &[u128], max_levels: u8) -> (Hub, Vec<Receiver<Out>>) {
    hub_answered(
        uuids,
        Answer {
            revision: viewed_levels::REVISION_3,
            max_levels,
        },
    )
}

/// [`hub_with`], each client having given `answer`.
fn hub_answered(uuids: &[u128], answer: Answer) -> (Hub, Vec<Receiver<Out>>) {
    let config = crate::lan::NetConfig {
        announce: false,
        ..crate::lan::NetConfig::loopback(0, "ViewedLevelsTest".into(), 4)
    };
    // Players are an entity type its clients know, so the levels' players are tracked.
    let mut sync = SyncData::empty();
    sync.builtin.registries.insert(
        "minecraft:entity_type".into(),
        horizon_protocol::registry::Ids::from_names(vec!["minecraft:player".into()]),
    );
    let sync = std::sync::Arc::new(sync);
    let lan = crate::lan::Lan::start_with(sync.clone(), config).unwrap();
    let encoder = crate::lan::chunks::ChunkEncoder::new(
        [] as [(std::sync::Arc<str>, bool); 0],
        &horizon_protocol::registry::Builtin::default(),
        &[],
        &[],
    );
    let hub_config = HubConfig {
        default_game_mode: 0,
        guest_commands: false,
        force_game_mode: false,
        hardcore: false,
        view_distance: 10,
        simulation_distance: 10,
        dimension: "minecraft:overworld".into(),
        allow_flight: false,
        seed: 0,
        max_players: 20,
        integrated: false,
        levels: Default::default(),
        level_seeds: Default::default(),
    };
    let mut hub = Hub::new(
        lan,
        sync,
        encoder,
        hub_config,
        crate::test_resources::loop_context(horizon_world::native_load_context::LoopSide::Server),
    );
    hub.ticks = 10;
    let levels = hub.level_keys();
    let mut receivers = Vec::new();
    for &uuid in uuids {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sender = crate::lan::PlayerSender::new(tx, std::sync::Arc::default());
        sender.viewed_levels = answer;
        let mut g = Guest::new(
            crate::lan::Joined {
                conn: uuid as u32,
                uuid,
                name: format!("P{uuid}"),
                properties: Vec::new(),
                info: horizon_protocol::packets::configuration::ClientInformation::new(8),
                brand: "horizon".into(),
                sender,
                latency: std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0)),
                address: "127.0.0.1:25565".parse().unwrap(),
                expected: false,
            },
            uuid as i32,
            [0.5, 64.0, 0.5],
            8,
        );
        g.placed = true;
        g.dimension = "minecraft:overworld".into();
        g.batch_quota = 9.0;
        g.max_unacknowledged = 10;
        g.viewed.logged_in_with(levels.clone());
        hub.guests.push(g);
        receivers.push(rx);
    }
    (hub, receivers)
}

fn area(level: &str, center: (i32, i32), radius: u32, mode: ChunkAreaMode) -> ChunkArea {
    ChunkArea {
        level: level.into(),
        center,
        radius,
        mode,
    }
}

fn nether(radius: u32) -> Vec<ChunkArea> {
    vec![area(NETHER, (0, 0), radius, ChunkAreaMode::Loaded)]
}

/// A Nether with lit columns out to `r` around (0, 0).
fn lit_columns(r: i32) -> World {
    let mut world = World::new(horizon_world::registry::BlockStateId(0), 0);
    for z in -r..=r {
        for x in -r..=r {
            let mut chunk = crate::chunk::Chunk::empty(x, z);
            chunk.lit = true;
            world.chunks.insert((x, z), std::sync::Arc::new(chunk));
        }
    }
    world
}

/// `f` with the level in place's tick context over `world`.
fn in_ctx<R>(world: &mut World, f: impl FnOnce(&mut TickCtx) -> R) -> R {
    let mut next_entity = 100;
    let border = crate::worldborder::WorldBorder::default();
    let mut ctx = TickCtx {
        sea_level: 63,
        world,
        entities: &[],
        next_entity: &mut next_entity,
        spawn: [0.5, 64.0, 0.5],
        spawn_angle: [0.0; 2],
        spawn_dimension: "minecraft:overworld",
        difficulty: 2,
        difficulty_locked: false,
        clock_rate: 1.0,
        tick_rate: 20.0,
        tick_frozen: false,
        tick_steps: Default::default(),
        collision: None,
        border: &border,
        streaming: None,
    };
    f(&mut ctx)
}

/// One level pass of the level in place.
fn run_level(hub: &mut Hub, world: &mut World) {
    in_ctx(world, |ctx| {
        let _ = hub.tick_level(ctx);
    });
}

/// A packet a client was sent: a plain one, or what `horizon:levels` carried.
#[derive(Debug, PartialEq)]
enum Got {
    Plain(i32),
    Open(i32),
    Wrapped { level: i32, id: i32, body: Vec<u8> },
    Close(i32),
}

fn got(rx: &Receiver<Out>) -> Vec<Got> {
    let mut out = Vec::new();
    let bodies = rx.try_iter().flat_map(|o| match o {
        Out::Packet(body) => vec![body],
        Out::Packets(bodies) => bodies,
        Out::Disconnect(_) => Vec::new(),
    });
    for body in bodies {
        let mut r = Reader::new(&body);
        let id = r.varint().unwrap();
        let payload = match C::decode(id, r.rest()) {
            Ok(C::CustomPayload(p)) if p.channel == CHANNEL => p,
            _ => {
                out.push(Got::Plain(id));
                continue;
            }
        };
        match Message::decode_in(&payload.data, viewed_levels::REVISION_3).unwrap() {
            Message::Open { level, .. } => out.push(Got::Open(level.number())),
            Message::Close { level } => out.push(Got::Close(level.number())),
            Message::Run { level, packets } => {
                out.extend(packets.into_iter().map(|(id, body)| Got::Wrapped {
                    level: level.number(),
                    id,
                    body: body.to_vec(),
                }))
            }
            Message::Swap { .. } => unreachable!("no swap below revision 4"),
        }
    }
    out
}

#[test]
fn a_viewed_level_selects_terrain_by_its_own_dimension() {
    use mod_api::__private::parts_installation::{block_key, block_key_slot};
    use mod_api::{BlockState, BlockStateRecord, TerrainBand, TerrainPattern, TerrainView};

    let (mut hub, rx) = hub_with(&[1, 2, 3], 2);
    hub.encoder = crate::lan::chunks::ChunkEncoder::new(
        ["minecraft:air", "minecraft:stone", "minecraft:diamond_ore"]
            .map(|name| (std::sync::Arc::<str>::from(name), false)),
        &horizon_protocol::registry::Builtin::default(),
        &[],
        &[],
    );
    let state = |id| BlockState::from(BlockStateRecord::new(block_key(id), 0));
    hub.define_terrain_view(
        "test",
        1,
        &TerrainView::new(
            vec![TerrainBand::new(
                0,
                80,
                vec![state(2)],
                vec![state(1)],
                TerrainPattern::Block(0),
            )],
            vec![state(1)],
            true,
            0,
        ),
        |state| Some(block_key_slot(state.block())),
    )
    .unwrap();
    for uuid in 1..=3 {
        hub.set_viewed_areas(uuid, "test:portal", nether(1))
            .unwrap();
    }
    hub.set_terrain_view(1, NETHER, "test", Some(1)).unwrap();
    hub.set_terrain_view(2, NETHER, "test", Some(1)).unwrap();
    hub.set_terrain_view(3, "minecraft:overworld", "test", Some(1))
        .unwrap();
    hub.set_dimension(NETHER);
    let mut world = lit_columns(1);
    let column = std::sync::Arc::make_mut(world.chunks.get_mut(&(0, 0)).unwrap());
    let [x, y, z] = [3, 33, 3];
    for (dx, dy, dz) in crate::lan::terrain_view::FACES {
        column.set(x + dx, y + dy, z + dz, 1);
    }
    column.set(x, y, z, 2);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut state = [None; 3];
    while state.iter().any(Option::is_none) {
        assert!(
            std::time::Instant::now() < until,
            "viewed columns never arrived"
        );
        for i in 0..hub.guests.len() {
            hub.guests.update(i, |g| {
                g.unacknowledged = 0;
                g.batch_quota = 9.0;
            });
        }
        run_level(&mut hub, &mut world);
        for (i, rx) in rx.iter().enumerate() {
            for got in got(rx) {
                let Got::Wrapped { level, id, body } = got else {
                    continue;
                };
                if let Ok(C::LevelChunkWithLight(p)) = C::decode(id, &body)
                    && (p.x, p.z) == (0, 0)
                {
                    assert_eq!(level, NETHER_INDEX);
                    let sections = p.chunk.sections(16, 15, 6).unwrap();
                    // Every copy of the centre column a player is sent must show its own view.
                    let shown = sections[(y >> 4) as usize]
                        .states
                        .get(crate::chunk::index(x, y, z));
                    assert_eq!(shown, [1, 1, 2][i], "guest {i} was sent the wrong column");
                    state[i] = Some(shown);
                }
            }
        }
        std::thread::yield_now();
    }
    assert_eq!(state, [Some(1), Some(1), Some(2)]);
}
