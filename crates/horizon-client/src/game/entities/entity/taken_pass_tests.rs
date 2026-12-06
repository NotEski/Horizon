//! Production-path storage lifecycle and lifted-pass test support.
use crate::game::Game;
use std::cell::Cell;

type Spawn = fn(&mut Game<'_>);
thread_local! {
    static AFTER_TAKE: Cell<Option<Spawn>> = const { Cell::new(None) };
}


pub(in crate::game) fn after_take(game: &mut Game<'_>) {
    if let Some(spawn) = AFTER_TAKE.take() {
        spawn(game);
    }
}



struct ScratchDirectory(std::path::PathBuf);

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}





#[test]
fn lifecycle_scratch_is_removed_when_an_assertion_unwinds() {
    let path = std::env::temp_dir().join(format!(
        "horizon-lifecycle-cleanup-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let result = std::panic::catch_unwind(|| {
        let _scratch = ScratchDirectory(path.clone());
        std::fs::create_dir_all(&path).unwrap();
        panic!("fixture assertion");
    });
    assert!(result.is_err());
    assert!(!path.exists());
}


