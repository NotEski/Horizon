use mod_api::{
    PayloadBytes, PayloadId,
};
use std::time::Instant;

const CHANNEL: &str = "raw_probe:message";

// Completion takes precedence when a poll itself crosses the deadline.
fn drive_until(deadline: Instant, mut poll: impl FnMut() -> bool) -> bool {
    loop {
        if poll() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::yield_now();
    }
}

#[test]
fn a_shared_client_host_can_stage_a_payload() {
    // A screen hook holds `&dyn ClientHost`. Type-check that the additive helper is
    // reachable from a shared reference, without needing `&mut`.
    fn stage(host: &dyn mod_api::ClientHost) {
        let _ = host.queue_payload_to_server(&PayloadId(CHANNEL.into()), PayloadBytes(vec![]));
    }
    let _: fn(&dyn mod_api::ClientHost) = stage;
}

#[test]
fn completion_observed_on_last_poll_wins_over_deadline() {
    let expired = Instant::now();
    let mut polls = 0;
    assert!(drive_until(expired, || {
        polls += 1;
        true
    }));
    assert_eq!(polls, 1);
    assert!(!drive_until(expired, || false));
}




