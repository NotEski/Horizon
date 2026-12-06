//! Levels a mod opens at run time: the table's rules, and a mod's calls against a game.

use super::runtime_levels::RuntimeTable;
use mod_api::{
    RuntimeGenerator, RuntimeLevel, RuntimeLevelError,
};

fn flat() -> RuntimeLevel {
    RuntimeLevel::new("minecraft:overworld", RuntimeGenerator::Flat, 1)
}

#[test]
fn the_cap_refuses_the_open_past_it_and_a_removal_frees_a_place() {
    let mut table = RuntimeTable::default();
    table.set_cap(2);
    assert!(table.queue_open("test", "cap:a", flat()).is_ok());
    assert!(table.queue_open("test", "cap:b", flat()).is_ok());
    assert_eq!(
        table.queue_open("test", "cap:c", flat()),
        Err(RuntimeLevelError::CapReached)
    );
    table.remove("cap:a");
    assert!(table.queue_open("test", "cap:c", flat()).is_ok());
}

#[test]
fn the_default_cap_is_64() {
    let mut table = RuntimeTable::default();
    for n in 0..64 {
        assert!(
            table
                .queue_open("test", &format!("cap:l{n}"), flat())
                .is_ok()
        );
    }
    assert_eq!(
        table.queue_open("test", "cap:l64", flat()),
        Err(RuntimeLevelError::CapReached)
    );
}

#[test]
fn an_id_is_open_once_and_each_open_has_its_own_generation() {
    let mut table = RuntimeTable::default();
    let first = table.queue_open("test", "gen:a", flat()).unwrap();
    assert_eq!(
        table.queue_open("test", "gen:a", flat()),
        Err(RuntimeLevelError::AlreadyOpen)
    );
    assert_eq!(table.generation_of("gen:a"), first);
    table.remove("gen:a");
    let second = table.queue_open("test", "gen:a", flat()).unwrap();
    assert_ne!(first, second);
    assert_eq!(table.generation_of("gen:a"), second);
    assert_eq!(table.generation_of("minecraft:the_nether"), 0);
}

#[test]
fn a_level_is_open_after_its_request_is_applied_and_until_its_close_is() {
    let mut table = RuntimeTable::default();
    table.queue_open("test", "state:a", flat()).unwrap();
    assert!(!table.is_open("state:a"));
    assert_eq!(
        table.queue_unload("state:a"),
        Err(RuntimeLevelError::NotOpen)
    );
    table.mark_open("state:a");
    assert!(table.is_open("state:a"));
    assert_eq!(table.queue_unload("state:a"), Ok(()));
    assert!(
        table.is_open("state:a"),
        "still open until the close is applied"
    );
    assert_eq!(
        table.queue_unload("state:a"),
        Err(RuntimeLevelError::NotOpen)
    );
    assert_eq!(
        table.queue_unload("state:none"),
        Err(RuntimeLevelError::NotOpen)
    );
}









#[test]
fn a_delete_marks_an_open_level_closing_and_a_second_unload_finds_it_not_open() {
    let mut table = RuntimeTable::default();
    table.queue_open("test", "del:a", flat()).unwrap();
    assert_eq!(
        table.queue_delete("test", "del:a"),
        Err(RuntimeLevelError::AlreadyOpen)
    );
    table.mark_open("del:a");
    assert_eq!(table.queue_delete("test", "del:a"), Ok(()));
    assert!(table.is_open("del:a"));
    assert_eq!(table.queue_unload("del:a"), Err(RuntimeLevelError::NotOpen));
    assert_eq!(
        table.queue_open("test", "del:a", flat()),
        Err(RuntimeLevelError::AlreadyOpen),
        "no reopen until the delete is applied"
    );
    // A level the table does not hold has only files to delete.
    assert_eq!(table.queue_delete("test", "del:none"), Ok(()));
    assert!(!table.holds("del:none"));
}








