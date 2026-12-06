//! `entity_range_percent`: the entity broadcast range the server hosts with.
use super::Game;

impl Game<'_> {
    /// The hosted server's entity broadcast range in percent (`hub.entity_range_percent`),
    /// 100 when no server hosts a world.
    pub(super) fn entity_range_percent(&self) -> i32 {
        self.lan
            .as_ref()
            .map_or(100, |host| host.hub.entity_range_percent)
    }
}

#[cfg(test)]
mod tests {
    

}
