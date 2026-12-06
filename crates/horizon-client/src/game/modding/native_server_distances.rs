//! What a server mod reads of the tick times and sets of the view and simulation distance.
use super::Game;

impl Game<'_> {
    /// `MinecraftServer.getTickTimesNanos`.
    pub(super) fn tick_times(&self) -> Vec<u64> {
        self.clock.tick_times()
    }
    /// `PlayerList.getViewDistance`.
    pub(super) fn server_view_distance(&self) -> Option<i32> {
        Some(self.lan.as_ref()?.hub.config.view_distance)
    }
    /// `PlayerList.getSimulationDistance`.
    pub(super) fn server_simulation_distance(&self) -> Option<i32> {
        Some(self.lan.as_ref()?.hub.config.simulation_distance)
    }
    /// `PlayerList.setViewDistance` on a dedicated server; the tickets read the settings.
    pub(super) fn server_set_view_distance(&mut self, distance: i32) -> bool {
        if !(2..=32).contains(&distance) || self.options.dedicated.is_none() || self.lan.is_none() {
            return false;
        }
        self.set_view_distance(distance);
        self.settings.render_distance = distance;
        true
    }
    /// `PlayerList.setSimulationDistance` on a dedicated server.
    pub(super) fn server_set_simulation_distance(&mut self, distance: i32) -> bool {
        if !(2..=32).contains(&distance) || self.options.dedicated.is_none() || self.lan.is_none() {
            return false;
        }
        self.set_simulation_distance(distance);
        self.settings.simulation_distance = distance;
        true
    }
}

#[cfg(test)]
mod tests {
    

}
