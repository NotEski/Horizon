use super::*;

impl Game<'_> {
    /// The time of day and the rain and thunder levels this client draws with, `partial` ticks past
    /// the last tick: the level's (or PvP & HUD's) as they come in. A client mod may set them to
    /// show this player another time or weather; only the picture follows.
    pub(in crate::game) fn native_sky_environment(
        &self,
        partial: f32,
        day_time: &mut i64,
        rain: &mut f32,
        thunder: &mut f32,
    ) {
        self.fire_sky_environment(partial, day_time, rain, thunder);
    }
}

