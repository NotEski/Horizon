//! The console for native mods: logged lines reach `console_line`, and a command's feedback
//! comes back from `run_command_with_output`.
use super::native_console::console_log_text;
use mod_api::ConsoleLogRefusal;



/// The lines kept are capped: at most `MAX_FEEDBACK_LINES` lines, none above `MAX_FEEDBACK_LINE_BYTES` bytes, cut
/// at a character boundary (the line below ends in a three-byte character on the cap).
#[test]
fn the_feedback_kept_is_capped() {
    use horizon_client::text::Text;
    let long = Text::literal(format!(
        "ab{}",
        "\u{20ac}".repeat(super::native_console::MAX_FEEDBACK_LINE_BYTES)
    ));
    let many: Vec<Text> = std::iter::once(long)
        .chain(
            (1..super::native_console::MAX_FEEDBACK_LINES + 40)
                .map(|n| Text::literal(format!("line {n}"))),
        )
        .collect();
    let kept = super::native_console::capped_lines(&many);
    assert_eq!(kept.len(), 256);
    assert_eq!(super::native_console::MAX_FEEDBACK_LINE_BYTES, 4096);
    // "ab" and 1364 whole euro signs (4094 bytes) fit; a 1365th would pass 4096.
    assert_eq!(kept[0].len(), 2 + 1364 * 3);
    assert!(kept[0].starts_with("ab\u{20ac}"));
    assert_eq!(kept[1], "line 1");
    assert_eq!(kept[255], "line 255");
}

/// The prefix, the empty and over-long mod id refusals and the 4096-byte cut, with literal values.
#[test]
fn console_log_text_prefixes_the_mod_and_refuses_bad_ids() {
    assert_eq!(
        console_log_text("coregen", "undo done"),
        Ok("[coregen] undo done".to_owned())
    );
    assert_eq!(
        console_log_text("", "undo done"),
        Err(ConsoleLogRefusal::EmptyModId)
    );
    assert_eq!(
        console_log_text(&"m".repeat(65), "x"),
        Err(ConsoleLogRefusal::ModIdTooLong)
    );
    assert!(console_log_text(&"m".repeat(64), "x").is_ok());
    // A control character in the id is refused; in the line it becomes a space (one log line).
    assert_eq!(
        console_log_text("a\n[server] x", "y"),
        Err(ConsoleLogRefusal::InvalidModId)
    );
    assert_eq!(
        console_log_text("a\r", "y"),
        Err(ConsoleLogRefusal::InvalidModId)
    );
    assert_eq!(
        console_log_text("m", "one\ntwo\r\nthree\u{1b}x"),
        Ok("[m] one two  three x".to_owned())
    );
    // 4095 bytes of `a`, then `é` (2 bytes): the cut at 4096 falls inside `é`, so 4095 bytes stay.
    let line = format!("{}é", "a".repeat(4095));
    assert_eq!(
        console_log_text("m", &line),
        Ok(format!("[m] {}", "a".repeat(4095)))
    );
}
