//! The tick's spare time, as mods read it (`MinecraftServer.haveTime`).
use super::Game;
use std::time::Instant;

impl Game<'_> {
    /// `MinecraftServer.haveTime`: the current server tick has not reached the
    /// moment the next one is due. A client, and a server outside a scheduled
    /// tick, always has time, as NeoForge's client `LevelTickEvent.hasTime` does.
    pub(super) fn server_has_time(&self) -> bool {
        !self.is_logical_server()
            || self
                .server_tick_deadline
                .is_none_or(|end| Instant::now() < end)
    }
}

#[cfg(test)]
mod tests {
    
    
    
    


}
