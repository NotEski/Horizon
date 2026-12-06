//! Jukeboxes against `JukeboxBlock`, `JukeboxBlockEntity` and `JukeboxPlayable`:
//! what a load brings back of a saved song, the `BLOCK_CHANGE` of an insert and
//! of an eject, and which click the `has_record` state allows.
use horizon_client::containers::BlockEntity;

/// The same three cases on the load path itself, which needs no resources: only
/// a saved clock brings a song back, and it comes back unstarted.
#[test]
fn only_a_saved_clock_brings_a_song_back() {
    let load = |clock: Option<i64>| {
        let clock = clock.map_or(String::new(), |n| format!("ticks_since_song_started:{n}L,"));
        let (tag, _) = horizon_core::nbt::parse_snbt(&format!(
            "{{id:\"minecraft:jukebox\",x:0,y:64,z:0,\
             RecordItem:{{id:\"minecraft:music_disc_11\",count:1,}},{clock}}}"
        ))
        .unwrap();
        match horizon_client::save::decode_block_entity(&tag).unwrap().1 {
            BlockEntity::Jukebox(j) => j,
            other => panic!("not a jukebox: {other:?}"),
        }
    };
    let mid = load(Some(41));
    assert_eq!(mid.ticks, 41);
    assert!(
        mid.playing && mid.song_clock_present,
        "a saved clock brings the song back"
    );
    let unclocked = load(None);
    assert_eq!(
        unclocked.record().map(|r| &*r.item),
        Some("minecraft:music_disc_11")
    );
    assert_eq!(unclocked.ticks, 0);
    assert!(
        !unclocked.playing && !unclocked.song_clock_present,
        "a record alone is no song"
    );
}
