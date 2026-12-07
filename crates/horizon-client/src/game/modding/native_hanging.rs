//! Turning hanging entities for mods: a painting's or item frame's facing
//! (`entity_set_hanging_direction`, read back by `entity_hanging_direction`) and an item frame's
//! item (`entity_set_item_frame_rotation`, read back by `entity_item_frame_rotation`), and the
//! same facing and turn on the compound of one that is not spawned yet (`hanging_nbt_*`).
use super::{Game, commands::Target};
use horizon_core::geometry::Direction;
use horizon_core::nbt::{Compound, JavaString, Tag};
use mod_api::EntityRef;

impl Game<'_> {
    /// `HangingEntity.getDirection`: the facing a frame or painting keeps, read back from its data value.
    pub(in crate::game) fn entity_hanging_direction(&self, entity: EntityRef) -> Option<Direction> {
        match self.native_entity_target(entity)? {
            Target::Frame(id) => {
                let frame = self.item_frames.iter().find(|f| f.id == id)?;
                direction_from_3d(frame.facing)
            }
            Target::Painting(id) => {
                let painting = self.paintings.iter().find(|p| p.id == id)?;
                direction_from_2d(painting.facing)
            }
            _ => None,
        }
    }

    /// `HangingEntity.setDirection`: the facing, from which the yaw, pitch and bounds follow.
    pub(in crate::game) fn entity_set_hanging_direction(
        &mut self,
        entity: EntityRef,
        direction: Direction,
    ) -> bool {
        let pos = match self.native_entity_target(entity) {
            Some(Target::Frame(id)) => {
                let Some(frame) = self.item_frames.iter_mut().find(|f| f.id == id) else {
                    return false;
                };
                frame.facing = data_3d(direction);
                frame.pos
            }
            Some(Target::Painting(id)) => {
                let Some(facing) = data_2d(direction) else {
                    return false;
                };
                let Some(painting) = self.paintings.iter_mut().find(|p| p.id == id) else {
                    return false;
                };
                painting.facing = facing;
                painting.pos
            }
            _ => return false,
        };
        self.world.modified.insert((pos[0] >> 4, pos[2] >> 4));
        true
    }

    /// `ItemFrame.getRotation`: the turn of the item, 0 to 7.
    pub(in crate::game) fn entity_item_frame_rotation(&self, entity: EntityRef) -> Option<u8> {
        let Target::Frame(id) = self.native_entity_target(entity)? else {
            return None;
        };
        let frame = self.item_frames.iter().find(|f| f.id == id)?;
        Some(frame.rotation.rem_euclid(8) as u8)
    }

    /// `ItemFrame.setRotation`: `rotation % 8`, then the comparators reading the frame.
    pub(in crate::game) fn entity_set_item_frame_rotation(
        &mut self,
        entity: EntityRef,
        rotation: u8,
    ) -> bool {
        let Some(Target::Frame(id)) = self.native_entity_target(entity) else {
            return false;
        };
        let Some(frame) = self.item_frames.iter_mut().find(|f| f.id == id) else {
            return false;
        };
        frame.rotation = (rotation % 8) as i8;
        let pos = frame.pos;
        self.world.modified.insert((pos[0] >> 4, pos[2] >> 4));
        self.frame_output_changed(pos);
        true
    }

    /// `hanging_nbt_direction`: the facing `nbt` loads with, as `item_frame_from_nbt` and
    /// `painting_placement_from_nbt` read it (a saved byte wraps by the table's length).
    pub(in crate::game) fn hanging_nbt_direction(
        &self,
        kind: &str,
        nbt: &Compound,
    ) -> Option<Direction> {
        let value = |key: &str| match nbt.get(&JavaString::from(key)) {
            Some(Tag::Byte(v)) => i64::from(*v),
            Some(Tag::Short(v)) => i64::from(*v as i8),
            Some(Tag::Int(v)) => i64::from(*v as i8),
            Some(Tag::Long(v)) => i64::from(*v as i8),
            _ => 0,
        };
        match kind {
            "minecraft:item_frame" | "minecraft:glow_item_frame" => {
                direction_from_3d((value("Facing") % 6).unsigned_abs() as u8)
            }
            "minecraft:painting" => direction_from_2d((value("facing") % 4).unsigned_abs() as u8),
            _ => None,
        }
    }

    /// `hanging_nbt_set_direction`: `Facing` (the 3D data value) of a frame, `facing` (the 2D
    /// one) of a painting.
    pub(in crate::game) fn hanging_nbt_set_direction(
        &self,
        kind: &str,
        mut nbt: Compound,
        direction: Direction,
    ) -> Option<Compound> {
        match kind {
            "minecraft:item_frame" | "minecraft:glow_item_frame" => {
                nbt.insert("Facing".into(), Tag::Byte(data_3d(direction) as i8));
            }
            "minecraft:painting" => {
                nbt.insert("facing".into(), Tag::Byte(data_2d(direction)? as i8));
            }
            _ => return None,
        }
        Some(nbt)
    }

    /// `hanging_nbt_set_item_rotation`: `ItemRotation`, wrapped to 0..=7.
    pub(in crate::game) fn hanging_nbt_set_item_rotation(
        &self,
        kind: &str,
        mut nbt: Compound,
        rotation: u8,
    ) -> Option<Compound> {
        if !matches!(kind, "minecraft:item_frame" | "minecraft:glow_item_frame") {
            return None;
        }
        nbt.insert("ItemRotation".into(), Tag::Byte((rotation % 8) as i8));
        Some(nbt)
    }
}

/// `Direction.get3DDataValue`: down 0, up 1, north 2, south 3, west 4, east 5.
fn data_3d(direction: Direction) -> u8 {
    match direction {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    }
}

/// `Direction.get2DDataValue` (south 0, west 1, north 2, east 3), the value a painting keeps;
/// None for up and down.
fn data_2d(direction: Direction) -> Option<u8> {
    match direction {
        Direction::South => Some(0),
        Direction::West => Some(1),
        Direction::North => Some(2),
        Direction::East => Some(3),
        Direction::Down | Direction::Up => None,
    }
}

/// The inverse of `data_3d`; None for a value past 5, which the game never stores.
fn direction_from_3d(value: u8) -> Option<Direction> {
    Some(match value {
        0 => Direction::Down,
        1 => Direction::Up,
        2 => Direction::North,
        3 => Direction::South,
        4 => Direction::West,
        5 => Direction::East,
        _ => return None,
    })
}

/// The inverse of `data_2d`; None for a value past 3.
fn direction_from_2d(value: u8) -> Option<Direction> {
    Some(match value {
        0 => Direction::South,
        1 => Direction::West,
        2 => Direction::North,
        3 => Direction::East,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each facing reads back as the value vanilla stores: `get3DDataValue` and `get2DDataValue`.
    #[test]
    fn a_stored_facing_reads_back_as_its_direction() {
        for (value, direction) in [
            (0, Direction::Down),
            (1, Direction::Up),
            (2, Direction::North),
            (3, Direction::South),
            (4, Direction::West),
            (5, Direction::East),
        ] {
            assert_eq!(data_3d(direction), value);
            assert_eq!(direction_from_3d(value), Some(direction));
        }
        assert_eq!(direction_from_3d(6), None);
        for (value, direction) in [
            (0, Direction::South),
            (1, Direction::West),
            (2, Direction::North),
            (3, Direction::East),
        ] {
            assert_eq!(data_2d(direction), Some(value));
            assert_eq!(direction_from_2d(value), Some(direction));
        }
        assert_eq!(direction_from_2d(4), None);
    }
}
