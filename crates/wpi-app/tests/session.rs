//! The session on the simulated phone: what a front end starts, polls and
//! gives actions to.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use wpi_app::demo::{self, DemoBus, DemoConfig, DemoLumia};
use wpi_app::model::{Command, Connection, PreferencesFile, Screen, Target};
use wpi_app::session::ArgumentError;
use wpi_app::ui::{self, Action, Effect, Frame, Input, Item, OverlayKind, Value};
use wpi_app::{Demo, Options, Session};
use wpi_core::Bus;

/// A session with the channel that its wake calls arrive on.
struct Run {
    session: Session,
    woken: Receiver<()>,
}

fn run(options: Options) -> Run {
    let (wake, woken) = mpsc::channel();
    let session = Session::start(options, move || {
        // The test may be gone already.
        let _ = wake.send(());
    });
    Run { session, woken }
}

/// A demo whose disclaimer was accepted before.
fn accepted() -> Options {
    Options {
        disclaimer_accepted: true,
        ..Options::demo(false)
    }
}

impl Run {
    /// Polls, as a front end does when it is woken, until the frame is as
    /// asked.
    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Frame) -> bool) -> Frame {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.session.poll();
            let frame = self.session.frame();
            if done(&frame) {
                return frame;
            }
            assert!(
                Instant::now() < deadline,
                "waited in vain for: {what}\n{:#?}",
                frame.phone_line
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(50));
        }
    }

    fn connected(&mut self) -> Frame {
        self.until("the phone to be read", |frame| {
            frame.phone_line.detail.is_some() && !frame.phone_line.busy
        })
    }

    fn act(&mut self, action: Action) -> Vec<Effect> {
        self.session.act(action, None)
    }

    fn go(&mut self, screen: Screen) -> Frame {
        self.act(Action::command(Command::Navigate(screen)));
        self.session.frame()
    }
}

fn items(frame: &Frame) -> Vec<&Item> {
    fn deep<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
        for item in items {
            out.push(item);
            match item {
                Item::List(list) => list.rows.iter().for_each(|row| deep(&row.items, out)),
                Item::Details(details) => deep(&details.items, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for card in &frame.page.cards {
        deep(&card.items, &mut out);
    }
    out
}

#[test]
fn the_demo_starts_with_the_disclaimer_and_finds_its_phone() {
    let mut run = run(Options::demo(false));
    let first = run.session.frame();
    assert_eq!(first.badges.len(), 1, "the demo says that it is one");
    let disclaimer = first.overlay.expect("the disclaimer comes first");
    assert_eq!(disclaimer.kind, OverlayKind::Disclaimer);
    assert_eq!(first.page.id, "home");

    let effects = run.act(disclaimer.buttons[0].action.clone());
    assert!(effects.is_empty());
    assert_eq!(run.session.frame().overlay, None);

    let frame = run.connected();
    assert!(frame.phone_line.text.contains("Lumia") || frame.phone_line.detail.is_some());
    // The background thread woke the front end at least once to tell.
    assert!(run.woken.try_iter().count() > 0 || run.session.revision() > 0);
    // The frame is what the state gives, nothing else.
    assert_eq!(frame, ui::frame(run.session.state()));
    run.session.finish();
}

#[test]
fn actions_change_the_frame_and_what_was_typed_stays() {
    let mut run = run(accepted());
    let before = run.session.revision();
    let frame = run.session.frame();
    let download = frame
        .navigation
        .iter()
        .flat_map(|group| &group.items)
        .find(|item| item.id == "download")
        .expect("Simple mode lists the firmware page")
        .clone();
    assert!(!download.selected);
    run.act(download.action);
    let frame = run.session.frame();
    assert_eq!(frame.page.id, "download");
    assert!(run.session.revision() > before);
    assert!(!run.session.poll() || run.session.frame().page.id == "download");

    let field = items(&frame)
        .into_iter()
        .find_map(|item| match item {
            Item::Field(field) if field.id == "product-type" => Some(field.clone()),
            _ => None,
        })
        .expect("the page has the product type");
    let revision = run.session.revision();
    let effects = run
        .session
        .act(field.action.clone(), Some(Value::Text("RM-9".to_owned())));
    assert!(effects.is_empty());
    assert_eq!(run.session.state().lumiadb.product_type, "RM-9");
    assert_eq!(run.session.revision(), revision + 1);

    // A value of the wrong kind changes nothing.
    run.session
        .act(field.action.clone(), Some(Value::Flag(true)));
    run.session.act(field.action, None);
    assert_eq!(run.session.state().lumiadb.product_type, "RM-9");
    assert_eq!(run.session.revision(), revision + 1);

    // The switch of the header: an index into its options.
    let mode = run.session.frame().mode;
    assert_eq!(mode.selected, Some(0));
    run.session.act(mode.action, Some(Value::Index(1)));
    assert_eq!(run.session.frame().mode.selected, Some(1));
    assert!(run.session.frame().log.shown, "Advanced shows the log");
    run.session.finish();
}

#[test]
fn what_only_the_front_end_can_do_comes_back_as_an_effect() {
    let mut run = run(accepted());
    run.connected();

    // The log goes to the clipboard as text.
    let effects = run.act(Action::CopyLog);
    let [Effect::Copy { text }] = effects.as_slice() else {
        panic!("copying the log gives a text: {effects:?}");
    };
    assert_eq!(*text, run.session.state().log_text());
    assert!(!text.is_empty(), "the phone was logged");
    assert_eq!(
        run.act(Action::Copy {
            text: "a hash".to_owned()
        }),
        [Effect::Copy {
            text: "a hash".to_owned()
        }]
    );

    // A link of a text page.
    let frame = run.go(Screen::GettingStarted);
    let link = items(&frame)
        .into_iter()
        .find_map(|item| match item {
            Item::Doc(doc) => doc.blocks.iter().find_map(|block| match block {
                ui::Block::Para { spans } => spans
                    .iter()
                    .filter_map(|span| span.link.clone())
                    .find(|link| matches!(link, Action::OpenUrl { .. })),
                _ => None,
            }),
            _ => None,
        })
        .expect("Getting started links to the web");
    let Action::OpenUrl { url } = link.clone() else {
        unreachable!()
    };
    assert_eq!(run.act(link), [Effect::OpenUrl { url }]);

    // A file: the dialog comes back with the action that takes the path.
    let frame = run.go(Screen::Dump);
    let pick = items(&frame)
        .into_iter()
        .find_map(|item| match item {
            Item::File(file) if file.id == "folder" => Some(file.buttons[0].action.clone()),
            _ => None,
        })
        .expect("the Dump page asks for a folder");
    let revision = run.session.revision();
    let effects = run.act(pick);
    assert_eq!(
        run.session.revision(),
        revision,
        "a dialog changes nothing yet"
    );
    let [Effect::PickFile { dialog, then }] = effects.as_slice() else {
        panic!("a dialog is asked for: {effects:?}");
    };
    assert_eq!(dialog.mode, ui::DialogMode::Folder);
    assert_eq!(*then, Action::input(Input::DumpFolder));
    run.session
        .act(then.clone(), Some(Value::Path("dumps".to_owned())));
    let frame = run.session.frame();
    let chosen = items(&frame)
        .into_iter()
        .find_map(|item| match item {
            Item::File(file) if file.id == "folder" => file.path.clone(),
            _ => None,
        })
        .expect("the folder is shown");
    assert_eq!(chosen, "dumps");

    // Administrator rights are only the front end's to get.
    let revision = run.session.revision();
    assert_eq!(
        run.act(Action::UseAdministratorRights),
        [Effect::UseAdministratorRights]
    );
    assert_eq!(run.session.revision(), revision, "nothing changed here");

    assert_eq!(run.act(Action::Quit), [Effect::Quit]);
    run.session.finish();
}

#[test]
fn the_mode_and_the_disclaimer_outlast_the_session() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings").join("wpi-gui.txt");
    let options = || Options {
        demo: Some(Demo::default()),
        preferences: PreferencesFile::at(&file),
        disclaimer_accepted: false,
        can_elevate: false,
        screen: None,
        socket: None,
    };

    let mut first = run(options());
    let frame = first.session.frame();
    let disclaimer = frame.overlay.expect("a first start shows the disclaimer");
    assert_eq!(frame.mode.selected, Some(0));
    first.act(disclaimer.buttons[0].action.clone());
    first
        .session
        .act(frame.mode.action.clone(), Some(Value::Index(1)));
    first.connected();
    first.session.finish();
    assert!(file.exists(), "the mode was written");
    let settings = folder.path().join("settings");
    assert!(settings.join("wpi-disclaimer.txt").exists());
    // What the phone told is kept next to them.
    let phones =
        std::fs::read_to_string(settings.join("wpi-phones.txt")).expect("the phone was remembered");
    assert!(phones.contains("product_type=RM-976\n"), "{phones}");

    let second = run(options());
    let frame = second.session.frame();
    assert_eq!(frame.overlay, None, "the disclaimer was accepted before");
    assert_eq!(frame.mode.selected, Some(1));
    assert_eq!(
        second.session.state().known_phones.phones()[0].product_type,
        "RM-976"
    );
    second.session.finish();

    // A front end that keeps the acceptance itself says so.
    let other = tempfile::tempdir().unwrap();
    let told = run(Options {
        demo: Some(Demo::default()),
        preferences: PreferencesFile::at(other.path().join("wpi-gui.txt")),
        disclaimer_accepted: true,
        can_elevate: false,
        screen: None,
        socket: None,
    });
    assert_eq!(told.session.frame().overlay, None);
    told.session.finish();
}

/// Starts the switch to flash mode and waits until it runs.
fn switching(run: &mut Run) -> Frame {
    let before = run.connected();
    run.act(Action::command(Command::Switch(Target::Mode(
        wpi_core::Mode::Flash,
    ))));
    run.until("the switch to start", |frame| frame.phone_line.busy);
    before
}

#[test]
fn finish_lets_the_running_operation_end() {
    let mut run = run(accepted());
    let before = switching(&mut run);
    let overlay = run.session.frame().overlay.expect("the operation is shown");
    assert_eq!(overlay.kind, OverlayKind::Operation);

    // The end of the program, in the middle of the operation.
    let last = run.session.finish();
    assert!(!last.phone_line.busy, "the operation was waited for");
    assert_ne!(
        last.phone_line.text, before.phone_line.text,
        "the phone arrived in the other mode"
    );
    assert!(
        last.overlay
            .as_ref()
            .is_none_or(|overlay| overlay.kind != OverlayKind::Operation),
        "{:?}",
        last.overlay
    );
}

#[test]
fn a_session_that_is_dropped_waits_for_the_operation_as_well() {
    let bus = DemoBus::new();
    let mut sim = bus.sim().clone();
    let environment = demo::environment(&bus);
    let (wake, woken) = mpsc::channel();
    let session = Session::start_on(bus, environment, accepted(), move || {
        let _ = wake.send(());
    });
    let mut run = Run { session, woken };
    let before = sim.devices().unwrap();
    switching(&mut run);
    drop(run);
    // The phone is where the operation took it, not somewhere on the way.
    let after = sim.devices().unwrap();
    assert_eq!(after.len(), 1, "the phone is back on the bus: {after:?}");
    assert_ne!(after[0].product_id, before[0].product_id);
}

#[test]
fn the_arguments_choose_the_phone() {
    let arguments =
        |list: &[&str]| Options::from_arguments(list.iter().map(|argument| (*argument).to_owned()));
    assert_eq!(
        arguments(&["--demo"]).unwrap().demo,
        Some(Demo { unlocked: false })
    );
    assert_eq!(
        arguments(&["--demo-unlocked"]).unwrap().demo,
        Some(Demo { unlocked: true })
    );
    assert_eq!(arguments(&["--help"]).unwrap_err(), ArgumentError::Help);
    assert_eq!(
        arguments(&["--fast"]).unwrap_err().to_string(),
        "Unknown argument: --fast. Try --help."
    );
    // No argument means the real phone: only looked at here, never started.
    let options = arguments(&[]);
    assert!(options.is_ok_and(|options| options.demo.is_none()));
    assert!(Options::help().contains("--demo-unlocked"));
}

#[test]
fn the_socket_says_which_phone_to_use() {
    let arguments =
        |list: &[&str]| Options::from_arguments(list.iter().map(|argument| (*argument).to_owned()));
    for given in [&["--socket", "01:2.3"][..], &["--socket=01:2.3"]] {
        let options = arguments(given).unwrap();
        assert_eq!(options.socket.as_deref(), Some("01:2.3"));
        assert_eq!(options.demo, None);
    }
    let both = arguments(&["--socket", "USB 1", "--demo"]).unwrap();
    assert_eq!(both.socket.as_deref(), Some("USB 1"));
    assert!(both.demo.is_some());
    assert_eq!(arguments(&["--demo"]).unwrap().socket, None);
    for without in [&["--socket"][..], &["--socket="], &["--socket", "--demo"]] {
        assert_eq!(
            arguments(without).unwrap_err(),
            ArgumentError::NoSocket,
            "{without:?}"
        );
    }
    assert!(Options::help().contains("--socket"));

    // The copy with administrator rights goes on with the same phone.
    let given = ["--socket".to_owned(), "01:2.3".to_owned()];
    let restart = wpi_app::session::arguments_for_restart(&given, Screen::Info);
    let options = Options::from_arguments(restart).unwrap();
    assert_eq!(options.socket.as_deref(), Some("01:2.3"));
}

#[test]
fn a_session_with_a_socket_only_opens_the_phone_there() {
    let bus = DemoBus::new();
    let sim = bus.sim().clone();
    let environment = demo::environment(&bus);
    let options = Options {
        socket: Some("USB 2".to_owned()),
        ..accepted()
    };
    let (wake, woken) = mpsc::channel();
    let session = Session::start_on(bus, environment, options, move || {
        let _ = wake.send(());
    });
    let mut run = Run { session, woken };
    let other = "The chosen phone is not connected, another one is";
    run.until("the other phone to be seen", |frame| {
        frame.phone_line.text == other
    });
    assert_eq!(sim.connections_opened(), 0);

    sim.plug("USB 2", DemoLumia::new(DemoConfig::default()));
    run.connected();
    let Connection::Connected { device, .. } = &run.session.state().connection else {
        panic!("{:?}", run.session.state().connection);
    };
    assert_eq!(device.socket, "USB 2");
}

#[test]
fn the_copy_with_administrator_rights_opens_on_the_same_page() {
    let arguments = |list: &[String]| Options::from_arguments(list.iter().cloned());
    let restart = wpi_app::session::arguments_for_restart(
        &[
            "--demo".to_owned(),
            "--screen".to_owned(),
            "download".to_owned(),
        ],
        Screen::EnableRootAccess,
    );
    assert_eq!(restart, ["--demo", "--screen", "enable_root_access"]);
    let options = arguments(&restart).unwrap();
    assert_eq!(options.screen, Some(Screen::EnableRootAccess));
    assert!(options.demo.is_some());
    assert_eq!(
        arguments(&["--screen=unlock_assistant".to_owned()])
            .unwrap()
            .screen,
        Some(Screen::UnlockAssistant)
    );
    assert_eq!(
        arguments(&["--screen".to_owned(), "nowhere".to_owned()])
            .unwrap_err()
            .to_string(),
        "Unknown argument: --screen nowhere. Try --help."
    );
    for screen in Screen::ALL {
        let restart = wpi_app::session::arguments_for_restart(&[], screen);
        assert_eq!(
            arguments(&restart).unwrap().screen,
            Some(screen),
            "{screen:?}"
        );
    }

    // The demo opens there.
    let mut options = Options::demo(false);
    options.screen = Some(Screen::EnableRootAccess);
    options.disclaimer_accepted = true;
    let session = Session::start(options, || {});
    assert_eq!(session.state().screen, Screen::EnableRootAccess);
}
