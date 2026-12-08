//! The places a clientbound play packet names, open to change.
//!
//! A server-side rewriter of a connection's outgoing packets (`connection::ClientboundRewriter`)
//! moves what a packet points at without knowing each packet's layout: [`places_mut`] hands it
//! every block, exact, chunk, section and sound position the packet carries.

use crate::packets::play::{Clientbound, PositionPath};

/// `TeleportEntity`'s and `PlayerPosition`'s relative X, Y and Z flags (`Relative`).
const RELATIVE_XYZ: i32 = 0b111;

/// One place a packet names.
#[derive(Debug)]
pub enum Place<'a> {
    /// A block position.
    Block(&'a mut [i32; 3]),
    /// An exact position: an entity, a particle, an explosion, a look target.
    Exact(&'a mut [f64; 3]),
    /// A chunk column.
    Chunk { x: &'a mut i32, z: &'a mut i32 },
    /// A chunk section, `[x, y, z]` in sections.
    Section(&'a mut [i32; 3]),
    /// A sound's position, in eighths of a block.
    Eighths {
        x: &'a mut i32,
        y: &'a mut i32,
        z: &'a mut i32,
    },
    /// Positions that belong together and should move as one: the steps of an entity's or a
    /// minecart's path.
    Path(Vec<&'a mut [f64; 3]>),
}

/// Each place `packet` names, in order. A position given relative to where the client already
/// has it (a teleport or player position with a relative X, Y or Z) is no place: it moves with
/// the thing it is relative to. A packet that names no place is not visited.
pub fn places_mut(packet: &mut Clientbound, mut visit: impl FnMut(Place<'_>)) {
    match packet {
        Clientbound::AddEntity(p) => visit(Place::Exact(&mut p.position)),
        Clientbound::AddTransientBlock(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::BlockDestruction(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::BlockEntityData(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::BlockEvent(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::BlockUpdate(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::ChunksBiomes(p) => {
            for chunk in &mut p.chunks {
                let [x, z] = &mut chunk.pos;
                visit(Place::Chunk { x, z });
            }
        }
        Clientbound::DamageEvent(p) => {
            if let Some(position) = &mut p.position {
                visit(Place::Exact(position));
            }
        }
        Clientbound::EntityPositionSync(p) => match &mut p.path {
            PositionPath::Linear(position) => visit(Place::Exact(position)),
            PositionPath::Stepped(steps) => {
                visit(Place::Path(steps.iter_mut().map(|(p, _)| p).collect()))
            }
        },
        Clientbound::Explode(p) => visit(Place::Exact(&mut p.center)),
        Clientbound::ForgetLevelChunk(p) => {
            let [x, z] = &mut p.pos;
            visit(Place::Chunk { x, z });
        }
        Clientbound::LevelChunkWithLight(p) => visit(Place::Chunk {
            x: &mut p.x,
            z: &mut p.z,
        }),
        Clientbound::LevelEvent(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::LevelParticles(p) => visit(Place::Exact(&mut p.pos)),
        Clientbound::LightUpdate(p) => visit(Place::Chunk {
            x: &mut p.x,
            z: &mut p.z,
        }),
        Clientbound::MoveMinecartAlongTrack(p) => visit(Place::Path(
            p.steps.iter_mut().map(|s| &mut s.position).collect(),
        )),
        Clientbound::OpenSignEditor(p) => visit(Place::Block(&mut p.pos)),
        Clientbound::PlayerLookAt(p) => visit(Place::Exact(&mut p.target)),
        Clientbound::PlayerPosition(p) if p.relatives & RELATIVE_XYZ == 0 => {
            visit(Place::Exact(&mut p.position))
        }
        Clientbound::SectionBlocksUpdate(p) => visit(Place::Section(&mut p.section)),
        Clientbound::SetChunkCacheCenter(p) => visit(Place::Chunk {
            x: &mut p.x,
            z: &mut p.z,
        }),
        Clientbound::SetDefaultSpawnPosition(p) => visit(Place::Block(&mut p.pos.pos)),
        Clientbound::Sound(p) => visit(Place::Eighths {
            x: &mut p.x,
            y: &mut p.y,
            z: &mut p.z,
        }),
        Clientbound::TeleportEntity(p) if p.relatives & RELATIVE_XYZ == 0 => {
            visit(Place::Exact(&mut p.position))
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::play::{BlockUpdate, ForgetLevelChunk, Sound, TeleportEntity};

    /// Moves every place 16 blocks (one chunk, 128 eighths) along X.
    fn shift(packet: &mut Clientbound) -> usize {
        let mut count = 0;
        places_mut(packet, |place| {
            count += 1;
            match place {
                Place::Block(p) => p[0] += 16,
                Place::Exact(p) => p[0] += 16.0,
                Place::Chunk { x, .. } => *x += 1,
                Place::Section(p) => p[0] += 1,
                Place::Eighths { x, .. } => *x += 128,
                Place::Path(steps) => steps.into_iter().for_each(|p| p[0] += 16.0),
            }
        });
        count
    }

    #[test]
    fn every_kind_of_place_is_handed_out_and_relative_moves_are_not() {
        let mut block = Clientbound::BlockUpdate(BlockUpdate {
            pos: [6, 64, 2],
            state: 1,
        });
        assert_eq!(shift(&mut block), 1);
        assert!(matches!(block, Clientbound::BlockUpdate(b) if b.pos == [22, 64, 2]));

        let mut forget = Clientbound::ForgetLevelChunk(ForgetLevelChunk { pos: [3, -2] });
        shift(&mut forget);
        assert!(matches!(forget, Clientbound::ForgetLevelChunk(f) if f.pos == [4, -2]));

        let teleport = |relatives| TeleportEntity {
            id: 3,
            position: [1.0, 0.0, 0.0],
            delta: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            relatives,
            on_ground: false,
        };
        let mut absolute = Clientbound::TeleportEntity(teleport(0));
        shift(&mut absolute);
        assert!(matches!(absolute, Clientbound::TeleportEntity(t) if t.position[0] == 17.0));
        let mut relative = Clientbound::TeleportEntity(teleport(1));
        assert_eq!(shift(&mut relative), 0);
    }

    #[test]
    fn a_sound_is_placed_in_eighths() {
        let mut sound = Clientbound::Sound(Sound {
            sound: (1, None),
            source: 0,
            x: 8,
            y: 512,
            z: 0,
            volume: 1.0,
            pitch: 1.0,
            seed: 0,
        });
        shift(&mut sound);
        assert!(matches!(sound, Clientbound::Sound(s) if s.x == 136 && s.y == 512));
    }
}
