//! A client mod reads and drives replay playback, and the person's gameplay input stays off the
//! recording while it plays (#19247).
use super::native_replay::{
    open_in_folder, open_recording, recording_path, recordings_folder, take_request,
};
use horizon_client::file_id::FileIdentity;
use horizon_client::packet_source::PacketSource;
use horizon_client::studio::ReplayDriver;
use mod_api::ReplayError;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// A recording `/studio record` could have written: the Play login, then a packet at each of
/// `later` ms; its metadata says it lasts `duration` ms.
pub(super) fn write_recording(path: &Path, duration: u32, later: &[u32]) {
    write_recording_at(path, 0, duration, later);
}

/// As `write_recording`, with the Login stamped `login` ms in.
fn write_recording_at(path: &Path, login: u32, duration: u32, later: &[u32]) {
    use horizon_client::studio::{McprWriter, Metadata};
    let meta = Metadata {
        duration,
        ..Default::default()
    };
    let mut writer = McprWriter::new(path.to_path_buf(), meta).unwrap();
    write_packet(&mut writer, login, login_packet());
    for &at in later {
        writer.write_packet(at, 0x01, &[1]).unwrap();
    }
    writer.finish(duration).unwrap();
}

/// A recording of `packets`, each at its time, lasting `duration` ms.
fn write_packets(
    path: &Path,
    duration: u32,
    packets: Vec<(u32, horizon_protocol::packets::play::Clientbound)>,
) {
    use horizon_client::studio::{McprWriter, Metadata};
    let meta = Metadata {
        duration,
        ..Default::default()
    };
    let mut writer = McprWriter::new(path.to_path_buf(), meta).unwrap();
    for (at, packet) in packets {
        write_packet(&mut writer, at, packet);
    }
    writer.finish(duration).unwrap();
}

fn write_packet(
    writer: &mut horizon_client::studio::McprWriter,
    at: u32,
    packet: horizon_protocol::packets::play::Clientbound,
) {
    let encoded = packet.encode();
    let mut reader = horizon_protocol::buf::Reader::new(&encoded);
    let id = reader.varint().unwrap();
    writer.write_packet(at, id, reader.rest()).unwrap();
}

/// The Play login a recording starts with.
fn login_packet() -> horizon_protocol::packets::play::Clientbound {
    use horizon_protocol::packets::play;
    play::Clientbound::Login(play::Login {
        player_id: 1,
        hardcore: false,
        levels: vec!["minecraft:overworld".into()],
        max_players: 20,
        chunk_radius: 8,
        simulation_distance: 8,
        reduced_debug_info: false,
        show_death_screen: true,
        limited_crafting: false,
        spawn: play::SpawnInfo {
            dimension_type: 0,
            dimension: "minecraft:overworld".into(),
            seed: 0,
            game_type: 0,
            previous_game_type: None,
            debug: false,
            flat: false,
            last_death: None,
            portal_cooldown: 0,
            sea_level: 63,
        },
        online_mode: false,
        enforces_secure_chat: false,
    })
}

/// A system chat line saying `text`.
fn chat_packet(text: &str) -> horizon_protocol::packets::play::Clientbound {
    use horizon_protocol::packets::play;
    play::Clientbound::SystemChat(play::SystemChat {
        content: horizon_client::lan::data::component_nbt(&serde_json::json!({ "text": text })),
        overlay: false,
    })
}

/// A zip archive that is no recording: it passes the call's check and fails once read.
fn write_hollow_zip(path: &Path) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    zip.start_file("readme.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut zip, b"not a recording").unwrap();
    zip.finish().unwrap();
}

#[test]
fn a_recording_id_names_one_file_in_the_recordings_folder() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("my_trip_1.mcpr"), b"x").unwrap();
    std::fs::write(root.path().join("outside.mcpr"), b"x").unwrap();
    std::fs::create_dir(dir.join("folder.mcpr")).unwrap();

    assert_eq!(
        recording_path(&dir, "my_trip_1"),
        Ok(dir.join("my_trip_1.mcpr"))
    );
    let too_long = "a".repeat(251);
    // Refused as text, before any file is looked at.
    for id in [
        "",
        ".",
        "..",
        "../outside",
        "a/../my_trip_1",
        "sub/my_trip_1",
        "sub\\my_trip_1",
        "/etc/passwd",
        "\\\\server\\share\\x",
        "C:my_trip_1",
        "C:\\Windows\\x",
        "my_trip_1:stream",
        "my\0trip",
        "my\ntrip",
        "trip.",
        "trip ",
        "CON",
        "con",
        "Nul.txt",
        "aux.tar",
        "COM1",
        "lpt9.x",
        "CON .x",
        "COM\u{b9}",
        too_long.as_str(),
    ] {
        assert_eq!(
            recording_path(&dir, id),
            Err(ReplayError::InvalidId),
            "{id:?}"
        );
    }
    // Names that only look like devices, the longest id, a missing file, a folder, and the id
    // with its extension: no such recording.
    let longest = "a".repeat(250);
    for id in [
        "CONSOLE",
        "com10",
        "nul_trip",
        "a.CON",
        longest.as_str(),
        "nothing_here",
        "folder",
        "my_trip_1.mcpr",
    ] {
        assert_eq!(
            recording_path(&dir, id),
            Err(ReplayError::NotFound),
            "{id:?}"
        );
    }
}

#[test]
fn a_link_out_of_the_recordings_folder_is_no_recording() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    std::fs::create_dir(&dir).unwrap();
    let outside = root.path().join("secret.mcpr");
    std::fs::write(&outside, b"x").unwrap();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, dir.join("escape.mcpr"));
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&outside, dir.join("escape.mcpr"));
    if let Err(error) = linked {
        // Windows makes links only with Developer Mode or the privilege.
        eprintln!("skipped: no symbolic link could be made: {error}");
        return;
    }
    assert_eq!(recording_path(&dir, "escape"), Err(ReplayError::NotFound));
}

/// A recordings folder that is itself a link is refused, though the recording it leads to is a
/// regular file directly in the folder it leads to.
#[test]
fn a_recordings_folder_that_is_a_link_holds_no_recording() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("trip.mcpr"), b"PK\x03\x04").unwrap();
    let dir = root.path().join("recordings");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&elsewhere, &dir);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&elsewhere, &dir);
    if let Err(error) = linked {
        eprintln!("skipped: no symbolic link could be made: {error}");
        return;
    }
    assert_eq!(
        recording_path(&elsewhere, "trip"),
        Ok(elsewhere.join("trip.mcpr"))
    );
    assert_eq!(recording_path(&dir, "trip"), Err(ReplayError::NotFound));
    assert_eq!(
        open_recording(&dir, "trip").err(),
        Some(ReplayError::NotFound)
    );
}

/// The call opens the recording once; what is read later comes from that open file, even when
/// the name has since been given to another file.
#[test]
fn an_accepted_recording_is_read_from_the_file_opened_at_the_call() {
    let root = tempfile::tempdir().unwrap();
    write_recording(&root.path().join("trip.mcpr"), 1_000, &[]);
    std::fs::write(root.path().join("plain.mcpr"), b"not a zip").unwrap();
    assert_eq!(
        open_recording(root.path(), "plain").err(),
        Some(ReplayError::Unreadable)
    );

    let (path, file, identity) = open_recording(root.path(), "trip").unwrap();
    assert_eq!(FileIdentity::of(&file).unwrap(), identity);
    std::fs::rename(&path, root.path().join("moved.mcpr")).unwrap();
    std::fs::write(&path, b"swapped in after the check").unwrap();
    let driver = ReplayDriver::from_file(file, &path).unwrap();
    assert_eq!(driver.duration_ms(), 1_000);
    let mut swapped = String::new();
    std::fs::File::open(&path)
        .unwrap()
        .read_to_string(&mut swapped)
        .unwrap();
    assert_eq!(swapped, "swapped in after the check");
}

/// The recording is opened relative to the recordings folder's handle, not by its path. Where a
/// folder held open can be moved (not Windows), one moved away after it was opened, with a decoy
/// put at its old path, still yields the original; Windows refuses to move it at all while the
/// handle is held, so its path can't be redirected in the meantime.
#[test]
fn a_recording_is_opened_through_the_recordings_folders_handle() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    std::fs::create_dir(&dir).unwrap();
    write_recording(&dir.join("trip.mcpr"), 1_000, &[]);
    let original = FileIdentity::of(&std::fs::File::open(dir.join("trip.mcpr")).unwrap()).unwrap();

    let folder = recordings_folder(&dir).unwrap();
    let moved = root.path().join("moved");
    let renamed = std::fs::rename(&dir, &moved);
    #[cfg(windows)]
    assert!(
        renamed.is_err(),
        "Windows keeps a folder held open in place"
    );
    #[cfg(not(windows))]
    {
        renamed.expect("a folder held open can be moved");
        std::fs::create_dir(&dir).unwrap();
        write_hollow_zip(&dir.join("trip.mcpr"));
    }

    let (file, identity) = open_in_folder(&folder, "trip").unwrap();
    assert_eq!(
        identity, original,
        "the file in the folder opened, not the decoy"
    );
    assert_eq!(
        ReplayDriver::from_file(file, &dir.join("trip.mcpr"))
            .unwrap()
            .duration_ms(),
        1_000
    );
    assert_eq!(
        open_in_folder(&folder, "../x").err(),
        Some(ReplayError::InvalidId)
    );
    assert_eq!(
        open_in_folder(&folder, "nothing").err(),
        Some(ReplayError::NotFound)
    );
}

/// The clock ends at the recording's end, a packet past the recorded duration included; it never
/// reports past it; `ended` is true there however it got there and false anywhere before; and a
/// speed that is not a number changes nothing, whichever route sets it.
#[test]
fn a_replays_clock_stays_within_the_recording_and_says_when_it_ended() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("long.mcpr");
    write_recording(&path, 1_000, &[400, 1_500]);
    let mut driver = ReplayDriver::open(&path).unwrap();
    assert_eq!(
        driver.duration_ms(),
        1_500,
        "the last packet is past the metadata's"
    );

    let played = driver.advance(Duration::from_secs(5)).unwrap();
    assert_eq!(played.len(), 3, "every packet, the late one included");
    assert_eq!(driver.position_ms(), 1_500);
    assert!(driver.is_finished());
    assert!(driver.advance(Duration::from_secs(1)).unwrap().is_empty());
    assert_eq!(driver.position_ms(), 1_500);

    driver.seek_and_collect(400).unwrap();
    assert!(!driver.is_finished());
    driver.set_paused(true);
    driver.seek(1_500).unwrap();
    assert!(driver.is_finished(), "a paused seek to the end has ended");
    driver.seek(u32::MAX).unwrap();
    assert_eq!(driver.position_ms(), 1_500);
    assert!(driver.is_finished());
    driver.seek(0).unwrap();
    assert!(!driver.is_finished());

    driver.set_speed(2.0);
    driver.set_speed(f64::NAN);
    assert_eq!(
        driver.speed(),
        2.0,
        "NaN, as `/studio replay speed NaN` parses it"
    );
    for (speed, kept) in [
        (0.0, 0.01),
        (-3.0, 0.01),
        (1_000.0, 20.0),
        (f64::INFINITY, 20.0),
    ] {
        driver.set_speed(speed);
        assert_eq!(driver.speed(), kept, "the speed range holds for {speed}");
    }
}







/// A recording 0 ms long still hands out its snapshot after a restart: its clock is at the end
/// at once, and the packets stamped there come out on the next frame, once.
#[test]
fn a_zero_length_recording_plays_its_snapshot_after_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("still.mcpr");
    write_packets(
        &path,
        0,
        vec![(0, login_packet()), (0, chat_packet("said at 0"))],
    );
    let mut driver = ReplayDriver::open(&path).unwrap();
    assert_eq!(driver.duration_ms(), 0);
    assert_eq!(driver.advance(Duration::from_millis(16)).unwrap().len(), 2);
    assert!(driver.is_finished());
    driver.restart().unwrap();
    assert!(driver.is_finished(), "the clock is at the end");
    assert_eq!(driver.advance(Duration::from_millis(16)).unwrap().len(), 2);
    assert!(
        driver
            .advance(Duration::from_millis(16))
            .unwrap()
            .is_empty()
    );
    assert!(driver.is_finished());
}

/// Request ids run out rather than wrap: the last `u32` is given once, then none, never the
/// reserved 0 nor an id given before.
#[test]
fn request_ids_run_out_instead_of_wrapping() {
    let next = std::sync::atomic::AtomicU32::new(u32::MAX - 1);
    assert_eq!(take_request(&next), Some(u32::MAX - 1));
    assert_eq!(take_request(&next), Some(u32::MAX));
    assert_eq!(take_request(&next), None);
    assert_eq!(take_request(&next), None);
}

/// A recording whose Login is stamped after 0 ms still sets up its first frame from it: the
/// driver hands out the opening snapshot without moving the clock, and a world rebuilt from the
/// start gets it too.
#[test]
fn a_late_login_is_the_opening_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("late.mcpr");
    write_recording_at(&path, 100, 1_000, &[100, 500]);
    let mut driver = ReplayDriver::open(&path).unwrap();
    let opening = driver.take_opening().unwrap();
    assert_eq!(opening.len(), 2, "the Login and the packet stamped with it");
    assert_eq!(driver.position_ms(), 0, "the clock stays");
    assert!(driver.take_opening().unwrap().is_empty(), "handed out once");
    assert_eq!(driver.seek_and_collect(0).unwrap().len(), 2);
    assert_eq!(driver.position_ms(), 0);
}




