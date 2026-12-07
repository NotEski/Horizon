//! The clientbound play packet ids mods rule on (`server_packet`), for every connection: one set for
//! the server, counted per id so mods can watch the same id and each stop on its own. A packet of
//! an id nobody watches is never held. With nothing watched a send reads one relaxed atomic.
use std::{
    collections::HashMap,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

static ANY: AtomicBool = AtomicBool::new(false);
static IDS: Mutex<Option<HashMap<i32, u32>>> = Mutex::new(None);

/// Start (`on`) or stop watching each of `ids`.
pub fn watch(ids: &[i32], on: bool) {
    let mut guard = IDS.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    for &id in ids {
        if on {
            *map.entry(id).or_default() += 1;
        } else if let Some(n) = map.get_mut(&id) {
            *n -= 1;
            if *n == 0 {
                map.remove(&id);
            }
        }
    }
    ANY.store(!map.is_empty(), Ordering::Relaxed);
}

/// Forget every watched id (the server stopped).
pub fn clear() {
    *IDS.lock().unwrap_or_else(PoisonError::into_inner) = None;
    ANY.store(false, Ordering::Relaxed);
}

/// Whether any id is watched.
pub fn any() -> bool {
    ANY.load(Ordering::Relaxed)
}

/// Whether the encoded packet `body` (id as a leading varint) is of a watched id.
pub fn watched_body(body: &[u8]) -> bool {
    let Ok(id) = horizon_protocol::buf::Reader::new(body).varint() else {
        return false;
    };
    IDS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|map| map.contains_key(&id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_watched_until_every_watcher_stopped() {
        clear();
        assert!(!any() && !watched_body(&[5]));
        watch(&[5, 6], true);
        watch(&[5], true);
        assert!(any() && watched_body(&[5, 1]) && watched_body(&[6]) && !watched_body(&[7]));
        watch(&[5], false);
        assert!(watched_body(&[5]));
        watch(&[5, 6], false);
        assert!(!any() && !watched_body(&[5]));
        clear();
    }
}
