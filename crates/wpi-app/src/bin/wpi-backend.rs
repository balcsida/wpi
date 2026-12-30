//! The program behind a front end in another language.
//!
//! `wpi-backend` runs a [`Session`] and serves it as JSON Lines: it writes
//! the screen as data to its standard output and reads what the user did
//! from its standard input. The lines are described in [`wpi_app::protocol`].
//! In short:
//!
//! ```text
//! < {"type":"hello","protocol":1,"version":"0.1.0"}
//! < {"type":"frame","seq":0,"frame":{...}}
//! > {"type":"action","seq":1,"action":{...},"value":{"text":"RM-976"}}
//! < {"type":"frame","seq":1,"frame":{...}}
//! > {"type":"quit"}
//! ```
//!
//! `wpi-backend` works with the phones on the USB bus. `wpi-backend --demo`
//! and `wpi-backend --demo-unlocked` work with a simulated Lumia instead.
//! A front end that can start the backend again with administrator rights
//! says so with `--can-elevate`: a disk that may not be opened then gets a
//! button that asks the front end for that.
//!
//! When the input ends, the program accepts nothing new, lets the operation
//! that runs end, and exits.

use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use wpi_app::protocol::{self, FromBackend, FromFrontEnd};
use wpi_app::session::ArgumentError;
use wpi_app::ui::Frame;
use wpi_app::{Options, Session};

/// The shortest time between two frames: about 30 a second.
const FRAME_EVERY: Duration = Duration::from_millis(33);

/// What the main thread waits for.
enum News {
    /// A background thread of the session has something new.
    Woken,
    /// A line of the front end.
    Line(String),
    /// A line that is not UTF-8.
    Unreadable,
    /// The input has ended.
    End,
}

/// The flag of a front end that can start this program again with
/// administrator rights.
const CAN_ELEVATE: &str = "--can-elevate";

/// The options that the arguments ask for: those of [`Options`], and
/// [`CAN_ELEVATE`].
fn options(arguments: impl IntoIterator<Item = String>) -> Result<Options, ArgumentError> {
    let mut can_elevate = false;
    let rest: Vec<String> = arguments
        .into_iter()
        .filter(|argument| {
            let flag = argument == CAN_ELEVATE;
            can_elevate |= flag;
            !flag
        })
        .collect();
    let mut options = Options::from_arguments(rest)?;
    options.can_elevate = can_elevate;
    Ok(options)
}

/// The text of `--help`.
fn help() -> String {
    format!(
        "Usage: wpi-backend [--demo | --demo-unlocked] [--socket SOCKET] [{CAN_ELEVATE}]\n\nServes the interface \
         as JSON Lines on standard input and output.\n\n{}\n  {CAN_ELEVATE}    The front end \
         can start this program again with administrator rights.",
        Options::help()
    )
}

fn main() -> ExitCode {
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(ArgumentError::Help) => {
            println!("{}", help());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };

    let (sender, news) = mpsc::channel();
    // One message is enough for any number of wake calls that the main
    // thread has not seen yet.
    let woken = Arc::new(AtomicBool::new(false));
    let session = {
        let sender = sender.clone();
        let woken = Arc::clone(&woken);
        Session::start(options, move || {
            if !woken.swap(true, Ordering::AcqRel) {
                // The main thread may be at its end already.
                let _ = sender.send(News::Woken);
            }
        })
    };
    std::thread::spawn(move || read_input(&sender));

    let mut output = Output::new();
    output.send(&FromBackend::Hello {
        protocol: protocol::VERSION,
        version: env!("CARGO_PKG_VERSION").to_owned(),
    });
    serve(session, &news, &woken, &mut output);
    ExitCode::SUCCESS
}

/// Reads the lines of the front end until the input ends.
fn read_input(sender: &Sender<News>) {
    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        let news = match input.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => News::End,
            Ok(_) => match std::str::from_utf8(&line) {
                Ok(text) => News::Line(text.to_owned()),
                Err(_) => News::Unreadable,
            },
        };
        let end = matches!(news, News::End);
        if sender.send(news).is_err() || end {
            return;
        }
    }
}

/// The standard output, one message a line.
struct Output {
    out: std::io::Stdout,
    /// The front end does not read any more.
    closed: bool,
}

impl Output {
    fn new() -> Self {
        Output {
            out: std::io::stdout(),
            closed: false,
        }
    }

    fn send(&mut self, message: &FromBackend) {
        if self.closed {
            return;
        }
        let mut line = match serde_json::to_string(message) {
            Ok(line) => line,
            Err(error) => {
                eprintln!("A message could not be written as JSON: {error}");
                return;
            }
        };
        line.push('\n');
        let mut out = self.out.lock();
        if out
            .write_all(line.as_bytes())
            .and_then(|()| out.flush())
            .is_err()
        {
            self.closed = true;
        }
    }
}

/// The frame that was sent last, to know when the next one is due.
struct Sent {
    frame: Frame,
    /// The number of the session for that frame.
    revision: u64,
    seq: u64,
    at: Instant,
}

/// Runs the session until the front end ends it, then lets the running
/// operation end.
fn serve(mut session: Session, news: &Receiver<News>, woken: &AtomicBool, output: &mut Output) {
    // The highest `seq` that was applied.
    let mut seq = 0;
    let mut sent = send_frame(&session, seq, output);

    loop {
        if output.closed {
            // Nobody reads any more: the same as the end of the input.
            break;
        }
        let due = sent.revision != session.revision() || sent.seq != seq;
        let next = if due {
            let wait = FRAME_EVERY.saturating_sub(sent.at.elapsed());
            if wait.is_zero() {
                sent = send_frame(&session, seq, output);
                continue;
            }
            // Meanwhile more may come in: the frame that is sent then is
            // the newest.
            match news.recv_timeout(wait) {
                Ok(next) => next,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match news.recv() {
                Ok(next) => next,
                Err(_) => break,
            }
        };
        match next {
            News::Woken => {
                woken.store(false, Ordering::Release);
                session.poll();
            }
            News::Line(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<FromFrontEnd>(&line) {
                    Ok(FromFrontEnd::Action {
                        seq: given,
                        action,
                        value,
                    }) => {
                        seq = seq.max(given);
                        if let Err(error) = action.to_command(value.as_ref()) {
                            output.send(&FromBackend::Error {
                                message: format!("The action {given} was not carried out: {error}"),
                            });
                            continue;
                        }
                        session.poll();
                        for effect in session.act(action, value) {
                            output.send(&FromBackend::Effect { effect });
                        }
                    }
                    Ok(FromFrontEnd::Quit) => break,
                    Err(error) => output.send(&FromBackend::Error {
                        message: format!("The line is not a message: {error}"),
                    }),
                }
            }
            News::Unreadable => output.send(&FromBackend::Error {
                message: "The line is not a message: it is not UTF-8".to_owned(),
            }),
            News::End => break,
        }
    }

    // An operation that runs may be writing to the phone: it ends first.
    if session.is_busy() {
        eprintln!("Waiting for the operation on the phone to end.");
    }
    let last = session.finish();
    if last != sent.frame || sent.seq != seq {
        output.send(&FromBackend::Frame {
            seq,
            frame: Box::new(last),
        });
    }
}

fn send_frame(session: &Session, seq: u64, output: &mut Output) -> Sent {
    let frame = session.frame();
    output.send(&FromBackend::Frame {
        seq,
        frame: Box::new(frame.clone()),
    });
    Sent {
        frame,
        revision: session.revision(),
        seq,
        at: Instant::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(list: &[&str]) -> Result<Options, ArgumentError> {
        options(list.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn the_front_end_says_whether_it_can_get_administrator_rights() {
        let with = arguments(&["--can-elevate", "--demo"]).unwrap();
        assert!(with.can_elevate);
        assert!(with.demo.is_some());
        let after = arguments(&["--demo-unlocked", "--can-elevate"]).unwrap();
        assert!(after.can_elevate);
        assert!(after.demo.is_some_and(|demo| demo.unlocked));
        assert!(!arguments(&["--demo"]).unwrap().can_elevate);
        assert_eq!(
            arguments(&["--can-elevate", "--fast"])
                .unwrap_err()
                .to_string(),
            "Unknown argument: --fast. Try --help."
        );
        assert_eq!(
            arguments(&["--can-elevate", "--help"]).unwrap_err(),
            ArgumentError::Help
        );
        // Without --demo it is the real phone: only looked at here.
        assert!(
            arguments(&["--can-elevate"])
                .is_ok_and(|options| options.can_elevate && options.demo.is_none())
        );
        let help = help();
        assert!(help.starts_with(
            "Usage: wpi-backend [--demo | --demo-unlocked] [--socket SOCKET] [--can-elevate]"
        ));
        assert!(help.contains("\n  --can-elevate    The front end can start"));
    }
}
