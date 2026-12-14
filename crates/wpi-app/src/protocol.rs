//! The lines that `wpi-backend` and a front end send each other.
//!
//! A front end in another language starts the program `wpi-backend` and
//! talks to it over its standard input and output. Both directions are JSON
//! Lines: one JSON object per line, UTF-8, ended by a line feed. Standard
//! error carries diagnostics for a developer and nothing else.
//!
//! # From the backend
//!
//! - `{"type":"hello","protocol":1,"version":"0.1.0"}` is the first line:
//!   the version of this protocol ([`VERSION`]) and of the program.
//! - `{"type":"frame","seq":7,"frame":{...}}` is everything to show, a
//!   [`Frame`]. The first one follows the hello. A new one comes whenever
//!   the frame changed, at most about 30 times a second and always the
//!   newest; a frame replaces the one before it entirely. `seq` is the
//!   highest `seq` of the actions that were applied before the frame was
//!   built, 0 before the first. After every action a frame with at least
//!   its `seq` comes, also when nothing changed.
//! - `{"type":"effect","effect":{...}}` is something only the front end can
//!   do, an [`Effect`]: open a URL, show a file dialog, copy a text, quit,
//!   or, for a front end started with `--can-elevate`, start the backend
//!   again with administrator rights
//!   (`{"type":"effect","effect":{"kind":"use_administrator_rights"}}`).
//! - `{"type":"error","message":"..."}` answers a line that could not be
//!   read, or an action whose value is missing or of the wrong kind. The
//!   line is ignored otherwise.
//!
//! # From the front end
//!
//! - `{"type":"action","seq":7,"action":{...},"value":{"text":"RM-976"}}`
//!   says that the user used a control. `action` is the [`Action`] of that
//!   control exactly as the frame gave it; a front end does not look inside
//!   or build one. `value` is what the user entered, a [`Value`], for the
//!   controls that have one: `{"text":"..."}` for a text field,
//!   `{"flag":true}` for a box to tick, `{"index":1}` for a choice, and
//!   `{"path":"..."}` for the path that a file dialog returned. It is left
//!   out, or `null`, for buttons and links. `seq` is a number that the
//!   front end counts up from 1.
//! - `{"type":"quit"}` ends the program, as the end of the input does.
//!
//! # Text fields and `seq`
//!
//! The text of a field lives in the backend. A front end sends the whole
//! text with every change and shows what it has typed meanwhile. A frame
//! whose `seq` is lower than the `seq` of the last change it sent was built
//! before that change arrived: the front end then leaves the text of the
//! field it is typing in alone, and takes everything else from the frame.
//!
//! # The end
//!
//! When the input ends, or after `quit`, the backend accepts nothing new.
//! An operation that runs is not cut off, because it may be writing to the
//! phone: the backend waits for it, sends one last frame that shows how it
//! ended, and exits. A front end that closes its window during an operation
//! leaves the backend running until then.
//!
//! # An example
//!
//! Lines from the backend start with `<`, lines from the front end with
//! `>`; frames are shortened. Whole frames are in the folder
//! `tests/fixtures` of this crate, one [`Frame`] a file.
//!
//! ```text
//! < {"type":"hello","protocol":1,"version":"0.1.0"}
//! < {"type":"frame","seq":0,"frame":{"title":"Windows Phone Internals","page":{"id":"home",...},...}}
//! > {"type":"action","seq":1,"action":{"kind":"command","command":{"navigate":"download"}}}
//! < {"type":"frame","seq":1,"frame":{"page":{"id":"download",...},...}}
//! > {"type":"action","seq":2,"action":{"kind":"input","input":"product_type"},"value":{"text":"RM-976"}}
//! < {"type":"frame","seq":2,"frame":{...}}
//! > {"type":"action","seq":3,"action":{"kind":"pick_file","dialog":{...},"then":{"kind":"input","input":"dump_folder"}}}
//! < {"type":"effect","effect":{"kind":"pick_file","dialog":{"mode":"folder","title":"Select the target folder",...},"then":{"kind":"input","input":"dump_folder"}}}
//! < {"type":"frame","seq":3,"frame":{...}}
//! > {"type":"action","seq":4,"action":{"kind":"input","input":"dump_folder"},"value":{"path":"/home/me/dumps"}}
//! < {"type":"frame","seq":4,"frame":{...}}
//! > this is not JSON
//! < {"type":"error","message":"The line is not a message: ..."}
//! > {"type":"quit"}
//! ```

use serde::{Deserialize, Serialize};

use crate::ui::{Action, Effect, Frame, Value};

/// The version of the protocol, as the hello says it. It changes when a
/// front end written for the old one would not work any more.
pub const VERSION: u32 = 1;

/// A line from the backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromBackend {
    /// The first line.
    Hello {
        /// [`VERSION`].
        protocol: u32,
        /// The version of the program.
        version: String,
    },
    /// Everything to show now.
    Frame {
        /// The highest `seq` of the actions applied before the frame was
        /// built; 0 before the first.
        seq: u64,
        /// What to show.
        frame: Box<Frame>,
    },
    /// Something only the front end can do.
    Effect {
        /// What to do.
        effect: Effect,
    },
    /// A line of the front end could not be used.
    Error {
        /// Why, for the developer of the front end.
        message: String,
    },
}

/// A line from the front end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromFrontEnd {
    /// The user used a control.
    Action {
        /// A number that the front end counts up from 1.
        seq: u64,
        /// The action of the control, exactly as the frame gave it.
        action: Action,
        /// What the user entered, for a control that has a value.
        #[serde(default)]
        value: Option<Value>,
    },
    /// End the program, after the operation that runs.
    Quit,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Command, Screen};
    use crate::ui::Input;

    #[test]
    fn the_lines_have_the_names_of_the_description() {
        let hello = FromBackend::Hello {
            protocol: VERSION,
            version: "0.1.0".to_owned(),
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"type":"hello","protocol":1,"version":"0.1.0"}"#
        );
        let error = FromBackend::Error {
            message: "no".to_owned(),
        };
        assert_eq!(
            serde_json::to_string(&error).unwrap(),
            r#"{"type":"error","message":"no"}"#
        );
        let effect = FromBackend::Effect {
            effect: Effect::Quit,
        };
        assert_eq!(
            serde_json::to_string(&effect).unwrap(),
            r#"{"type":"effect","effect":{"kind":"quit"}}"#
        );
        let rights = FromBackend::Effect {
            effect: Effect::UseAdministratorRights,
        };
        assert_eq!(
            serde_json::to_string(&rights).unwrap(),
            r#"{"type":"effect","effect":{"kind":"use_administrator_rights"}}"#
        );
        let elevate = r#"{"type":"action","seq":4,"action":{"kind":"use_administrator_rights"}}"#;
        assert_eq!(
            serde_json::from_str::<FromFrontEnd>(elevate).unwrap(),
            FromFrontEnd::Action {
                seq: 4,
                action: Action::UseAdministratorRights,
                value: None,
            }
        );

        let navigate = r#"{"type":"action","seq":1,"action":{"kind":"command","command":{"navigate":"download"}}}"#;
        assert_eq!(
            serde_json::from_str::<FromFrontEnd>(navigate).unwrap(),
            FromFrontEnd::Action {
                seq: 1,
                action: Action::command(Command::Navigate(Screen::Download)),
                value: None,
            }
        );
        let typed = r#"{"type":"action","seq":2,"action":{"kind":"input","input":"product_type"},"value":{"text":"RM-976"}}"#;
        let message = FromFrontEnd::Action {
            seq: 2,
            action: Action::input(Input::ProductType),
            value: Some(Value::Text("RM-976".to_owned())),
        };
        assert_eq!(
            serde_json::from_str::<FromFrontEnd>(typed).unwrap(),
            message
        );
        assert_eq!(serde_json::to_string(&message).unwrap(), typed);
        // A button has no value: left out or null.
        let null = r#"{"type":"action","seq":3,"action":{"kind":"quit"},"value":null}"#;
        assert_eq!(
            serde_json::from_str::<FromFrontEnd>(null).unwrap(),
            FromFrontEnd::Action {
                seq: 3,
                action: Action::Quit,
                value: None,
            }
        );
        assert_eq!(
            serde_json::from_str::<FromFrontEnd>(r#"{"type":"quit"}"#).unwrap(),
            FromFrontEnd::Quit
        );
        assert!(serde_json::from_str::<FromFrontEnd>(r#"{"type":"dance"}"#).is_err());
    }

    #[test]
    fn a_frame_goes_through_a_line_unchanged() {
        let state = crate::demo::scenes::named("download-running").expect("the scene exists");
        let frame = crate::ui::frame(&state);
        let line = serde_json::to_string(&FromBackend::Frame {
            seq: 7,
            frame: Box::new(frame.clone()),
        })
        .unwrap();
        assert!(line.starts_with(r#"{"type":"frame","seq":7,"frame":{"#));
        assert!(!line.contains('\n'), "one message is one line");
        let FromBackend::Frame { seq, frame: back } = serde_json::from_str(&line).unwrap() else {
            panic!("a frame was sent");
        };
        assert_eq!(seq, 7);
        assert_eq!(*back, frame);
    }
}
