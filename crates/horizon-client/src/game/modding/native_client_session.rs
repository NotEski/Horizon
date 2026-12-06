//! Read-only projections of the connected client's existing state.

use super::{Game, remote::Remote};
#[cfg(test)]
#[cfg_attr(test, allow(unused_imports))]
use mod_api::prelude::*;
use mod_api::{BlockBreakingState, BlockPos, ClientFrameStats, ClientServer, PlayerRef};

impl Game<'_> {
    fn native_session(&self) -> Option<&Remote> {
        self.native_window().then_some(())?;
        self.native_lifecycle.epoch()?;
        self.remote.as_ref().filter(|remote| remote.logged_in)
    }

    /// The connected server, not a stale reconnect target. None outside a
    /// logged-in client world. External display names are not retained; memory
    /// connections have no address. Friend-invite secrets are redacted.
    pub(super) fn native_client_server(&self) -> Option<ClientServer> {
        let remote = self.native_session()?;
        Some(ClientServer {
            name: self
                .integrated
                .as_ref()
                .map(|server| server.world_name.clone()),
            address: (remote.session.address != "local")
                .then(|| horizon_client::net::shown_address(&remote.session.address)),
            integrated_local: self.integrated.is_some(),
            save_folder: self
                .integrated
                .as_ref()
                .map(|server| server.save_folder.clone()),
        })
    }

    /// The applied language code, not a pending options selection. None outside
    /// a logged-in client world. Read is_paused for the applied pause state.
    pub(super) fn native_client_language(&self) -> Option<String> {
        self.native_session()?;
        Some(horizon_client::lang::code())
    }

    /// `PlayerInfo.getLatency` of the local player in milliseconds, 0 before the server's first
    /// measurement; None outside a logged-in client world or before the server lists the player.
    pub(super) fn native_client_latency(&self) -> Option<u32> {
        self.native_session()?;
        let latency = self.own_latency()?;
        Some(u32::try_from(latency).unwrap_or(0))
    }

    /// The player list as the Tab overlay draws it ([`tab_list`]); None outside a logged-in
    /// client world.
    pub(super) fn native_client_tab_list(&self) -> Option<mod_api::ClientTabList> {
        let remote = self.native_session()?;
        Some(tab_list(
            &remote.listed_tab_players(),
            &self.score.board,
            self.tab_list.header.as_ref(),
            self.tab_list.footer.as_ref(),
        ))
    }

    /// The locator bar's tracked waypoints ([`waypoints`]); None outside a logged-in
    /// client world.
    pub(super) fn native_client_waypoints(&self) -> Option<mod_api::ClientWaypoints> {
        self.native_session()?;
        Some(waypoints(&self.waypoints))
    }

    /// The title, subtitle and action bar on screen now: a title or action bar whose time has
    /// run out reads as None, and a subtitle shows only with its title. None outside a
    /// logged-in client world.
    pub(super) fn native_client_titles(&self) -> Option<mod_api::ClientTitles> {
        use super::api_values::TryIntoApi;
        self.native_session()?;
        let t = &self.titles;
        // A text too deep for the API reads as its plain words rather than dropping the read.
        let text = |text: &horizon_client::text::Text| {
            text.try_into_api()
                .unwrap_or_else(|_| mod_api::Text::literal(text.plain()))
        };
        let title = t.title.clone().filter(|_| t.time > 0);
        let subtitle = title.as_ref().and(t.subtitle.clone());
        let action_bar = t.overlay.clone().filter(|_| t.overlay_time > 0);
        Some(mod_api::ClientTitles::new(
            title.as_ref().map(text),
            subtitle.as_ref().map(text),
            action_bar.as_ref().map(text),
        ))
    }

    /// The boss bars the window shows, in the order the server added them. None outside a
    /// logged-in client world.
    pub(super) fn native_client_boss_bars(&self) -> Option<Vec<mod_api::ClientBossBarEntry>> {
        use super::api_values::TryIntoApi;
        self.native_session()?;
        // A text too deep for the API reads as its plain words rather than dropping the bar.
        let text = |text: &horizon_client::text::Text| {
            text.try_into_api()
                .unwrap_or_else(|_| mod_api::Text::literal(text.plain()))
        };
        Some(
            self.boss_overlay
                .bars(horizon_client::boss_overlay::now_millis())
                .into_iter()
                .map(|bar| mod_api::ClientBossBarEntry::new(text(&bar.name), bar.progress))
                .collect(),
        )
    }

    /// The local player's item use (`isUsingItem`, `getUsedItemHand`, `getTicksUsingItem`,
    /// `getUseItemRemainingTicks`); None when no item is in use or outside a logged-in client
    /// world.
    pub(in crate::game) fn local_item_use(&self) -> Option<mod_api::ItemUse> {
        self.native_session()?;
        let (_, ticks) = self.using?;
        let ticks_used = i32::try_from(ticks).unwrap_or(i32::MAX);
        let hand = match self.used_hand()? {
            horizon_client::first_person::Hand::Main => mod_api::Hand::Main,
            horizon_client::first_person::Hand::Off => mod_api::Hand::Off,
        };
        Some(mod_api::ItemUse::new(
            hand,
            ticks_used,
            self.use_duration.saturating_sub(ticks_used),
        ))
    }

    /// `setYRot` / `setXRot` of the local player by a client mod: yaw as given, pitch `% 360`
    /// clamped to -90..90, the previous angles moved by as much (`Entity.turn`). Sends nothing:
    /// the tick's player sync (`remote_send_state`) carries the look.
    pub(in crate::game) fn set_local_rotation(
        &mut self,
        yaw: f32,
        pitch: f32,
    ) -> Result<(), mod_api::LocalRotationError> {
        if self.native_session().is_none() || self.player.is_none() {
            return Err(mod_api::LocalRotationError::NoWorld);
        }
        if !(yaw.is_finite() && pitch.is_finite()) {
            return Err(mod_api::LocalRotationError::NotFinite);
        }
        let pitch = (pitch % 360.0).clamp(-90.0, 90.0);
        let (turned_yaw, turned_pitch) = (yaw - self.yaw, pitch - self.pitch);
        self.rope_rot_old.0 += turned_yaw;
        self.rope_rot_old.1 += turned_pitch;
        self.yaw = yaw;
        self.pitch = pitch;
        if let Some(model) = self.player_model.as_mut() {
            model.previous_head_pitch += turned_pitch;
            model.head_pitch = pitch;
        }
        Ok(())
    }

    /// Existing local frame counters; None outside a logged-in client world.
    /// This read collects no history and sends nothing anywhere.
    pub(super) fn native_client_frame_stats(&self) -> Option<ClientFrameStats> {
        self.native_session()?;
        Some(ClientFrameStats {
            fps: self.fps,
            rendered_frames: self.frames,
            frame_time_ns: self
                .debug_charts
                .frame_times
                .latest()
                .and_then(|time| u64::try_from(time).ok()),
        })
    }

    pub(super) fn native_local_status(&self, player: PlayerRef) -> Option<()> {
        self.native_session()?;
        (self.local_player()? == player).then_some(())
    }

    /// The local player's predicted breaking state, including Idle. None for
    /// stale, nonlocal or fake handles and outside a logged-in client world.
    pub(super) fn player_block_breaking(&self, player: PlayerRef) -> Option<BlockBreakingState> {
        self.native_local_status(player)?;
        Some(
            self.mining
                .as_ref()
                .map_or(BlockBreakingState::Idle, |mining| {
                    BlockBreakingState::Breaking {
                        position: BlockPos::new(mining.pos[0], mining.pos[1], mining.pos[2]),
                        progress: mining.progress,
                        stage: mining.stage(),
                    }
                }),
        )
    }

    /// The local player's existing cave ambience mood, normally 0 through 1.
    /// None for stale, nonlocal or fake handles and outside a client world.
    pub(super) fn player_ambient_mood(&self, player: PlayerRef) -> Option<f32> {
        self.native_local_status(player)?;
        Some(self.ambience.moodiness)
    }
}

/// `PlayerTabOverlay`'s list: the overlay's own order and cap (`tab_list::sorted_players`) and
/// names (`tab_list::name_for_display`), so the read cannot drift from what is drawn.
fn tab_list(
    players: &[horizon_client::tab_list::TabPlayer],
    board: &horizon_client::scoreboard::Scoreboard,
    header: Option<&horizon_client::text::Text>,
    footer: Option<&horizon_client::text::Text>,
) -> mod_api::ClientTabList {
    use super::api_values::TryIntoApi;
    use horizon_client::tab_list::{name_for_display, sorted_players};
    // A text too deep for the API reads as its plain words rather than dropping the entry.
    let text = |text: &horizon_client::text::Text| {
        text.try_into_api()
            .unwrap_or_else(|_| mod_api::Text::literal(text.plain()))
    };
    let entries = sorted_players(players, board)
        .into_iter()
        .map(|p| {
            mod_api::ClientTabListEntry::new(
                p.name.clone(),
                p.uuid,
                // `GameType.byId`: an id it lacks is survival.
                mod_api::GameMode::from_id(p.game_mode).unwrap_or(mod_api::GameMode::Survival),
                p.latency,
                text(&name_for_display(p, board)),
            )
        })
        .collect();
    mod_api::ClientTabList::new(entries, header.map(text), footer.map(text))
}
/// `ClientWaypointManager`'s table: the tracked waypoints in the order the server sent them,
/// so the read cannot drift from what the bar holds.
fn waypoints(waypoints: &horizon_client::locator_bar::ClientWaypoints) -> mod_api::ClientWaypoints {
    use horizon_protocol::packets::play::{WaypointId, WaypointTarget};
    let entries = waypoints
        .entries()
        .iter()
        .map(|w| {
            let id = match &w.id {
                WaypointId::Uuid(uuid) => mod_api::ClientWaypointId::Uuid(*uuid),
                WaypointId::Name(name) => mod_api::ClientWaypointId::Name(name.clone()),
            };
            let target = match w.target {
                WaypointTarget::Empty => mod_api::ClientWaypointTarget::Empty,
                WaypointTarget::Block([x, y, z]) => {
                    mod_api::ClientWaypointTarget::Block(mod_api::BlockPos::new(x, y, z))
                }
                WaypointTarget::Chunk([x, z]) => mod_api::ClientWaypointTarget::Chunk([x, z]),
                WaypointTarget::Azimuth(angle) => mod_api::ClientWaypointTarget::Azimuth(angle),
            };
            // `Ident::read` validates the style on the wire, so a server-sent style always
            // parses; keep the entry on the default style rather than dropping it.
            let style = mod_api::Identifier::parse(&w.style).unwrap_or_else(|_| {
                mod_api::Identifier::parse("minecraft:default")
                    .expect("the default waypoint style is a valid identifier")
            });
            mod_api::ClientWaypointEntry::new(
                id,
                target,
                style,
                // The packet stores the colour as ARGB; the API takes RGB, as
                // `living_set_waypoint_color` does.
                w.color.map(|c| (c as u32) & 0x00FF_FFFF),
            )
        })
        .collect();
    mod_api::ClientWaypoints::new(entries)
}

#[cfg(test)]
pub(super) mod tests {
    
    use super::*;

    /// The Tab overlay's names, order, cap, header and footer, as `client_tab_list` reads them.
    #[test]
    fn the_tab_list_reads_as_the_overlay_draws_it() {
        use horizon_client::{
            scoreboard::Scoreboard, tab_list::TabPlayer, text::Text as EngineText,
        };
        let mut board = Scoreboard::default();
        let team = board.add_team("red");
        team.prefix = serde_json::json!("[R] ");
        team.suffix = serde_json::json!(" *");
        board.add_to_team("Alex", "red");
        let mut named = TabPlayer::new(1, "Steve");
        named.display_name = Some(serde_json::json!({"text": "Captain"}));
        named.latency = 42;
        let teamed = TabPlayer::new(2, "Alex");
        let mut watcher = TabPlayer::new(3, "Bob");
        watcher.game_mode = 3;
        let mut first = TabPlayer::new(4, "Zed");
        first.list_order = 5;
        let header = EngineText::literal("Welcome");
        let list = tab_list(
            &[watcher, named, teamed, first],
            &board,
            Some(&header),
            None,
        );
        let names: Vec<_> = list.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["Zed", "Steve", "Alex", "Bob"],
            "list order, then spectators last"
        );
        fn plain(text: &mod_api::Text) -> String {
            let own = match &text.content {
                mod_api::text::TextContent::Literal(words) => words.as_str(),
                _ => "",
            };
            text.children
                .iter()
                .map(plain)
                .fold(own.to_owned(), |all, c| all + &c)
        }
        assert_eq!(plain(&list.entries[1].display), "Captain");
        assert_eq!(list.entries[1].latency, 42);
        assert_eq!(list.entries[1].uuid, 1);
        assert_eq!(plain(&list.entries[2].display), "[R] Alex *");
        assert_eq!(list.entries[3].game_mode, mod_api::GameMode::Spectator);
        assert_eq!(list.entries[0].game_mode, mod_api::GameMode::Survival);
        assert_eq!(list.header.as_ref().map(plain).as_deref(), Some("Welcome"));
        assert_eq!(list.footer, None);
        let crowd: Vec<_> = (0..100)
            .map(|i| TabPlayer::new(i, format!("p{i:03}")))
            .collect();
        let list = tab_list(&crowd, &board, None, None);
        assert_eq!(list.entries.len(), 80, "the overlay draws 80");
        assert_eq!(list.entries[0].name, "p000");
        assert_eq!(list.entries[79].name, "p079");
        assert_eq!(list.header, None);
        let mut overlay = horizon_client::tab_list::TabList::default();
        overlay.header = Some(EngineText::literal("Header"));
        overlay.footer = Some(EngineText::literal("Footer"));
        let set = tab_list(
            &[],
            &board,
            overlay.header.as_ref(),
            overlay.footer.as_ref(),
        );
        assert_eq!(set.header.as_ref().map(plain).as_deref(), Some("Header"));
        assert_eq!(set.footer.as_ref().map(plain).as_deref(), Some("Footer"));
        overlay.reset();
        let cleared = tab_list(
            &[],
            &board,
            overlay.header.as_ref(),
            overlay.footer.as_ref(),
        );
        assert_eq!(cleared.header, None);
        assert_eq!(cleared.footer, None);
    }
    /// The waypoint table as `client_waypoints` reads it: every tracked entry, in sent order.
    #[test]
    fn the_waypoints_read_as_the_bar_holds_them() {
        use horizon_client::locator_bar::ClientWaypoints;
        use horizon_protocol::packets::play::{
            TrackedWaypoint, WaypointId, WaypointTarget, waypoint_operation,
        };
        let tracked = |id, style: &str, color, target| TrackedWaypoint {
            operation: waypoint_operation::TRACK,
            id,
            style: style.into(),
            color,
            target,
        };
        let mut table = ClientWaypoints::default();
        table.apply(&tracked(
            WaypointId::Uuid(7),
            "minecraft:default",
            Some(0xFF10_2030u32 as i32),
            WaypointTarget::Block([4, 5, 6]),
        ));
        table.apply(&tracked(
            WaypointId::Name("home".into()),
            "minecraft:default",
            None,
            WaypointTarget::Azimuth(0.5),
        ));
        table.apply(&tracked(
            WaypointId::Uuid(9),
            "minecraft:default",
            Some(0xFF00_FF00u32 as i32),
            WaypointTarget::Chunk([3, -2]),
        ));
        let list = waypoints(&table);
        assert_eq!(
            list.entries.len(),
            3,
            "every tracked waypoint, in sent order"
        );
        let first = &list.entries[0];
        assert_eq!(first.id, mod_api::ClientWaypointId::Uuid(7));
        assert_eq!(
            first.target,
            mod_api::ClientWaypointTarget::Block(mod_api::BlockPos::new(4, 5, 6))
        );
        assert_eq!(first.style.to_string(), "minecraft:default");
        assert_eq!(
            first.color,
            Some(0x10_2030),
            "ARGB on the wire reads as RGB"
        );
        assert_eq!(
            list.entries[1].id,
            mod_api::ClientWaypointId::Name("home".into())
        );
        assert_eq!(
            list.entries[1].target,
            mod_api::ClientWaypointTarget::Azimuth(0.5)
        );
        assert_eq!(list.entries[1].color, None, "no colour sent stays none");
        assert_eq!(
            list.entries[2].target,
            mod_api::ClientWaypointTarget::Chunk([3, -2])
        );
        // Untracking drops the entry; the read follows the table.
        table.apply(&TrackedWaypoint {
            operation: waypoint_operation::UNTRACK,
            id: WaypointId::Uuid(9),
            style: "minecraft:default".into(),
            color: None,
            target: WaypointTarget::Empty,
        });
        let list = waypoints(&table);
        assert_eq!(list.entries.len(), 2, "untracked waypoints leave the table");
        assert_eq!(
            list.entries[1].id,
            mod_api::ClientWaypointId::Name("home".into())
        );
    }

    pub(in crate::game) fn logged_client(
        game: &mut Game<'_>,
    ) -> horizon_protocol::connection::Pipe {
        let (client, server) = horizon_protocol::connection::Pipe::pair();
        game.connect_local(client, "SessionReadTest").unwrap();
        let remote = game.remote.as_mut().unwrap();
        remote.logged_in = true;
        remote.entity_id = 7;
        remote.profile = 42;
        server
    }

}
