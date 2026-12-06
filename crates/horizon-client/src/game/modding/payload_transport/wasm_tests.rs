//! Actual compiled guest -> executor -> Game root proof. No substitute context.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static STAGED_REPLIES: AtomicUsize = AtomicUsize::new(0);
static PUBLICATIONS: AtomicUsize = AtomicUsize::new(0);
static ROOTS: Mutex<Vec<(f32, f32, bool)>> = Mutex::new(Vec::new());

pub(super) fn staged_reply(server_reply: bool) {
    if server_reply && ACTIVE.load(Ordering::SeqCst) {
        STAGED_REPLIES.fetch_add(1, Ordering::SeqCst);
    }
}
pub(super) fn publication(server_reply: bool) {
    if server_reply && ACTIVE.load(Ordering::SeqCst) {
        PUBLICATIONS.fetch_add(1, Ordering::SeqCst);
    }
}
pub(super) fn health(game: &Game<'_>, endpoint: &Endpoint, id: &PayloadId) -> Option<f32> {
    if endpoint.side() != Side::Server
        || !matches!(
            id.0.as_str(),
            "wasm_fixture:game_main" | "wasm_fixture:game_network"
        )
        || !ACTIVE.load(Ordering::SeqCst)
    {
        return None;
    }
    let player = endpoint.transport().player()?;
    let host: &dyn mod_api::ServerHost = game;
    mod_api::LivingRef::new(player.entity()).health(host)
}
pub(super) fn observe(
    before: Option<f32>,
    game: &Game<'_>,
    endpoint: &Endpoint,
    id: &PayloadId,
    commit: bool,
) {
    if let (Some(before), Some(after)) = (before, health(game, endpoint, id)) {
        ROOTS.lock().unwrap().push((before, after, commit));
    }
}

