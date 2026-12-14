//! Texts for the controls, as plain functions.

use wpi_app::ui::{Button, CheckState, Item, LogLine, Overlay, Severity, Term, Tone};

use crate::plan::Glyph;

/// The tooltip of a button: why it cannot be used while it cannot, and what
/// it does otherwise.
pub fn button_tip(button: &Button) -> Option<&str> {
    if !button.enabled
        && let Some(why) = &button.why_disabled
    {
        return Some(why);
    }
    button.hint.as_deref()
}

/// The sentences under a row of buttons that say why buttons cannot be
/// used, each once, without those that a text nearby says already.
pub fn why_lines(buttons: &[Button], near: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for button in buttons.iter().filter(|button| !button.enabled) {
        let Some(why) = &button.why_disabled else {
            continue;
        };
        let said = near.iter().any(|text| text.contains(why.as_str()));
        if !said && !out.contains(why) {
            out.push(why.clone());
        }
    }
    out
}

/// The text of a term for its tooltip and its explanation.
pub fn term_tip(term: &Term) -> String {
    format!("{}: {}", term.name, term.explanation)
}

/// The name of a row of names and values without the colon of the original
/// program: the two columns separate them already.
pub fn row_name(label: &str) -> &str {
    label.trim_end().trim_end_matches(':').trim_end()
}

/// How far a bar is, in percent.
pub fn percent(fraction: f32) -> String {
    format!("{} %", (fraction.clamp(0.0, 1.0) * 100.0).round() as u32)
}

/// The icon and its colour for a line of a checklist.
pub fn check_glyph(state: CheckState, required: bool) -> (Glyph, Tone) {
    match state {
        CheckState::Done => (Glyph::Done, Tone::Good),
        CheckState::NotNeeded => (Glyph::Done, Tone::Muted),
        CheckState::Missing if required => (Glyph::Missing, Tone::Bad),
        CheckState::Missing => (Glyph::Optional, Tone::Muted),
        CheckState::Checking => (Glyph::Checking, Tone::Plain),
        CheckState::Unknown => (Glyph::Unknown, Tone::Muted),
    }
}

/// The colour of the state word of a line of a checklist.
pub fn check_tone(state: CheckState, required: bool) -> Tone {
    match state {
        CheckState::Done | CheckState::NotNeeded => Tone::Good,
        CheckState::Missing if required => Tone::Bad,
        CheckState::Missing | CheckState::Unknown => Tone::Muted,
        CheckState::Checking => Tone::Plain,
    }
}

/// The items of the band of an operation: a bar without an end and without
/// words says nothing that the band does not say already.
pub fn band_items(overlay: &Overlay) -> Vec<Item> {
    overlay
        .items
        .iter()
        .filter(|item| {
            !matches!(item, Item::Progress(progress)
                if progress.fraction.is_none() && progress.label.is_none() && progress.detail.is_none())
        })
        .cloned()
        .collect()
}

/// What the window says while it waits for an operation before it closes.
pub const WAITING_TO_CLOSE: &str =
    "Waiting for the operation to end. The window closes by itself. Do not unplug the phone.";

/// The question when the window is closed while an operation runs.
pub const CLOSE_TITLE: &str = "An operation is still running";

/// What the question says.
pub const CLOSE_TEXT: &str = "The phone is being written to. If you close the window now, the \
                              program waits until the operation has ended. Do not unplug the phone.";

/// The answer that keeps the window open.
pub const CLOSE_KEEP: &str = "Keep open";

/// The answer that closes the window after the operation.
pub const CLOSE_WAIT: &str = "Close when done";

/// The title of the message after an error of the program itself.
pub const PANIC_TITLE: &str = "Windows Phone Internals has a problem";

/// What the message after an error of the program itself says.
pub fn panic_text(message: &str, busy: bool) -> String {
    let after = if busy {
        "An operation on the phone is still running. It is allowed to end before the program \
         closes. Do not unplug the phone until the program has closed."
    } else {
        "The program closes now."
    };
    format!("The window stopped working because of an error in the program: {message}\n\n{after}")
}

/// The title of the window.
pub fn window_title(title: &str, elevated: bool) -> String {
    if elevated {
        format!("{title} (Administrator)")
    } else {
        title.to_owned()
    }
}

/// A line of the log as the log pane shows it. The pane has one colour, so
/// warnings and errors say what they are.
pub fn log_line(line: &LogLine) -> String {
    let lower = line.text.to_lowercase();
    let mark = match line.severity {
        Severity::Info => "",
        Severity::Warning if !lower.starts_with("warning") => "Warning: ",
        Severity::Error if !lower.starts_with("error") => "Error: ",
        _ => "",
    };
    format!("{}  {mark}{}\r\n", line.time, line.text)
}

/// The arguments of the program again, quoted for a command line as
/// `CommandLineToArgvW` reads it, to start it again with them.
pub fn command_line(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| quote(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return argument.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                // Every backslash before a quote is doubled, and the quote
                // gets one of its own.
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(other);
                backslashes = 0;
            }
        }
    }
    // Backslashes before the closing quote are doubled too.
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use wpi_app::ui::{Action, ButtonRole};

    fn button(enabled: bool, why: Option<&str>) -> Button {
        Button {
            id: "b".to_owned(),
            label: "Go".to_owned(),
            hint: Some("Does it".to_owned()),
            enabled,
            why_disabled: why.map(str::to_owned),
            role: ButtonRole::Main,
            action: Action::Quit,
        }
    }

    #[test]
    fn a_disabled_button_says_why_before_what_it_does() {
        assert_eq!(button_tip(&button(true, Some("No phone"))), Some("Does it"));
        assert_eq!(
            button_tip(&button(false, Some("No phone"))),
            Some("No phone")
        );
        assert_eq!(button_tip(&button(false, None)), Some("Does it"));
    }

    #[test]
    fn a_reason_is_shown_once_and_not_when_a_text_says_it() {
        let buttons = [
            button(false, Some("Connect a phone.")),
            button(false, Some("Connect a phone.")),
            button(true, Some("Not shown.")),
        ];
        assert_eq!(why_lines(&buttons, &[]), ["Connect a phone."]);
        let near = ["Nothing works yet. Connect a phone.".to_owned()];
        assert!(why_lines(&buttons, &near).is_empty());
    }

    #[test]
    fn arguments_are_quoted_as_windows_reads_them() {
        let arguments = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        assert_eq!(command_line(&arguments(&["--demo"])), "--demo");
        assert_eq!(command_line(&arguments(&[])), "");
        assert_eq!(
            command_line(&arguments(&["--demo", "a b", ""])),
            "--demo \"a b\" \"\""
        );
        assert_eq!(command_line(&arguments(&["say \"hi\""])), r#""say \"hi\"""#);
        assert_eq!(command_line(&arguments(&[r"C:\a b\"])), r#""C:\a b\\""#);
        assert_eq!(command_line(&arguments(&[r"a\\b"])), r"a\\b");
        assert_eq!(command_line(&arguments(&[r#"a\"b"#])), r#""a\\\"b""#);
        // Without quotes around it a backslash at the end is only itself.
        assert_eq!(command_line(&arguments(&[r"C:\dir\"])), r"C:\dir\");
        assert_eq!(command_line(&arguments(&["a\tb"])), "\"a\tb\"");
        assert_eq!(command_line(&arguments(&[r#"""#, "x"])), r#""\"" x"#);
    }

    #[test]
    fn the_log_marks_warnings_and_errors() {
        let line = |severity, text: &str| LogLine {
            time: "00:01".to_owned(),
            severity,
            text: text.to_owned(),
        };
        assert_eq!(log_line(&line(Severity::Info, "Hello")), "00:01  Hello\r\n");
        assert_eq!(
            log_line(&line(Severity::Warning, "Slow")),
            "00:01  Warning: Slow\r\n"
        );
        assert_eq!(
            log_line(&line(Severity::Error, "Error: it broke")),
            "00:01  Error: it broke\r\n"
        );
    }

    #[test]
    fn the_title_says_administrator() {
        assert_eq!(window_title("X", false), "X");
        assert_eq!(window_title("X", true), "X (Administrator)");
    }

    #[test]
    fn a_bar_says_percent() {
        assert_eq!(percent(0.426), "43 %");
        assert_eq!(percent(2.0), "100 %");
    }
}
