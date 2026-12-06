//! Passages within one level (arismoko/horizon#3775, docs/modding/src/how-to/passages.md): the server's
//! registry a mod fills through `LevelRef::register_passage`, its sync to the Horizon
//! clients that hold each passage's chunk (`horizon:passage_sync`, sent with the chunk
//! through the hub's chunk watches), and the copy a client keeps until it forgets the chunk.
use super::Game;
use horizon_client::fast_hash::FxHashMap;
use horizon_protocol::passage_sync::{Message, PassageForm};
use mod_api::{
    DimensionKey, LevelRef, Passage, PassageId, PassageRegistrationError as Refused, PassageTurn,
    Vec3,
};

/// Passages a level holds at most. A client holds every passage of the chunks it has, so
/// this bounds its copy and what the server sends it whatever the view distance.
const MAX_PER_LEVEL: u32 = 256;
/// Passages one chunk holds at most: what the server sends with the chunk, and the
/// passages a client looks through around a moving player (arismoko/horizon#3775).
const MAX_PER_CHUNK: u32 = 8;
/// The longest side of an opening, in blocks: an opening stays within 23 blocks of its
/// centre, so the chunk holding the centre finds it.
const MAX_SIDE: u32 = 32;
/// How far from 1 a unit axis's squared length, and from 0 the axes' dot product, may be.
const AXIS_TOLERANCE: f64 = 1e-6;
/// `ServerGamePacketListenerImpl.clampHorizontal` and `clampVertical`.
const HORIZONTAL_LIMIT: f64 = 3.0e7;
const VERTICAL_LIMIT: f64 = 2.0e7;

/// The passages of the server's levels and their changes still to tell, and on a client
/// the passages its server told it of. Everything goes when a level or the world retires
/// (`retire_level`, `retire_world`); the numbers go on, so an old one is never reused while
/// the game runs.
#[derive(Default)]
pub(crate) struct Passages {
    /// The server's passages, by level, then by chunk ([`Passage::chunk`]).
    levels: FxHashMap<DimensionKey, LevelPassages>,
    /// Where each of the server's passages is.
    index: FxHashMap<PassageId, (DimensionKey, [i32; 2])>,
    /// The last number given; numbers start at 1 and are never reused.
    last: u64,
    /// The passages whose change the clients have not all been told, one entry each: a
    /// live passage not told to every client yet, or a removed one some were told of. So it
    /// holds at most the live passages and those told before their removal.
    dirty: FxHashMap<PassageId, Dirty>,
    /// A client's copy: what its server told it of, kept with the chunk.
    pub(super) held: FxHashMap<PassageId, Passage>,
    /// A client's crossing that waits for the server's position packet
    /// (`native_passage_cross.rs`).
    pub(super) crossing: Option<PassageId>,
    /// The server's refusal of the client's last crossing, until the next.
    pub(super) refused: Option<(PassageId, mod_api::PassageCrossRefusal)>,
}

#[derive(Default)]
struct LevelPassages {
    count: u32,
    chunks: FxHashMap<[i32; 2], Vec<(PassageId, Passage)>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dirty {
    /// Registered and not told to every client tracking its chunk; `told` once a chunk's
    /// sync gave it to one, so a removal must be told too.
    Added { told: bool },
    /// Removed from this level and chunk after the clients were told of it.
    Removed(DimensionKey, [i32; 2]),
}

/// Why a client did not keep a passage its server sent (`remote_passage_sync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeldRefusal {
    /// Not a passage the server could have registered.
    Bad(Refused),
    /// Its chunk is not one the client holds.
    ChunkNotHeld,
    /// The client already holds a level's worth (256).
    Full,
}

impl Passages {
    /// Level `key` closed (`LevelEvent.Unload`): its passages and their untold changes go.
    pub(in crate::game) fn retire_level(&mut self, key: DimensionKey) {
        if self.levels.remove(&key).is_none() && self.dirty.is_empty() {
            return;
        }
        self.index.retain(|_, (level, _)| *level != key);
        let index = &self.index;
        self.dirty.retain(|id, dirty| match dirty {
            Dirty::Added { .. } => index.contains_key(id),
            Dirty::Removed(level, _) => *level != key,
        });
    }

    /// The world opened, closed or failed: every passage and change goes, the server's and
    /// a client's copy, but not the numbering.
    pub(in crate::game) fn retire_world(&mut self) {
        self.levels.clear();
        self.index.clear();
        self.dirty.clear();
        self.held.clear();
        self.crossing = None;
        self.refused = None;
    }

    /// A new hub (the LAN opened again) records the chunks it sends from its start while a
    /// passage lives, so a chunk it sends before the next `flush_passages` carries them.
    pub(in crate::game) fn record_on(&self, hub: &mut horizon_client::lan::hub::Hub) {
        if !self.index.is_empty() {
            hub.chunk_watches.record_for_passages();
        }
    }

    /// The server's passage `id`, if level `key` holds it.
    pub(super) fn find(&self, key: DimensionKey, id: PassageId) -> Option<Passage> {
        let &(at, chunk) = self.index.get(&id).filter(|(at, _)| *at == key)?;
        let list = self.levels.get(&at)?.chunks.get(&chunk)?;
        list.iter().find(|(held, _)| *held == id).map(|(_, p)| *p)
    }
}

impl Game<'_> {
    /// `LevelRef::register_passage`: checks `passage`, numbers it and keeps it under its
    /// chunk; the clients holding that chunk hear of it in `flush_passages`.
    pub(super) fn level_register_passage(
        &mut self,
        level: LevelRef,
        passage: Passage,
    ) -> Result<PassageId, Refused> {
        self.native_level_world_result(level)?;
        check(&passage)?;
        if let Some(to) = passage.destination_level {
            let open =
                mod_api::__private::dimension_id(to).is_some_and(|id| self.level(id).is_some());
            if to == level.dimension() || !open {
                return Err(Refused::UnknownLevel);
            }
        }
        let chunk = passage.chunk();
        let passages = &mut self.passages;
        let held = passages.levels.entry(level.dimension()).or_default();
        if held.count >= MAX_PER_LEVEL {
            return Err(Refused::LevelFull {
                limit: MAX_PER_LEVEL,
            });
        }
        if held.chunks.get(&chunk).map_or(0, Vec::len) >= MAX_PER_CHUNK as usize {
            return Err(Refused::ChunkFull {
                limit: MAX_PER_CHUNK,
            });
        }
        let Some(next) = passages.last.checked_add(1) else {
            return Err(Refused::NoIdsLeft);
        };
        passages.last = next;
        let id = PassageId::from_raw(next);
        held.chunks.entry(chunk).or_default().push((id, passage));
        held.count += 1;
        passages.index.insert(id, (level.dimension(), chunk));
        passages.dirty.insert(id, Dirty::Added { told: false });
        Ok(id)
    }

    /// `LevelRef::remove_passage`: true when `id` was one of the level's passages. The
    /// clients holding its chunk hear it is gone in `flush_passages`, unless they were never
    /// told of it.
    pub(super) fn level_remove_passage(&mut self, level: LevelRef, id: PassageId) -> bool {
        if self.native_level_world_result(level).is_err() {
            return false;
        }
        let passages = &mut self.passages;
        let key = level.dimension();
        let Some(&(at, chunk)) = passages.index.get(&id).filter(|(at, _)| *at == key) else {
            return false;
        };
        passages.index.remove(&id);
        if let Some(held) = passages.levels.get_mut(&at) {
            if let Some(list) = held.chunks.get_mut(&chunk) {
                list.retain(|(held, _)| *held != id);
                if list.is_empty() {
                    held.chunks.remove(&chunk);
                }
            }
            held.count -= 1;
        }
        if passages.dirty.remove(&id) != Some(Dirty::Added { told: false }) {
            passages.dirty.insert(id, Dirty::Removed(at, chunk));
        }
        true
    }

    /// The changes since the last call, by number, told to the Horizon clients that track
    /// the passage's chunk (`ChunkMap.isChunkTracked`). While a passage lives, the hub
    /// records the chunks it sends (`ChunkWatchLog::record_for_passages`), a new hub after
    /// the LAN reopens too, so a client that gets the chunk later hears of it with the
    /// chunk. Kept for the next call while the hub is lent out.
    pub(in crate::game) fn flush_passages(&mut self) {
        let Some(host) = self.lan.as_mut() else {
            return;
        };
        let hub = &mut host.hub;
        if !self.passages.index.is_empty() {
            hub.chunk_watches.record_for_passages();
        }
        if self.passages.dirty.is_empty() {
            return;
        }
        let passages = &mut self.passages;
        let mut changes: Vec<_> = passages.dirty.drain().collect();
        changes.sort_unstable_by_key(|(id, _)| *id);
        for (id, dirty) in changes {
            let (key, chunk, message) = match dirty {
                Dirty::Added { .. } => {
                    let Some(&(key, chunk)) = passages.index.get(&id) else {
                        continue;
                    };
                    let Some(p) = passages.find(key, id) else {
                        continue;
                    };
                    if p.destination_level.is_some() {
                        continue;
                    }
                    (key, chunk, Message::Add(vec![form(id, &p)]))
                }
                Dirty::Removed(key, chunk) => (key, chunk, Message::Remove(vec![id.raw()])),
            };
            let Some(dimension) = mod_api::__private::dimension_id(key) else {
                continue;
            };
            for g in hub.guests.iter() {
                if g.tracks_chunk(dimension, (chunk[0], chunk[1])) {
                    g.send_passage_sync(&message);
                }
            }
        }
    }

    /// `chunk` of `level` went to player `uuid` (the hub's `chunk_sent`): its passages go
    /// after it, if it has any and the player still tracks it there.
    pub(super) fn send_chunk_passages(&mut self, level: LevelRef, uuid: u128, chunk: [i32; 2]) {
        let Some(list) = self
            .passages
            .levels
            .get(&level.dimension())
            .and_then(|l| l.chunks.get(&chunk))
        else {
            return;
        };
        let Some(host) = self.lan.as_ref() else {
            return;
        };
        let Some(g) = host.hub.guests.iter().find(|g| g.uuid == uuid) else {
            return;
        };
        if !g.tracks_chunk(level.dimension_id(), (chunk[0], chunk[1])) {
            return;
        }
        let told: Vec<_> = list
            .iter()
            .filter(|(_, p)| p.destination_level.is_none())
            .collect();
        if told.is_empty() {
            return;
        }
        let forms = told.iter().map(|(id, p)| form(*id, p)).collect();
        g.send_passage_sync(&Message::Add(forms));
        for (id, _) in told {
            if let Some(Dirty::Added { told }) = self.passages.dirty.get_mut(id) {
                *told = true;
            }
        }
    }

    /// A `horizon:passage_sync` payload the server sent the window. Each passage is checked
    /// as the server checks a registration, and kept only for a chunk the window holds and
    /// within a level's 256; the refused ones are logged and returned with their number.
    pub(super) fn remote_passage_sync(&mut self, data: &[u8]) -> Vec<(u64, HeldRefusal)> {
        let message = match horizon_protocol::passage_sync::decode(data) {
            Ok(message) => message,
            Err(e) => {
                log::debug!("Horizon: a bad passage sync: {e}");
                return Vec::new();
            }
        };
        let mut refused = Vec::new();
        match message {
            Message::Add(forms) => {
                for f in forms {
                    if let Err(why) = self.hold_passage(&f) {
                        log::debug!("Horizon: passage {} not kept: {why:?}", f.id);
                        refused.push((f.id, why));
                    }
                }
            }
            Message::Remove(ids) => {
                for id in ids {
                    self.passages.held.remove(&PassageId::from_raw(id));
                }
            }
            Message::Refused { id, reason } => self.remote_passage_refused(id, reason),
        }
        refused
    }

    fn hold_passage(&mut self, f: &PassageForm) -> Result<(), HeldRefusal> {
        let p = passage(f);
        check(&p).map_err(HeldRefusal::Bad)?;
        let [x, z] = p.chunk();
        if !self.world.chunks.contains_key(&(x, z)) {
            return Err(HeldRefusal::ChunkNotHeld);
        }
        let held = &mut self.passages.held;
        let id = PassageId::from_raw(f.id);
        if !held.contains_key(&id) && held.len() >= MAX_PER_LEVEL as usize {
            return Err(HeldRefusal::Full);
        }
        held.insert(id, p);
        Ok(())
    }

    /// The window forgot chunk `(x, z)`: the passages of that chunk go with it.
    pub(super) fn forget_chunk_passages(&mut self, x: i32, z: i32) {
        if !self.passages.held.is_empty() {
            self.passages.held.retain(|_, p| p.chunk() != [x, z]);
        }
    }
}

/// The refusal for a passage that is not a rectangle the engine can carry a player through.
fn check(p: &Passage) -> Result<(), Refused> {
    let parts = |v: Vec3| [v.x, v.y, v.z];
    let finite = [p.origin, p.axis_w, p.axis_h, p.destination]
        .into_iter()
        .flat_map(parts)
        .chain([p.width, p.height])
        .all(f64::is_finite);
    if !finite {
        return Err(Refused::NotFinite);
    }
    let dot = |a: Vec3, b: Vec3| a.x * b.x + a.y * b.y + a.z * b.z;
    let (w, h) = (p.axis_w, p.axis_h);
    if (dot(w, w) - 1.0).abs() > AXIS_TOLERANCE
        || (dot(h, h) - 1.0).abs() > AXIS_TOLERANCE
        || dot(w, h).abs() > AXIS_TOLERANCE
    {
        return Err(Refused::BadAxes);
    }
    let side = |s: f64| s > 0.0 && s <= f64::from(MAX_SIDE);
    if !side(p.width) || !side(p.height) {
        return Err(Refused::BadSize { max: MAX_SIDE });
    }
    let ends = [(p.origin, w, h), (p.destination, p.turned(w), p.turned(h))];
    for (centre, w, h) in ends {
        for (sw, sh) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
            let (a, b) = (sw * p.width, sh * p.height);
            let corner = [
                centre.x + w.x * a + h.x * b,
                centre.y + w.y * a + h.y * b,
                centre.z + w.z * a + h.z * b,
            ];
            if corner[0].abs() > HORIZONTAL_LIMIT
                || corner[2].abs() > HORIZONTAL_LIMIT
                || corner[1].abs() > VERTICAL_LIMIT
            {
                return Err(Refused::OutsideWorld);
            }
        }
    }
    Ok(())
}

fn turn_index(turn: PassageTurn) -> u8 {
    match turn {
        PassageTurn::Clockwise90 => 1,
        PassageTurn::Clockwise180 => 2,
        PassageTurn::Counterclockwise90 => 3,
        _ => 0,
    }
}

fn form(id: PassageId, p: &Passage) -> PassageForm {
    let v = |v: Vec3| [v.x, v.y, v.z];
    PassageForm {
        id: id.raw(),
        origin: v(p.origin),
        axis_w: v(p.axis_w),
        axis_h: v(p.axis_h),
        width: p.width,
        height: p.height,
        destination: v(p.destination),
        turn: turn_index(p.turn),
    }
}

fn passage(f: &PassageForm) -> Passage {
    let v = |[x, y, z]: [f64; 3]| Vec3::new(x, y, z);
    Passage {
        origin: v(f.origin),
        axis_w: v(f.axis_w),
        axis_h: v(f.axis_h),
        width: f.width,
        height: f.height,
        destination: v(f.destination),
        turn: match f.turn {
            1 => PassageTurn::Clockwise90,
            2 => PassageTurn::Clockwise180,
            3 => PassageTurn::Counterclockwise90,
            _ => PassageTurn::None,
        },
        destination_level: None,
    }
}

#[cfg(test)]
pub(in crate::game) mod tests {
    use super::{Refused, check};
    
    
    
    
    
    
    use mod_api::{Passage, PassageTurn, Vec3};
    

    /// A 2 by 3 doorway facing south at (0.5, 65.5, 8.5) in chunk (0, 0), coming out 100
    /// blocks east, turned a clockwise quarter.
    pub(in crate::game) fn doorway() -> Passage {
        Passage {
            origin: Vec3::new(0.5, 65.5, 8.5),
            axis_w: Vec3::new(1.0, 0.0, 0.0),
            axis_h: Vec3::new(0.0, 1.0, 0.0),
            width: 2.0,
            height: 3.0,
            destination: Vec3::new(100.5, 65.5, 8.5),
            turn: PassageTurn::Clockwise90,
            destination_level: None,
        }
    }




    /// The doorway passes; each way of not being a finite rectangle with unit axes at a
    /// right angle, sides in (0, 32] and corners inside vanilla's clamps is refused by name,
    /// at either end.
    #[test]
    fn a_passage_that_is_not_a_finite_rectangle_inside_the_world_is_refused() {
        assert_eq!(check(&doorway()), Ok(()));
        let with = |change: fn(&mut Passage)| {
            let mut p = doorway();
            change(&mut p);
            check(&p)
        };
        assert_eq!(with(|p| p.origin.y = f64::NAN), Err(Refused::NotFinite));
        assert_eq!(with(|p| p.height = f64::INFINITY), Err(Refused::NotFinite));
        assert_eq!(
            with(|p| p.axis_w = Vec3::new(2.0, 0.0, 0.0)),
            Err(Refused::BadAxes)
        );
        assert_eq!(
            with(|p| p.axis_h = Vec3::new(0.6, 0.8, 0.0)),
            Err(Refused::BadAxes)
        );
        assert_eq!(with(|p| p.width = 0.0), Err(Refused::BadSize { max: 32 }));
        assert_eq!(with(|p| p.height = -1.0), Err(Refused::BadSize { max: 32 }));
        assert_eq!(with(|p| p.width = 32.5), Err(Refused::BadSize { max: 32 }));
        assert_eq!(with(|p| p.width = 32.0), Ok(()));
        // The far side's corner: 29,999,999.5 + 1 east is past 30,000,000.
        assert_eq!(
            with(|p| p.destination.x = 29_999_999.5),
            Ok(()),
            "turned a quarter, the width runs north-south there"
        );
        assert_eq!(
            with(|p| {
                p.destination.x = 29_999_999.5;
                p.turn = PassageTurn::None;
            }),
            Err(Refused::OutsideWorld)
        );
        assert_eq!(
            with(|p| p.origin.z = -30_000_000.5),
            Err(Refused::OutsideWorld)
        );
        assert_eq!(
            with(|p| p.origin.y = 20_000_000.0),
            Err(Refused::OutsideWorld)
        );
    }


}
