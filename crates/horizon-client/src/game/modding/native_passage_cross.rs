//! Crossing a passage within a level (arismoko/horizon#3775, docs/modding/src/how-to/passages.md): the client
//! moves its own player through (`ClientHost::cross_passage`) and tells its server the passage
//! and where it crossed from; the server checks that move as any move (the hub,
//! `lan/hub/passage_cross.rs`), finds the passage, asks the mods (`player_passage_cross`),
//! works out where the player comes out itself and follows with a position packet that
//! changes nothing, or puts the player back.
use super::Game;
use horizon_client::lan::hub::passage_cross::{REACH, crossing_source, refusal_named};
use horizon_core::geometry::Vec3 as Motion;
use horizon_protocol::packets::{configuration::CustomPayload, play::Serverbound as S};
use horizon_protocol::passage_sync::{CROSS_CHANNEL, Cross, decode_cross, encode_cross};
use mod_api::{
    Passage, PassageCrossError as Error, PassageCrossRefusal as Refusal, PassageId, PassageTurn,
    Vec3,
};

/// Where `point` comes out of `p`: as far from the destination, turned, as it is from the
/// opening's centre (Immersive Portals' `Portal.transformPoint`).
fn carried(p: &Passage, point: [f64; 3]) -> [f64; 3] {
    let o = p.origin;
    let d = p.turned(Vec3::new(point[0] - o.x, point[1] - o.y, point[2] - o.z));
    [
        p.destination.x + d.x,
        p.destination.y + d.y,
        p.destination.z + d.z,
    ]
}

/// `v` turned with `p`, as a velocity is (`TeleportationUtil.transformEntityVelocity`).
fn turned(p: &Passage, [x, y, z]: [f64; 3]) -> [f64; 3] {
    let v = p.turned(Vec3::new(x, y, z));
    [v.x, v.y, v.z]
}

/// The yaw `p` adds, in degrees: a clockwise quarter turn takes a look south (0) to west (90).
fn yaw_turn(p: &Passage) -> f32 {
    match p.turn {
        PassageTurn::Clockwise90 => 90.0,
        PassageTurn::Clockwise180 => 180.0,
        PassageTurn::Counterclockwise90 => -90.0,
        _ => 0.0,
    }
}

/// Whether `point` is within [`REACH`] of the nearest point of `p`'s opening (Immersive
/// Portals' `getDistanceToNearestPointInPortal`).
fn within_reach(p: &Passage, point: [f64; 3]) -> bool {
    let o = p.origin;
    let d = [point[0] - o.x, point[1] - o.y, point[2] - o.z];
    let dot = |a: Vec3| d[0] * a.x + d[1] * a.y + d[2] * a.z;
    let w = dot(p.axis_w).clamp(-p.width / 2.0, p.width / 2.0);
    let h = dot(p.axis_h).clamp(-p.height / 2.0, p.height / 2.0);
    let nearest = [0, 1, 2].map(|k| {
        let (aw, ah) = (
            [p.axis_w.x, p.axis_w.y, p.axis_w.z],
            [p.axis_h.x, p.axis_h.y, p.axis_h.z],
        );
        d[k] - aw[k] * w - ah[k] * h
    });
    let reach = f64::from(REACH);
    nearest.iter().map(|v| v * v).sum::<f64>() <= reach * reach
}

/// The chunk holding `point`.
fn chunk_of(point: [f64; 3]) -> (i32, i32) {
    (
        (point[0].floor() as i32) >> 4,
        (point[2].floor() as i32) >> 4,
    )
}

impl Game<'_> {
    /// `ClientHost::cross_passage`: the window's player comes out of `passage` with its
    /// feet, its last tick's place, its velocity and its look carried through, and the
    /// server is told the passage and where the feet were; a payload a mod cancels moves
    /// nothing. Until the server's position packet, the next crossing waits.
    pub(super) fn cross_passage(&mut self, passage: PassageId) -> Result<(), Error> {
        if self.remote.is_none() {
            return Err(Error::Unavailable);
        }
        if self.player.is_none() {
            return Err(Error::NoPlayer);
        }
        if self.passages.crossing.is_some() {
            return Err(Error::Pending);
        }
        if self.riding.is_some() {
            return Err(Error::Riding);
        }
        let p = *self
            .passages
            .held
            .get(&passage)
            .ok_or(Error::UnknownPassage)?;
        let Some(player) = self.player.as_ref() else {
            return Err(Error::NoPlayer);
        };
        let from = [player.position.x, player.position.y, player.position.z];
        if !within_reach(&p, from) {
            return Err(Error::TooFar { limit: REACH });
        }
        // Sent first: a mod's `client_packet_send` may cancel it, and then nothing moves.
        let data = encode_cross(&Cross {
            id: passage.raw(),
            from,
        });
        let payload = S::CustomPayload(CustomPayload {
            channel: CROSS_CHANNEL.into(),
            data,
        });
        if !self.send_play(payload) {
            return Err(Error::Cancelled);
        }
        // The send hook's listeners only read the host: the player is still there.
        let player = self.player.as_mut().expect("checked above");
        let [x, y, z] = carried(&p, from);
        player.position = Motion::new(x, y, z);
        let v = player.velocity;
        let [vx, vy, vz] = turned(&p, [v.x, v.y, v.z]);
        player.velocity = Motion::new(vx, vy, vz);
        let o = self.previous_position;
        let [ox, oy, oz] = carried(&p, [o.x, o.y, o.z]);
        self.previous_position = Motion::new(ox, oy, oz);
        let turn = yaw_turn(&p);
        self.yaw += turn;
        self.rope_rot_old.0 += turn;
        self.passages.crossing = Some(passage);
        self.passages.refused = None;
        Ok(())
    }

    /// `ClientHost::last_passage_refusal`.
    pub(super) fn last_passage_refusal(&self) -> Option<(PassageId, Refusal)> {
        self.passages.refused
    }

    /// The server refused the window's crossing of passage `id`: the reason is kept for
    /// the mods, and the position packet that follows puts the player back.
    pub(super) fn remote_passage_refused(&mut self, id: u64, reason: u8) {
        let Some(why) = refusal_named(reason) else {
            log::debug!("Horizon: a passage refusal this build does not know: {reason}");
            return;
        };
        self.passages.refused = Some((PassageId::from_raw(id), why));
    }

    /// A guest's crossing that passed the hub's move check (`Hub::passage_leg`), decided
    /// from the `from` it names (`decide_passage_cross`): the hub then follows to where the
    /// server works out the player comes out. Otherwise refused by name, and the player is
    /// put back where the server has it.
    pub(in crate::game) fn guest_passage_cross(&mut self, conn: u32, data: &[u8]) {
        let Ok(cross) = decode_cross(data) else {
            return;
        };
        let id = PassageId::from_raw(cross.id);
        let Some(gi) = self
            .lan
            .as_ref()
            .and_then(|host| host.hub.guests.iter().position(|g| g.conn == conn))
        else {
            return;
        };
        let from = crossing_source(cross.from);
        let decided = self.decide_passage_cross(gi, id, from);
        let host = self.lan.as_mut().expect("the guest was found in the hub");
        match decided {
            Ok((p, to)) => host
                .hub
                .follow_passage(gi, to, yaw_turn(&p), |v| turned(&p, v)),
            Err(why) => host.hub.refuse_passage(gi, cross.id, why),
        }
    }

    /// Guest `gi`'s crossing of `id` from `from`: the whole check, the veto, the whole
    /// check again (a listener that removed the passage, moved the player or made it
    /// ineligible refuses the crossing), and only then where the player comes out, whose
    /// chunk must be loaded and tracked too (ruling 10 on arismoko/horizon#3775: the server computes `to`
    /// after the veto).
    fn decide_passage_cross(
        &mut self,
        gi: usize,
        id: PassageId,
        from: [f64; 3],
    ) -> Result<(Passage, [f64; 3]), Refusal> {
        self.check_passage_cross(gi, id, from)?;
        let host = self.lan.as_ref().expect("checked");
        let g = &host.hub.guests[gi];
        let epoch = self
            .native_lifecycle
            .epoch()
            .ok_or(Refusal::UnknownPassage)?;
        let player = mod_api::__private::game::player_ref(
            mod_api::EntityRef::new(epoch, g.entity_id as u32),
            g.uuid,
        );
        let mut cancel = false;
        let at = Vec3::new(from[0], from[1], from[2]);
        self.native_player_passage_cross(player, id, at, &mut cancel);
        if cancel {
            return Err(Refusal::Vetoed);
        }
        let p = self.check_passage_cross(gi, id, from)?;
        let to = carried(&p, from);
        if !self.guest_holds_chunk(gi, chunk_of(to)) {
            return Err(Refusal::FarEndNotTracked);
        }
        Ok((p, to))
    }

    /// Whether guest `gi` may cross `id` from `from` before the destination is worked out:
    /// eligible as the hub's leg checks it (`Hub::passage_refusal`), at `from` on the
    /// server, the passage its level's, `from` within reach, and the opening's chunk and
    /// the destination's loaded and tracked for the guest. The passage, or why not.
    fn check_passage_cross(
        &self,
        gi: usize,
        id: PassageId,
        from: [f64; 3],
    ) -> Result<Passage, Refusal> {
        let host = self.lan.as_ref().ok_or(Refusal::UnknownPassage)?;
        let g = &host.hub.guests[gi];
        if let Some(why) = host.hub.passage_refusal(gi) {
            return Err(why);
        }
        if g.position != from {
            return Err(Refusal::MoveRefused);
        }
        let level = self.level(&g.dimension).ok_or(Refusal::UnknownPassage)?;
        let p = self
            .passages
            .find(level.dimension(), id)
            .ok_or(Refusal::UnknownPassage)?;
        if p.destination_level.is_some() {
            return Err(Refusal::FarLevel);
        }
        if !within_reach(&p, from) {
            return Err(Refusal::TooFar { limit: REACH });
        }
        let [cx, cz] = p.chunk();
        if !self.guest_holds_chunk(gi, (cx, cz)) {
            return Err(Refusal::NearEndNotTracked);
        }
        let d = p.destination;
        if !self.guest_holds_chunk(gi, chunk_of([d.x, d.y, d.z])) {
            return Err(Refusal::FarEndNotTracked);
        }
        Ok(p)
    }

    /// Whether the server holds `chunk` in guest `gi`'s level and the guest tracks it.
    fn guest_holds_chunk(&self, gi: usize, chunk: (i32, i32)) -> bool {
        let Some(host) = self.lan.as_ref() else {
            return false;
        };
        let g = &host.hub.guests[gi];
        g.tracks_chunk(&g.dimension, chunk)
            && g.dimension == self.dim.id()
            && self.world.chunks.contains_key(&chunk)
    }
}

#[cfg(test)]
mod tests {
    
    use super::super::native_passages::tests::doorway;
    use super::{carried, turned, within_reach, yaw_turn};
    
    
    
    
    
    
    
    use mod_api::{Passage, Vec3};
    

    /// The doorway comes out 24 blocks east, turned a clockwise quarter.
    fn near_doorway() -> Passage {
        Passage {
            destination: Vec3::new(24.5, 65.5, 8.5),
            ..doorway()
        }
    }

    /// A point and a velocity come out turned about the far side's centre; the look turns
    /// a quarter; reach is 20 blocks from the nearest point of the opening, past its edges too.
    #[test]
    fn a_crossing_carries_the_feet_the_motion_and_the_look() {
        let p = near_doorway();
        assert_eq!(carried(&p, [0.5, 65.0, 8.25]), [24.75, 65.0, 8.5]);
        assert_eq!(carried(&p, [1.5, 66.0, 9.0]), [24.0, 66.0, 9.5]);
        assert_eq!(turned(&p, [0.0, -0.0784, 0.25]), [-0.25, -0.0784, 0.0]);
        assert_eq!(yaw_turn(&p), 90.0);
        // The opening runs x -0.5..1.5, y 64..67 in the plane z = 8.5.
        assert!(within_reach(&p, [0.5, 65.0, 28.5]));
        assert!(!within_reach(&p, [0.5, 65.0, 28.51]));
        assert!(within_reach(&p, [21.5, 65.5, 8.5]));
        assert!(!within_reach(&p, [21.6, 65.5, 8.5]));
        assert!(!within_reach(&p, [13.5, 79.0, 20.5]));
    }









}
