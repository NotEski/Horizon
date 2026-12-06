//! `player_send_entity_data`: one viewer is sent different data for an entity than the others.
use super::Game;
use horizon_core::nbt::{Limits, Tag, write_network};
use horizon_protocol::{
    entity_data::{Value, serializer},
    packets::play::{self, Clientbound as C},
};
use mod_api::{EntityRef, EntityViewData, EntityViewError as Error, PlayerRef, Pose};

/// `Pose.id()` as `EntityDataSerializers.POSE` writes it (the `Pose` enum's order).
fn pose_id(pose: Pose) -> i32 {
    match pose {
        Pose::Standing => 0,
        Pose::FallFlying => 1,
        Pose::Sleeping => 2,
        Pose::Swimming => 3,
        Pose::SpinAttack => 4,
        Pose::Crouching => 5,
        Pose::LongJumping => 6,
        Pose::Dying => 7,
        Pose::Croaking => 8,
        Pose::UsingTongue => 9,
        Pose::Sitting => 10,
        Pose::Roaring => 11,
        Pose::Sniffing => 12,
        Pose::Emerging => 13,
        Pose::Digging => 14,
        Pose::Sliding => 15,
        Pose::Shooting => 16,
        Pose::Inhaling => 17,
    }
}

/// Whether the packet writer carries `tag` and the client reads it back under vanilla's limits:
/// a string over 65,535 modified UTF-8 bytes or a tag past the network limits is not written (an
/// End tag goes out instead), and the written bytes must fit the 2 MiB `NbtAccounter` heap quota
/// (`from_network_bytes(.., None)` accounts it). That quota is also far below the packet size cap.
fn network_encodable(tag: &Tag) -> bool {
    write_network(tag, Limits::network())
        .ok()
        .and_then(|bytes| Tag::from_network_bytes(&bytes, None).ok())
        .is_some()
}

/// Whether the whole encoded packet (id varint included) fits one frame with compression off,
/// the strictest case: a longer one fails framing and the sender closes the connection.
fn fits_frame(packet: &C) -> bool {
    packet.encode().len() <= horizon_protocol::frame::MAX_FRAME
}

impl Game<'_> {
    /// The entity's data entries as `data` names them, ordered by index as the client reads
    /// them, or why there are none.
    fn entity_view_values(&self, data: &EntityViewData) -> Result<Vec<(u8, i32, Value)>, Error> {
        if data.custom_name.is_some() && data.remove_custom_name {
            return Err(Error::Conflict);
        }
        let mut values = Vec::new();
        if let Some(flags) = data.flags {
            values.push((0, serializer::BYTE, Value::Byte(flags as i8)));
        }
        if let Some(name) = &data.custom_name {
            let tag = self.text_to_nbt(name).map_err(Error::Text)?;
            if !network_encodable(&tag) {
                return Err(Error::TooLarge);
            }
            values.push((2, serializer::OPTIONAL_COMPONENT, Value::OptText(Some(tag))));
        } else if data.remove_custom_name {
            values.push((2, serializer::OPTIONAL_COMPONENT, Value::OptText(None)));
        }
        if let Some(visible) = data.custom_name_visible {
            values.push((3, serializer::BOOLEAN, Value::Bool(visible)));
        }
        if let Some(pose) = data.pose {
            values.push((6, serializer::POSE, Value::Id(pose_id(pose))));
        }
        if values.is_empty() {
            return Err(Error::Empty);
        }
        Ok(values)
    }

    /// Sends the viewer's client one `SetEntityData` for the entity, with the server's state
    /// untouched.
    pub(super) fn player_send_entity_data(
        &mut self,
        viewer: PlayerRef,
        entity: EntityRef,
        data: EntityViewData,
    ) -> Result<(), Error> {
        if !self.is_logical_server() {
            return Err(Error::Client);
        }
        let epoch = self.native_lifecycle.epoch();
        if epoch != Some(viewer.entity().epoch()) {
            return Err(Error::Stale);
        }
        let reachable = self.native_acting_player() == Some(viewer)
            || self.online_player_record(viewer).is_some();
        if !reachable {
            return Err(Error::Stale);
        }
        if epoch != Some(entity.epoch()) || self.native_entity_target(entity).is_none() {
            return Err(Error::StaleEntity);
        }
        let id = i32::try_from(entity.id()).map_err(|_| Error::StaleEntity)?;
        let values = self.entity_view_values(&data)?;
        let packet = C::SetEntityData(play::SetEntityData { id, values });
        if !fits_frame(&packet) {
            return Err(Error::TooLarge);
        }
        if self.native_send(viewer.uuid(), packet) {
            Ok(())
        } else {
            Err(Error::NoConnection)
        }
    }
}

#[cfg(test)]
mod tests {
    
    use super::*;
    
    
    

    /// A name the network encoding cannot carry is refused; an ordinary one passes.
    #[test]
    fn a_name_over_the_string_limit_is_not_encodable() {
        assert!(network_encodable(&Tag::String(
            "a".repeat(65_535).as_str().into()
        )));
        assert!(!network_encodable(&Tag::String(
            "a".repeat(70_000).as_str().into()
        )));
        // Modified UTF-8 writes NUL as two bytes, so this is 70,000 bytes in 35,000 chars.
        assert!(!network_encodable(&Tag::String(
            "\0".repeat(35_000).as_str().into()
        )));
    }

    /// A shallow name of valid multibyte strings passes the NBT check yet its whole packet is over the
    /// frame limit, so it is refused.
    #[test]
    fn a_name_whose_packet_exceeds_the_frame_is_too_large() {
        // 31 strings of 21,845 euro signs (65,535 bytes each) and one of 65,495 bytes: 2,097,150
        // bytes of network NBT, within the 2 MiB write limit and, at 2 heap bytes per char, the
        // heap quota too, but with the packet headers over the frame cap.
        let euros = |n| "\u{20ac}".repeat(n);
        let mut parts: Vec<Tag> = (0..31)
            .map(|_| Tag::String(euros(21_845).as_str().into()))
            .collect();
        parts.push(Tag::String(format!("{}aa", euros(21_831)).as_str().into()));
        let name = Tag::List(parts);
        assert!(network_encodable(&name));
        let small = C::SetEntityData(play::SetEntityData {
            id: 1,
            values: vec![(2, 6, Value::OptText(Some(Tag::String("x".into()))))],
        });
        assert!(fits_frame(&small));
        let big = C::SetEntityData(play::SetEntityData {
            id: 1,
            values: vec![(2, 6, Value::OptText(Some(name)))],
        });
        assert!(!fits_frame(&big));
    }

}
