//! The program `wpi-backend`, as a front end in another language uses it:
//! started as a process, always with the simulated phone, and spoken to in
//! lines of JSON that are taken apart without the types of this crate.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How long a test waits for the backend before it gives up.
const PATIENCE: Duration = Duration::from_secs(60);

/// A running backend with the simulated phone.
struct Backend {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<Value>,
    hello: Value,
    /// The newest frame, and the `seq` it came with.
    frame: Value,
    frame_seq: u64,
    frames: usize,
    effects: Vec<Value>,
    errors: Vec<String>,
    /// The `seq` of the action that was sent last.
    seq: u64,
}

impl Backend {
    /// Starts the program. The only phone a test ever works with is the
    /// simulated one, so the argument is not a parameter.
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_wpi-backend"))
            .arg("--demo")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the backend starts");
        let output = child.stdout.take().expect("the output is a pipe");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let line = line.expect("the backend writes UTF-8");
                let message: Value =
                    serde_json::from_str(&line).expect("every line of the backend is JSON");
                assert!(message.is_object(), "every line is an object: {line}");
                if sender.send(message).is_err() {
                    return;
                }
            }
        });
        let mut backend = Backend {
            input: child.stdin.take(),
            child,
            lines,
            hello: Value::Null,
            frame: Value::Null,
            frame_seq: 0,
            frames: 0,
            effects: Vec::new(),
            errors: Vec::new(),
            seq: 0,
        };
        backend.hello = backend
            .lines
            .recv_timeout(PATIENCE)
            .expect("the backend says hello");
        assert!(backend.read(), "the first frame follows the hello");
        backend
    }

    /// Takes in the next line of the backend. `false` at the end of its
    /// output.
    #[track_caller]
    fn read(&mut self) -> bool {
        let message = match self.lines.recv_timeout(PATIENCE) {
            Ok(message) => message,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the backend says nothing"),
        };
        match message["type"].as_str() {
            Some("frame") => {
                let seq = message["seq"].as_u64().expect("a frame has a seq");
                assert!(seq >= self.frame_seq, "the seq of the frames never falls");
                assert!(seq <= self.seq, "no frame is ahead of what was sent");
                self.frame_seq = seq;
                self.frame = message["frame"].clone();
                self.frames += 1;
            }
            Some("effect") => self.effects.push(message["effect"].clone()),
            Some("error") => self.errors.push(
                message["message"]
                    .as_str()
                    .expect("an error has a message")
                    .to_owned(),
            ),
            _ => panic!("a line of an unknown type: {message}"),
        }
        true
    }

    /// Reads until the newest frame is as asked, and returns it.
    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + PATIENCE;
        while !done(&self.frame) {
            assert!(
                Instant::now() < deadline,
                "waited in vain for: {what}\n{:#}",
                self.frame["overlay"]
            );
            assert!(self.read(), "the output ended while waiting for: {what}");
        }
        self.frame.clone()
    }

    /// Reads until the frame that answers the action sent last has come.
    #[track_caller]
    fn answered(&mut self) -> Value {
        while self.frame_seq < self.seq {
            assert!(self.read(), "the output ended before the answer");
        }
        self.frame.clone()
    }

    /// The phone was found and read, and nothing runs.
    #[track_caller]
    fn connected(&mut self) -> Value {
        self.until("the phone to be read", |frame| {
            !frame["phone_line"]["detail"].is_null() && frame["phone_line"]["busy"] == false
        })
    }

    fn write(&mut self, text: &[u8]) {
        let input = self.input.as_mut().expect("the input is open");
        input.write_all(text).expect("the backend reads");
        input.flush().expect("the backend reads");
    }

    /// Sends an action as it was found in a frame, with the value of the
    /// control.
    fn send(&mut self, action: &Value, value: Option<Value>) {
        self.seq += 1;
        let mut message = json!({"type": "action", "seq": self.seq, "action": action});
        if let Some(value) = value {
            message["value"] = value;
        }
        self.write(format!("{message}\n").as_bytes());
    }

    /// Uses a control and waits for the frame that answers it.
    #[track_caller]
    fn act(&mut self, action: &Value, value: Option<Value>) -> Value {
        self.send(action, value);
        self.answered()
    }

    /// Closes the input, reads what the backend still says, and waits for
    /// its end.
    #[track_caller]
    fn end(mut self) -> (ExitStatus, Value) {
        self.input = None;
        while self.read() {}
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .expect("the backend can be waited for")
            {
                return (status, self.frame.clone());
            }
            assert!(Instant::now() < deadline, "the backend does not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Backend {
    /// A test that failed leaves no process behind. The phone is simulated,
    /// so nothing is cut off that matters.
    fn drop(&mut self) {
        self.input = None;
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Every object in `value`, itself included, depth first.
fn objects(value: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    let mut todo = vec![value];
    while let Some(next) = todo.pop() {
        match next {
            Value::Object(map) => {
                out.push(next);
                todo.extend(map.values().rev());
            }
            Value::Array(list) => todo.extend(list.iter().rev()),
            _ => {}
        }
    }
    out
}

/// The first thing with this id in `value`.
#[track_caller]
fn by_id<'a>(value: &'a Value, id: &str) -> &'a Value {
    objects(value)
        .into_iter()
        .find(|object| object["id"] == id)
        .unwrap_or_else(|| panic!("nothing with the id {id:?} in {value:#}"))
}

fn has_id(value: &Value, id: &str) -> bool {
    objects(value).into_iter().any(|object| object["id"] == id)
}

/// The first control with this id in `value`: a thing with an action. A row
/// of buttons may have the id of its button.
fn control<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    objects(value)
        .into_iter()
        .find(|object| object["id"] == id && object["action"].is_object())
}

/// The action of the control with this id.
#[track_caller]
fn action_of(value: &Value, id: &str) -> Value {
    control(value, id)
        .unwrap_or_else(|| panic!("no control with the id {id:?} in {value:#}"))["action"]
        .clone()
}

fn accept_disclaimer(backend: &mut Backend) -> Value {
    let accept = action_of(&backend.frame["overlay"], "continue");
    backend.act(&accept, None)
}

fn advanced(backend: &mut Backend) -> Value {
    let mode = backend.frame["mode"]["action"].clone();
    backend.act(&mode, Some(json!({"index": 1})))
}

fn go(backend: &mut Backend, page: &str) -> Value {
    let entry = action_of(&backend.frame["navigation"], page);
    let frame = backend.act(&entry, None);
    assert_eq!(frame["page"]["id"], page);
    frame
}

#[test]
fn the_backend_says_hello_and_shows_the_first_frame() {
    let backend = Backend::start();
    assert_eq!(
        backend.hello,
        json!({"type": "hello", "protocol": 1, "version": env!("CARGO_PKG_VERSION")})
    );
    assert_eq!(backend.frame_seq, 0);
    let frame = &backend.frame;
    assert_eq!(frame["title"], "Windows Phone Internals");
    assert_eq!(frame["page"]["id"], "home");
    assert_eq!(frame["overlay"]["kind"], "disclaimer");
    assert_eq!(frame["badges"].as_array().map(Vec::len), Some(1));
    assert_eq!(frame["mode"]["selected"], 0);
    // The frame is what the library calls a frame.
    let typed: wpi_app::ui::Frame =
        serde_json::from_value(frame.clone()).expect("the frame has the shape of the library");
    assert_eq!(serde_json::to_value(&typed).unwrap(), *frame);

    let (status, _) = backend.end();
    assert!(status.success());
}

#[test]
fn actions_change_the_frames_that_come_back() {
    let mut backend = Backend::start();
    let frame = accept_disclaimer(&mut backend);
    assert_eq!(backend.frame_seq, 1);
    assert!(frame["overlay"].is_null());
    backend.connected();

    let frame = go(&mut backend, "download");
    assert_eq!(by_id(&frame["navigation"], "download")["selected"], true);
    assert_eq!(by_id(&frame["navigation"], "home")["selected"], false);

    // A text field: the whole text travels with the action of the field.
    let field = by_id(&frame["page"], "product-type").clone();
    assert_eq!(field["kind"], "field");
    let before = backend.frames;
    let frame = backend.act(&field["action"], Some(json!({"text": "RM-9"})));
    assert_eq!(by_id(&frame["page"], "product-type")["text"], "RM-9");
    assert_eq!(backend.frame_seq, backend.seq);
    assert!(backend.frames > before);
    // Nothing else moved: the field is the same thing with the same action.
    let after = by_id(&frame["page"], "product-type");
    assert_eq!(after["action"], field["action"]);
    assert_eq!(after["label"], field["label"]);

    // A box to tick sends a flag.
    let partial = by_id(&frame["page"], "partial").clone();
    assert_eq!(partial["kind"], "check");
    let ticked = partial["checked"]
        .as_bool()
        .expect("a box is ticked or not");
    let frame = backend.act(&partial["action"], Some(json!({"flag": !ticked})));
    assert_eq!(by_id(&frame["page"], "partial")["checked"], !ticked);

    // Every action is answered with a frame, also one that changes nothing.
    let frames = backend.frames;
    backend.act(&partial["action"], Some(json!({"flag": !ticked})));
    assert_eq!(backend.frames, frames + 1);
    assert!(backend.errors.is_empty(), "{:?}", backend.errors);

    let (status, _) = backend.end();
    assert!(status.success());
}

#[test]
fn what_is_typed_fast_comes_back_in_few_frames_with_the_newest_text() {
    let mut backend = Backend::start();
    accept_disclaimer(&mut backend);
    backend.connected();
    let frame = go(&mut backend, "download");
    let field = action_of(&frame["page"], "product-code");

    let before = backend.frames;
    let started = Instant::now();
    let count: u64 = 200;
    let mut burst = String::new();
    for typed in 1..=count {
        let seq = backend.seq + typed;
        let line = json!({
            "type": "action",
            "seq": seq,
            "action": field,
            "value": {"text": format!("code {typed}")},
        });
        burst.push_str(&format!("{line}\n"));
    }
    backend.seq += count;
    backend.write(burst.as_bytes());
    let frame = backend.answered();
    let took = started.elapsed();
    assert_eq!(
        by_id(&frame["page"], "product-code")["text"],
        format!("code {count}")
    );
    // About 30 frames a second, not one for every key.
    let frames = backend.frames - before;
    let allowed = usize::try_from(took.as_millis() / 33).unwrap_or(usize::MAX) + 2;
    assert!(
        frames <= allowed,
        "{frames} frames in {took:?}, {allowed} allowed"
    );
    assert!(backend.errors.is_empty(), "{:?}", backend.errors);
}

#[test]
fn a_simulated_operation_is_started_confirmed_and_ends() {
    let folder = tempfile::tempdir().unwrap();
    let image = common::ffu_file(folder.path(), 200);
    let image = image.to_str().expect("the temporary folder is text");

    let mut backend = Backend::start();
    accept_disclaimer(&mut backend);
    backend.connected();
    advanced(&mut backend);
    let frame = go(&mut backend, "flash");

    // The file: the button asks the front end for a dialog, and the path
    // that the dialog gave goes back with the action that came along.
    let card = by_id(&frame["page"]["cards"], "flash");
    let row = by_id(card, "image");
    assert_eq!(row["kind"], "file");
    let pick = row["buttons"][0]["action"].clone();
    assert_eq!(pick["kind"], "pick_file");
    backend.act(&pick, None);
    let effect = backend.effects.pop().expect("the dialog is asked for");
    assert_eq!(effect["kind"], "pick_file");
    assert_eq!(effect["dialog"]["mode"], "open");
    assert!(effect["dialog"]["title"].is_string());
    assert_eq!(effect["then"], pick["then"]);
    backend.send(&effect["then"], Some(json!({"path": image})));

    // The first card of the page is the one for an original FFU.
    let frame = backend.until("the image to be read", |frame| {
        control(&frame["page"], "start").is_some_and(|start| start["enabled"] == true)
    });
    let card = by_id(&frame["page"]["cards"], "flash");
    let start = control(card, "start")
        .expect("the card has its button")
        .clone();
    assert!(start["why_disabled"].is_null());

    // Start asks first.
    let frame = backend.act(&start["action"], None);
    let question = &frame["overlay"];
    assert_eq!(question["kind"], "confirmation");
    assert_eq!(question["id"], "confirm-flash");
    let confirm = action_of(question, "confirm");

    // Confirmed, it runs, with progress, and ends with a result.
    backend.send(&confirm, None);
    let frame = backend.until("the operation to run", |frame| {
        frame["overlay"]["kind"] == "operation"
    });
    assert!(frame["overlay"]["title"].is_string());
    assert_eq!(frame["phone_line"]["busy"], true);
    assert_eq!(
        control(&frame["page"], "start").map(|start| &start["enabled"]),
        Some(&json!(false)),
        "nothing else starts meanwhile"
    );
    backend.until("progress", |frame| {
        frame["overlay"]["kind"] == "operation"
            && has_id(&frame["overlay"], "progress")
            && by_id(&frame["overlay"], "progress")["fraction"]
                .as_f64()
                .is_some_and(|fraction| fraction > 0.0)
    });
    let frame = backend.until("the result", |frame| frame["overlay"]["kind"] == "result");
    assert_eq!(frame["overlay"]["tone"], "good", "{:#}", frame["overlay"]);
    assert_eq!(frame["phone_line"]["busy"], false);

    let ok = action_of(&frame["overlay"], "ok");
    let frame = backend.act(&ok, None);
    assert!(frame["overlay"].is_null());
    assert!(backend.errors.is_empty(), "{:?}", backend.errors);

    let (status, _) = backend.end();
    assert!(status.success());
}

#[test]
fn effects_come_for_what_only_the_front_end_can_do() {
    let mut backend = Backend::start();
    // Exit on the disclaimer: the backend asks the front end to quit, and
    // goes on until the front end does.
    let exit = action_of(&backend.frame["overlay"], "exit");
    backend.act(&exit, None);
    assert_eq!(backend.effects, [json!({"kind": "quit"})]);
    backend.effects.clear();

    accept_disclaimer(&mut backend);
    backend.connected();
    let frame = advanced(&mut backend);
    assert_eq!(frame["log"]["shown"], true);
    let lines = frame["log"]["lines"].as_array().expect("the log has lines");
    assert!(!lines.is_empty());

    // The log goes to the clipboard as one text.
    let copy = action_of(&frame["log"], "copy");
    backend.act(&copy, None);
    let effect = backend.effects.pop().expect("the text to copy comes");
    assert_eq!(effect["kind"], "copy");
    let text = effect["text"].as_str().expect("a text");
    let last = lines.last().unwrap()["text"].as_str().unwrap();
    assert!(text.contains(last), "{text}");

    // A link.
    let frame = go(&mut backend, "getting_started");
    let link = objects(&frame["page"])
        .into_iter()
        .find(|object| object["link"]["kind"] == "open_url")
        .expect("the page links to the web")["link"]
        .clone();
    backend.act(&link, None);
    assert_eq!(
        backend.effects,
        [json!({"kind": "open_url", "url": link["url"]})]
    );
    assert!(backend.errors.is_empty(), "{:?}", backend.errors);
}

#[test]
fn an_unreadable_line_gets_an_error_and_is_ignored() {
    let mut backend = Backend::start();
    let before = backend.frame.clone();
    let field_free = [
        &b"this is not JSON\n"[..],
        b"{\"type\":\"dance\"}\n",
        b"[1, 2]\n",
        b"{\"type\":\"action\",\"seq\":1}\n",
        b"\xff\xfe\n",
    ];
    for line in field_free {
        backend.write(line);
    }
    // An empty line is no message and no error.
    backend.write(b"\n");
    while backend.errors.len() < 5 {
        assert!(backend.read(), "an error is the answer");
    }
    assert!(
        backend
            .errors
            .iter()
            .all(|error| error.starts_with("The line is not a message: ")),
        "{:?}",
        backend.errors
    );
    assert_eq!(backend.frame, before, "nothing changed");
    backend.errors.clear();

    // A value of the wrong kind, and none where one is needed.
    accept_disclaimer(&mut backend);
    let frame = go(&mut backend, "download");
    let field = action_of(&frame["page"], "product-type");
    let text = by_id(&frame["page"], "product-type")["text"].clone();
    for value in [Some(json!({"flag": true})), None] {
        let frame = backend.act(&field, value);
        assert_eq!(by_id(&frame["page"], "product-type")["text"], text);
        let error = backend.errors.pop().expect("the action is refused");
        assert!(
            error.starts_with(&format!("The action {} was not carried out: ", backend.seq)),
            "{error}"
        );
    }

    // The backend still works.
    let frame = backend.act(&field, Some(json!({"text": "RM-1"})));
    assert_eq!(by_id(&frame["page"], "product-type")["text"], "RM-1");
    assert!(backend.errors.is_empty(), "{:?}", backend.errors);
}

#[test]
fn quit_ends_the_program() {
    let mut backend = Backend::start();
    let accept = action_of(&backend.frame["overlay"], "continue");
    backend.write(b"{\"type\":\"quit\"}\n");
    // What comes after it is not read any more.
    let late = json!({"type": "action", "seq": 1, "action": accept});
    let _ = backend
        .input
        .as_mut()
        .expect("the input is open")
        .write_all(format!("{late}\n").as_bytes());
    let (status, last) = backend.end();
    assert!(status.success());
    assert_eq!(
        last["overlay"]["kind"], "disclaimer",
        "nothing was applied after quit"
    );
}

#[test]
fn the_end_of_the_input_lets_the_running_operation_end() {
    let mut backend = Backend::start();
    accept_disclaimer(&mut backend);
    let before = backend.connected();
    advanced(&mut backend);
    let frame = go(&mut backend, "manual_mode");

    // The switch to flash mode restarts the phone, which takes a while.
    let switch = objects(by_id(&frame["page"], "mode-flash"))
        .into_iter()
        .find(|object| object["action"].is_object())
        .expect("the card has its button")["action"]
        .clone();
    backend.send(&switch, None);
    let running = backend.until("the switch to run", |frame| {
        frame["overlay"]["kind"] == "operation"
    });
    assert_eq!(running["phone_line"]["busy"], true);

    // The front end goes away in the middle of it.
    let (status, last) = backend.end();
    assert!(status.success());
    assert_eq!(
        last["phone_line"]["busy"], false,
        "the switch was waited for"
    );
    assert_ne!(last["overlay"]["kind"], "operation");
    assert_ne!(
        last["phone_line"]["text"], before["phone_line"]["text"],
        "the phone arrived in the other mode"
    );
    assert!(
        last["phone_line"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("Flash")),
        "{}",
        last["phone_line"]
    );
}

#[test]
fn the_help_names_the_flag_of_a_front_end_that_can_get_administrator_rights() {
    // `--help` ends the program before anything is opened.
    let output = Command::new(env!("CARGO_BIN_EXE_wpi-backend"))
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .expect("the backend starts");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("the help is UTF-8");
    assert!(
        text.starts_with(
            "Usage: wpi-backend [--demo | --demo-unlocked] [--socket SOCKET] [--can-elevate]"
        ),
        "{text}"
    );
    assert!(text.contains("  --can-elevate    "), "{text}");
}

#[test]
fn the_flag_of_a_front_end_that_can_get_administrator_rights_is_taken() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wpi-backend"))
        .args(["--can-elevate", "--demo"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the backend starts");
    let mut lines = BufReader::new(child.stdout.take().expect("a pipe")).lines();
    let hello: Value =
        serde_json::from_str(&lines.next().expect("a line").expect("UTF-8")).expect("JSON");
    assert_eq!(hello["type"], "hello");
    drop(child.stdin.take());
    assert!(child.wait().expect("the backend ends").success());
}
