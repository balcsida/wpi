//! Tests with real windows: every scene and fixture is drawn with the
//! controls of Windows, and the controls are checked against what a frame
//! says. The windows lie far outside every screen, are shown without being
//! activated, and never take the keyboard focus; the pictures they make go
//! to `target/agent-wpi-win32/screenshots` unless `WPI_WIN32_NO_SCREENSHOTS`
//! is set.
//!
//! The tests run one after another on the main thread, which owns the
//! windows. `cargo test -p wpi-win32 --test windows -- <part of a name>`
//! runs only the tests whose name holds it.
//!
//! The only phone of these tests is the simulated one. With `--ignored`
//! none of them runs, only the tour of the real phones on USB, one after the
//! other: `cargo test -p wpi-win32 --test windows -- --ignored`. It reads a
//! phone and restarts it between modes, and writes nothing to it.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    tests::main();
}

#[cfg(windows)]
mod tests {
    use std::cell::RefCell;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use wpi_app::demo::scenes;
    use wpi_app::model::{Preferences, PreferencesFile, UiMode};
    use wpi_app::ui::{self, ButtonRole, Frame, Item, OverlayKind, Tone, Value};
    use wpi_phone_report::{PluggedIn, Report, each_phone};
    use wpi_win32::app::{App, Config, Host, Shown};
    use wpi_win32::geom::Rect;
    use wpi_win32::plan::{self, Class};
    use wpi_win32::style::Appearance;
    use wpi_win32::sys::{self, Hwnd, RunError};
    use wpi_win32::ui::Place;

    type Test = (&'static str, fn());

    pub fn main() {
        let filter: Vec<String> = std::env::args()
            .skip(1)
            .filter(|argument| !argument.starts_with('-'))
            .collect();
        let real_phone = std::env::args().any(|argument| argument == "--ignored");
        let mut tests: Vec<Test> = vec![
            ("every_scene_is_drawn", every_scene_is_drawn),
            ("the_fixtures_are_drawn", the_fixtures_are_drawn),
            (
                "a_label_that_changes_its_font_fits",
                a_label_that_changes_its_font_fits,
            ),
            (
                "controls_stay_when_a_frame_changes",
                controls_stay_when_a_frame_changes,
            ),
            ("typing_keeps_the_caret", typing_keeps_the_caret),
            (
                "the_page_stays_where_it_was_scrolled",
                the_page_stays_where_it_was_scrolled,
            ),
            ("the_log_only_grows", the_log_only_grows),
            ("a_dialog_follows_its_overlay", a_dialog_follows_its_overlay),
            ("escape_and_enter_in_dialogs", escape_and_enter_in_dialogs),
            (
                "escape_in_a_text_closes_nothing",
                escape_in_a_text_closes_nothing,
            ),
            ("folded_items_open_and_close", folded_items_open_and_close),
            ("the_restart_as_administrator", the_restart_as_administrator),
            ("the_demo_types_into_a_field", the_demo_types_into_a_field),
            (
                "the_demo_goes_through_the_unlock_assistant",
                the_demo_goes_through_the_unlock_assistant,
            ),
            (
                "closing_waits_for_the_operation",
                closing_waits_for_the_operation,
            ),
            ("a_panic_is_contained", a_panic_is_contained),
            (
                "windows_takes_the_notification",
                windows_takes_the_notification,
            ),
            (
                "the_tour_goes_through_the_demo_phone",
                the_tour_goes_through_the_demo_phone,
            ),
        ];
        if real_phone {
            tests = vec![(
                "the_tour_goes_through_a_real_phone",
                the_tour_goes_through_a_real_phone,
            )];
        }
        sys::use_96_dpi_on_this_thread();
        sys::init();
        let foreground = sys::foreground();
        let mut failed = Vec::new();
        let mut ran = 0;
        for (name, test) in tests {
            if !filter.is_empty() && !filter.iter().any(|part| name.contains(part.as_str())) {
                continue;
            }
            ran += 1;
            println!("test {name} ...");
            let outcome = std::panic::catch_unwind(test);
            // Whatever the test left must be gone, also after a failure.
            let left = our_windows();
            for window in &left {
                sys::destroy(*window);
            }
            while sys::peek_message().is_some() {}
            sys::forget_panic();
            match outcome {
                Ok(()) if left.is_empty() => println!("test {name} ... ok"),
                Ok(()) => {
                    println!("test {name} ... FAILED: it left {} windows", left.len());
                    failed.push(name);
                }
                Err(_) => {
                    println!("test {name} ... FAILED");
                    failed.push(name);
                }
            }
            // The user works on during the minutes that a real phone takes.
            if !real_phone {
                assert_eq!(
                    sys::foreground(),
                    foreground,
                    "{name} changed the window the user works with"
                );
            }
        }
        println!();
        println!(
            "test result: {}. {} passed; {} failed",
            if failed.is_empty() { "ok" } else { "FAILED" },
            ran - failed.len(),
            failed.len()
        );
        if !failed.is_empty() {
            println!("failed: {failed:?}");
            std::process::exit(1);
        }
    }

    /// The windows of this program that this thread still has.
    fn our_windows() -> Vec<Hwnd> {
        sys::thread_windows()
            .into_iter()
            .filter(|window| {
                let class = sys::class_name(*window);
                class.starts_with("Wpi") || class.eq_ignore_ascii_case("tooltips_class32")
            })
            .collect()
    }

    // ------------------------------------------------------------------
    // A host that only notes
    // ------------------------------------------------------------------

    #[derive(Default)]
    struct Notes {
        told: Vec<(String, bool)>,
        copied: Vec<String>,
        urls: Vec<String>,
        picks: usize,
        restarted: Vec<(String, String)>,
        asked_close: usize,
    }

    #[derive(Clone, Default)]
    struct TestHost {
        notes: Rc<RefCell<Notes>>,
        close_when_done: bool,
        panic_on_copy: bool,
        refuse_restart: bool,
        /// The path that every file dialog gives; without one it gives up.
        pick: Option<String>,
    }

    impl Host for TestHost {
        fn tell(&self, owner: Hwnd, title: &str, text: &str) {
            self.notes
                .borrow_mut()
                .told
                .push((format!("{title}: {text}"), sys::exists(owner)));
        }

        fn close_when_done(&self, _: Hwnd) -> bool {
            self.notes.borrow_mut().asked_close += 1;
            self.close_when_done
        }

        fn pick_file(&self, _: Hwnd, _: &ui::FileDialog) -> Option<String> {
            self.notes.borrow_mut().picks += 1;
            self.pick.clone()
        }

        fn open_url(&self, _: Hwnd, url: &str) {
            self.notes.borrow_mut().urls.push(url.to_owned());
        }

        fn copy(&self, _: Hwnd, text: &str) {
            if self.panic_on_copy {
                panic!("a test asked for this panic");
            }
            self.notes.borrow_mut().copied.push(text.to_owned());
        }

        fn restart_elevated(
            &self,
            _: Hwnd,
            program: &str,
            arguments: &str,
        ) -> Result<(), RunError> {
            if self.refuse_restart {
                return Err(RunError::Cancelled);
            }
            self.notes
                .borrow_mut()
                .restarted
                .push((program.to_owned(), arguments.to_owned()));
            Ok(())
        }
    }

    // ------------------------------------------------------------------
    // Windows and pictures
    // ------------------------------------------------------------------

    fn config(appearance: Appearance, width: i32, height: i32) -> Config {
        Config {
            appearance,
            elevated: false,
            rect: Some(Rect::new(-20000, -20000, width + 40, height + 80)),
            background: true,
        }
    }

    fn still(frame: Frame, width: i32, height: i32, appearance: Appearance) -> (App, TestHost) {
        let host = TestHost::default();
        let app = App::still(
            frame,
            Box::new(host.clone()),
            config(appearance, width, height),
        );
        app.resize(width, height);
        app.pump(Duration::from_millis(30));
        (app, host)
    }

    fn picture_folder() -> Option<PathBuf> {
        if std::env::var_os("WPI_WIN32_NO_SCREENSHOTS").is_some() {
            return None;
        }
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/agent-wpi-win32/screenshots");
        std::fs::create_dir_all(&folder).ok()?;
        Some(folder)
    }

    fn save(window: Hwnd, name: &str) {
        save_picture(sys::capture(window).expect("a picture of the window"), name);
    }

    fn save_picture(picture: sys::Picture, name: &str) {
        let Some(folder) = picture_folder() else {
            return;
        };
        let file = std::fs::File::create(folder.join(format!("{name}.png"))).expect("a file");
        let mut encoder =
            png::Encoder::new(std::io::BufWriter::new(file), picture.width, picture.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("a header");
        writer
            .write_image_data(&picture.rgba)
            .expect("the picture is written");
    }

    /// Pictures of the window and of its popup.
    fn shoot(app: &App, name: &str) {
        if picture_folder().is_none() {
            return;
        }
        save(app.window(), name);
        if let Some(popup) = app.popup() {
            // The compositor gives no picture of the popup that lies outside
            // every screen; the popup prints itself instead.
            let picture = sys::capture_printed(popup).expect("a picture of the popup");
            save_picture(picture, &format!("{name}-popup"));
        }
    }

    fn scene(name: &str) -> Frame {
        ui::frame(&scenes::named(name).unwrap_or_else(|| panic!("no scene {name:?}")))
    }

    fn fixtures() -> Vec<(String, Frame)> {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../wpi-app/tests/fixtures");
        let mut out = Vec::new();
        for entry in std::fs::read_dir(folder).expect("the fixtures") {
            let path = entry.expect("an entry").path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let text = std::fs::read_to_string(&path).expect("a fixture");
                let frame: Frame = serde_json::from_str(&text)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                let name = path
                    .file_stem()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned();
                out.push((name, frame));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    // ------------------------------------------------------------------
    // What a frame says, and what the window shows
    // ------------------------------------------------------------------

    fn words_of(items: &[Item], out: &mut Vec<String>) {
        let buttons = |buttons: &[ui::Button], out: &mut Vec<String>| {
            out.extend(buttons.iter().map(|button| button.label.clone()));
        };
        for item in items {
            match item {
                Item::Text(text) => out.push(text.text.clone()),
                Item::Note(note) => out.extend([note.label.clone(), note.text.clone()]),
                Item::Doc(doc) => {
                    for block in &doc.blocks {
                        if let ui::Block::Heading { text } | ui::Block::Subheading { text } = block
                        {
                            out.push(text.clone());
                        }
                    }
                }
                Item::Rows(rows) => {
                    for row in &rows.rows {
                        out.extend([row.label.clone(), row.value.clone()]);
                    }
                }
                Item::Field(field) => out.push(field.label.clone()),
                Item::Check(check) => out.push(check.label.clone()),
                Item::Choice(choice) => {
                    out.extend(choice.label.clone());
                    if choice.options.len() <= plan::MOST_RADIOS {
                        out.extend(choice.options.iter().map(|option| option.label.clone()));
                    }
                }
                Item::File(file) => {
                    out.extend(file.label.clone());
                    out.extend(file.path.clone());
                    buttons(&file.buttons, out);
                }
                Item::Buttons(row) => buttons(&row.buttons, out),
                Item::Progress(progress) => {
                    out.extend(progress.label.clone());
                    out.extend(progress.detail.clone());
                }
                Item::Checklist(list) => {
                    for entry in &list.entries {
                        out.extend([
                            entry.state_label.clone(),
                            entry.label.clone(),
                            entry.explanation.clone(),
                        ]);
                        buttons(&entry.buttons, out);
                    }
                }
                Item::Steps(steps) => out.extend(steps.steps.iter().map(|s| s.label.clone())),
                Item::List(list) => {
                    for row in &list.rows {
                        words_of(&row.items, out);
                    }
                }
                Item::Term(term) => out.extend([term.name.clone(), term.explanation.clone()]),
                Item::Details(details) => out.push(details.title.clone()),
            }
        }
    }

    /// The words of a frame that have to be in the window.
    fn words(frame: &Frame, wide: bool) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(overlay) = &frame.overlay {
            out.extend(overlay.title.clone());
            words_of(&overlay.items, &mut out);
            out.extend(overlay.buttons.iter().map(|button| button.label.clone()));
            if overlay.kind == OverlayKind::Disclaimer {
                out.retain(|word| !word.trim().is_empty());
                return out;
            }
        }
        out.push(frame.phone_line.text.clone());
        out.extend(frame.badges.iter().map(|badge| badge.text.clone()));
        out.extend(frame.mode.options.iter().map(|option| option.label.clone()));
        if wide {
            for group in &frame.navigation {
                out.extend(group.title.clone());
                out.extend(group.items.iter().map(|item| item.title.clone()));
            }
        }
        out.push(frame.page.title.clone());
        words_of(&frame.status, &mut out);
        for card in &frame.page.cards {
            out.extend(card.title.clone());
            words_of(&card.items, &mut out);
        }
        if frame.log.shown {
            out.push(frame.log.title.clone());
            out.extend(frame.log.buttons.iter().map(|button| button.label.clone()));
            out.extend(frame.log.lines.iter().map(|line| line.text.clone()));
        }
        out.retain(|word| !word.trim().is_empty());
        out
    }

    fn normal(text: &str) -> String {
        let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
        joined.trim().trim_end_matches(':').trim().to_owned()
    }

    /// Every text the window shows: controls, the pages, the log.
    fn shown_texts(app: &App) -> Vec<String> {
        let mut out: Vec<String> = app
            .controls()
            .into_iter()
            .filter(|control| control.visible)
            .map(|control| normal(&control.text))
            .collect();
        out.extend(app.nav_texts().iter().map(|text| normal(text)));
        let (_, log) = app.nav_and_log();
        if sys::is_visible(log) {
            out.push(normal(&sys::text(log)));
        }
        out
    }

    fn missing_words(app: &App, frame: &Frame, wide: bool) -> Vec<String> {
        let shown = shown_texts(app);
        words(frame, wide)
            .into_iter()
            .map(|word| normal(&word))
            .filter(|word| !shown.iter().any(|text| text.contains(word.as_str())))
            .collect()
    }

    /// Controls that reach past the right edge of the inside of their
    /// window.
    fn too_wide(app: &App) -> Vec<String> {
        let mut out = Vec::new();
        for control in app.controls().into_iter().filter(|control| control.visible) {
            let top = sys::root(control.window);
            let inside = sys::client_rect(top).w;
            if control.rect.x < 0 || control.rect.right() > inside {
                out.push(format!(
                    "{} ({:?}) at {:?} in {inside}",
                    control.key, control.place, control.rect
                ));
            }
        }
        out
    }

    /// Visible controls of one part that overlap.
    fn overlapping(app: &App) -> Vec<String> {
        let controls: Vec<Shown> = app
            .controls()
            .into_iter()
            .filter(|control| control.visible && control.rect.w > 0 && control.rect.h > 0)
            .collect();
        let mut out = Vec::new();
        for (index, one) in controls.iter().enumerate() {
            for other in &controls[index + 1..] {
                if one.place == other.place && one.rect.overlaps(&other.rect) {
                    // A drop-down list is as high as its list.
                    if one.class == Class::Combo || other.class == Class::Combo {
                        continue;
                    }
                    out.push(format!("{} and {}", one.key, other.key));
                }
            }
        }
        out
    }

    /// Labels whose text does not fit them in the font they have.
    fn cut_labels(app: &App) -> Vec<String> {
        app.controls()
            .into_iter()
            .filter(|control| control.visible && control.class == Class::Label)
            .filter(|control| !sys::text_fits(control.window))
            .map(|control| format!("{} {:?}", control.key, control.text))
            .collect()
    }

    fn check_frame(app: &App, frame: &Frame, width: i32, what: &str) {
        let cut = cut_labels(app);
        assert!(cut.is_empty(), "{what}: cut: {cut:?}");
        let missing = missing_words(app, frame, width >= 640);
        assert!(missing.is_empty(), "{what}: not in the window: {missing:?}");
        let wide = too_wide(app);
        assert!(wide.is_empty(), "{what}: too wide: {wide:?}");
        let overlaps = overlapping(app);
        assert!(overlaps.is_empty(), "{what}: overlapping: {overlaps:?}");
    }

    fn draw_all(frames: Vec<(String, Frame)>) {
        for (name, frame) in frames {
            for (width, height) in [(1000, 720), (420, 800)] {
                for (appearance, look) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")]
                {
                    let (app, _) = still(frame.clone(), width, height, appearance);
                    let what = format!("{name} at {width} {look}");
                    check_frame(&app, &frame, width, &what);
                    shoot(&app, &format!("{name}-{width}-{look}"));
                    app.end();
                }
            }
        }
    }

    fn every_scene_is_drawn() {
        draw_all(
            scenes::all()
                .into_iter()
                .map(|scene| (scene.name.to_owned(), ui::frame(&scene.state)))
                .collect(),
        );
    }

    /// The notification that asks the user to restart the phone, shown for
    /// real: Windows has to take it, and take it away again. It appears on
    /// the screen of whoever runs the tests, with its sound, so it runs only
    /// with `WPI_TEST_NOTIFICATION=1`. The app itself never notifies from a
    /// window of the tests.
    fn windows_takes_the_notification() {
        if std::env::var_os("WPI_TEST_NOTIFICATION").is_none_or(|value| value != "1") {
            println!("    (skipped: set WPI_TEST_NOTIFICATION=1 to see the notification)");
            return;
        }
        let (name, frame) = fixtures()
            .into_iter()
            .find(|(name, _)| name == "operation-restart")
            .expect("the fixture that asks for a restart");
        assert!(frame.attention.is_some(), "{name}");
        let (app, _host) = still(frame, 900, 640, Appearance::Light);
        assert!(
            sys::tell_user(
                app.window(),
                "Test of the wpi notification",
                "Nothing to do. This is how wpi asks you to restart the phone.",
            ),
            "Windows did not take the notification"
        );
        app.pump(Duration::from_secs(8));
        sys::tell_user_end(app.window());
        app.pump(Duration::from_millis(100));
        app.end();
    }

    fn the_fixtures_are_drawn() {
        draw_all(
            fixtures()
                .into_iter()
                .map(|(name, frame)| (format!("fixture-{name}"), frame))
                .collect(),
        );
    }

    fn each_item(frame: &mut Frame, change: &mut dyn FnMut(&mut Item)) {
        fn deep(items: &mut [Item], change: &mut dyn FnMut(&mut Item)) {
            for item in items {
                change(item);
                match item {
                    Item::List(list) => {
                        for row in &mut list.rows {
                            deep(&mut row.items, change);
                        }
                    }
                    Item::Details(details) => deep(&mut details.items, change),
                    _ => {}
                }
            }
        }
        deep(&mut frame.status, change);
        for card in &mut frame.page.cards {
            deep(&mut card.items, change);
        }
        if let Some(overlay) = &mut frame.overlay {
            deep(&mut overlay.items, change);
        }
    }

    /// A page with an edit control, from the scenes.
    fn frame_with_field() -> (Frame, String) {
        for scene in scenes::all() {
            let mut frame = ui::frame(&scene.state);
            if frame.overlay.is_some() {
                continue;
            }
            let mut found = None;
            each_item(&mut frame, &mut |item| {
                if let Item::Field(field) = item
                    && field.enabled
                    && found.is_none()
                {
                    found = Some(field.id.clone());
                }
            });
            if let Some(id) = found {
                return (frame, id);
            }
        }
        panic!("no scene has a field");
    }

    fn a_label_that_changes_its_font_fits() {
        let (app, _) = still(scene("assistant-check"), 1000, 720, Appearance::Light);
        for name in [
            "assistant-confirm",
            "assistant-working",
            "assistant-done",
            "assistant-check",
        ] {
            let frame = scene(name);
            app.show(frame.clone());
            app.pump(Duration::from_millis(20));
            check_frame(&app, &frame, 1000, name);
        }
        app.end();
    }

    fn controls_stay_when_a_frame_changes() {
        let frame = scene("home");
        let (app, _) = still(frame.clone(), 1000, 720, Appearance::Light);
        let before: Vec<Shown> = app.controls();
        assert!(!before.is_empty());
        // A different phone line: everything else stays as it is.
        let mut changed = frame.clone();
        changed.phone_line.text = "Lumia 950 in Flash mode".to_owned();
        app.show(changed.clone());
        app.pump(Duration::from_millis(20));
        let after = app.controls();
        for old in &before {
            let new = after
                .iter()
                .find(|control| control.key == old.key && control.class == old.class)
                .unwrap_or_else(|| panic!("{} is gone", old.key));
            assert_eq!(new.window, old.window, "{} was made again", old.key);
        }
        let line = app.find("head/phone").expect("the phone line");
        assert_eq!(line.text, "Lumia 950 in Flash mode");
        app.end();
    }

    fn typing_keeps_the_caret() {
        let (frame, id) = frame_with_field();
        let (app, _) = still(frame.clone(), 1000, 720, Appearance::Light);
        let edit = app
            .controls()
            .into_iter()
            .find(|control| {
                control.class == Class::Edit && control.key.contains(&format!("i:{id}/"))
            })
            .expect("the edit control");
        sys::set_text(edit.window, "");
        app.type_into(&edit.key, "RM-976");
        app.pump(Duration::from_millis(20));
        assert_eq!(sys::text(edit.window), "RM-976");
        let sent = app.sent();
        assert_eq!(
            sent.last().map(|(_, value)| value.clone()),
            Some(Some(Value::Text("RM-976".to_owned()))),
            "the text is sent as it is typed"
        );
        sys::select(edit.window, 2, 2);
        // The frame comes back with what was typed, and something else that
        // changed: the control is left alone.
        let mut typed = frame.clone();
        each_item(&mut typed, &mut |item| {
            if let Item::Field(field) = item
                && field.id == id
            {
                field.text = "RM-976".to_owned();
            }
        });
        typed.phone_line.text = "Another line".to_owned();
        app.show(typed.clone());
        app.pump(Duration::from_millis(20));
        let now = app.find(&edit.key).expect("the edit control");
        assert_eq!(now.window, edit.window, "the same control");
        assert_eq!(sys::text(edit.window), "RM-976");
        assert_eq!(sys::selection(edit.window), (2, 2), "the caret stayed");
        // A text the frame itself changes is put in.
        let mut replaced = typed.clone();
        each_item(&mut replaced, &mut |item| {
            if let Item::Field(field) = item
                && field.id == id
            {
                field.text = "RM-1085".to_owned();
            }
        });
        app.show(replaced);
        app.pump(Duration::from_millis(20));
        assert_eq!(sys::text(edit.window), "RM-1085");
        app.end();
    }

    /// The scene with the highest page at a narrow width.
    fn long_scene() -> Frame {
        scenes::all()
            .into_iter()
            .map(|scene| ui::frame(&scene.state))
            .filter(|frame| frame.overlay.is_none())
            .max_by_key(|frame| {
                frame
                    .page
                    .cards
                    .iter()
                    .map(|card| card.items.len() + 1)
                    .sum::<usize>()
            })
            .expect("scenes")
    }

    fn the_page_stays_where_it_was_scrolled() {
        let frame = long_scene();
        let (app, _) = still(frame.clone(), 420, 500, Appearance::Light);
        app.scroll_page(150);
        app.pump(Duration::from_millis(20));
        assert_eq!(
            app.page_position(),
            150,
            "the page {} is long enough",
            frame.page.id
        );
        let mut changed = frame.clone();
        changed.phone_line.text = "Another phone line".to_owned();
        app.show(changed.clone());
        app.pump(Duration::from_millis(20));
        assert_eq!(app.page_position(), 150, "an update keeps the place");
        let mut other = changed.clone();
        other.page.id = format!("{}-other", other.page.id);
        app.show(other);
        app.pump(Duration::from_millis(20));
        assert_eq!(app.page_position(), 0, "another page starts at the top");
        app.end();
    }

    fn the_log_only_grows() {
        let mut frame = scene("flash-ready");
        frame.log.shown = true;
        if frame.log.lines.is_empty() {
            frame.log.lines.push(ui::LogLine {
                time: "00:01".to_owned(),
                severity: ui::Severity::Info,
                text: "The first line.".to_owned(),
            });
        }
        let (app, _) = still(frame.clone(), 1000, 720, Appearance::Light);
        let (_, log) = app.nav_and_log();
        let before = sys::text(log);
        assert!(!before.is_empty());
        sys::select(log, 3, 7);
        let mut more = frame.clone();
        more.log.lines.push(ui::LogLine {
            time: "00:09".to_owned(),
            severity: ui::Severity::Warning,
            text: "One more line.".to_owned(),
        });
        app.show(more);
        app.pump(Duration::from_millis(20));
        let after = sys::text(log);
        assert!(after.starts_with(&before), "the old lines stay");
        assert_eq!(after.matches("One more line.").count(), 1);
        assert!(after.contains("Warning: One more line."));
        assert_eq!(sys::selection(log), (3, 7), "the selection stays");
        shoot(&app, "log-1000-light");
        app.end();
    }

    fn a_dialog_follows_its_overlay() {
        let frame = scene("unlock-confirm");
        let overlay = frame.overlay.clone().expect("a question");
        assert_eq!(overlay.kind, OverlayKind::Confirmation);
        let (app, _) = still(frame.clone(), 1000, 720, Appearance::Light);
        let popup = app.popup().expect("the popup is open");
        assert!(!sys::is_enabled(app.window()), "the main window waits");
        assert_eq!(
            app.focus_wanted(),
            Some(popup),
            "no answer gets the keyboard"
        );
        let mut without = frame.clone();
        without.overlay = None;
        app.show(without);
        app.pump(Duration::from_millis(20));
        assert!(app.popup().is_none(), "the popup closed");
        assert!(!sys::exists(popup));
        assert!(sys::is_enabled(app.window()), "the main window works again");
        assert!(
            app.sent().is_empty(),
            "closing it by the frame sends nothing"
        );
        app.end();
    }

    fn escape_and_enter_in_dialogs() {
        // A question: Escape sends what closing it sends; Enter answers
        // nothing.
        let frame = scene("unlock-confirm");
        let overlay = frame.overlay.clone().expect("a question");
        let (app, _) = still(frame, 1000, 720, Appearance::Light);
        assert_eq!(app.enter(), None, "Enter does not answer a question");
        app.escape();
        app.pump(Duration::from_millis(20));
        match &overlay.close {
            Some(close) => assert_eq!(app.sent(), [(close.clone(), None)]),
            None => assert!(app.sent().is_empty()),
        }
        app.end();

        // A result: its first answer has the keyboard and Enter.
        let frame = fixtures()
            .into_iter()
            .find(|(name, _)| name == "result")
            .expect("the result fixture")
            .1;
        let overlay = frame.overlay.clone().expect("a result");
        assert_eq!(overlay.kind, OverlayKind::Result);
        let (app, _) = still(frame, 1000, 720, Appearance::Light);
        let first = app
            .controls()
            .into_iter()
            .find(|control| control.place == Place::Popup && control.key.contains("/answers/"))
            .expect("an answer");
        assert_eq!(app.focus_wanted(), Some(first.window));
        assert!(app.enter().is_some());
        app.pump(Duration::from_millis(20));
        assert_eq!(app.sent(), [(overlay.buttons[0].action.clone(), None)]);
        app.end();

        // The disclaimer, which is in the main window: Enter gives its
        // first answer that can be given.
        let frame = fixtures()
            .into_iter()
            .find(|(name, _)| name == "disclaimer")
            .expect("the disclaimer fixture")
            .1;
        let overlay = frame.overlay.clone().expect("a disclaimer");
        assert_eq!(overlay.kind, OverlayKind::Disclaimer);
        let answer = overlay
            .buttons
            .iter()
            .find(|button| button.enabled)
            .expect("an answer");
        let (app, _) = still(frame, 1000, 720, Appearance::Light);
        assert!(app.enter().is_some());
        app.pump(Duration::from_millis(20));
        assert_eq!(app.sent(), [(answer.action.clone(), None)]);
        app.end();
    }

    fn folded_items_open_and_close() {
        let mut found = None;
        for scene in scenes::all() {
            let mut frame = ui::frame(&scene.state);
            if frame.overlay.is_some() {
                continue;
            }
            each_item(&mut frame, &mut |item| {
                if let Item::Details(details) = item
                    && found.is_none()
                {
                    found = Some(details.clone());
                }
            });
            if let Some(details) = found.take() {
                found = Some(details);
                let (app, _) = still(frame.clone(), 1000, 720, Appearance::Light);
                let toggle = app
                    .controls()
                    .into_iter()
                    .find(|control| {
                        control.key.ends_with(&format!(
                            "i:{}/open",
                            found.as_ref().map(|d| d.id.clone()).unwrap_or_default()
                        ))
                    })
                    .expect("the line that opens it");
                let count = app.controls().len();
                app.click(&toggle.key);
                app.pump(Duration::from_millis(20));
                assert!(app.controls().len() > count, "it opened");
                shoot(&app, &format!("{}-details-open-1000-light", scene.name));
                app.click(&toggle.key);
                app.pump(Duration::from_millis(20));
                assert_eq!(app.controls().len(), count, "it closed");
                assert!(app.sent().is_empty(), "nothing is sent for it");
                app.end();
                return;
            }
        }
        println!("  (no scene has folded items)");
    }

    fn the_restart_as_administrator() {
        let frame = scene("home");
        let (app, host) = still(frame.clone(), 1000, 720, Appearance::Light);
        let button = app.find("admin/button").expect("the restart");
        assert_eq!(button.text, plan::RESTART_LABEL);
        app.click("admin/button");
        let alive = app.pump(Duration::from_millis(30));
        assert!(!alive, "the window closes once the new one started");
        let restarted = host.notes.borrow().restarted.clone();
        assert_eq!(restarted.len(), 1);
        assert!(restarted[0].0.to_lowercase().ends_with(".exe"));
        app.end();

        // An administrator gets no such button, and the title says so.
        let host = TestHost::default();
        let mut setup = config(Appearance::Light, 1000, 720);
        setup.elevated = true;
        let app = App::still(frame, Box::new(host), setup);
        app.pump(Duration::from_millis(20));
        assert!(app.find("admin/button").is_none());
        assert!(sys::text(app.window()).ends_with("(Administrator)"));
        app.end();

        // The new copy opens on the page the user was on.
        let host = TestHost::default();
        let app = demo(host.clone());
        go_to(&app, "download");
        app.click("admin/button");
        app.pump(Duration::from_millis(30));
        let restarted = host.notes.borrow().restarted.clone();
        assert_eq!(restarted.len(), 1);
        assert!(
            restarted[0].1.ends_with("--screen download"),
            "{:?}",
            restarted[0].1
        );
        app.end();
    }

    // ------------------------------------------------------------------
    // The demo
    // ------------------------------------------------------------------

    fn demo(host: TestHost) -> App {
        let app = App::live(
            wpi_app::Options::demo(false),
            Box::new(host),
            config(Appearance::Light, 1000, 860),
        );
        app.resize(1000, 860);
        pump_until(&app, |frame| frame.overlay.is_some(), "the disclaimer");
        let frame = app.frame().expect("a frame");
        let overlay = frame.overlay.expect("the disclaimer");
        assert_eq!(overlay.kind, OverlayKind::Disclaimer);
        let first = app
            .controls()
            .into_iter()
            .find(|control| control.place == Place::Disclaimer && control.key.contains("/answers/"))
            .expect("the answer of the disclaimer");
        assert_eq!(app.focus_wanted(), Some(first.window));
        shoot(&app, "demo-disclaimer-1000-light");
        assert!(app.click(&first.key));
        pump_until(&app, |frame| frame.overlay.is_none(), "the disclaimer goes");
        app
    }

    fn pump_until(app: &App, done: impl Fn(&Frame) -> bool, what: &str) {
        for _ in 0..200 {
            assert!(
                app.pump(Duration::from_millis(25)),
                "the window ended while waiting for {what}"
            );
            if app.frame().is_some_and(|frame| done(&frame)) {
                return;
            }
        }
        panic!("waited in vain for {what}");
    }

    fn go_to(app: &App, page: &str) {
        select_in_tree(app, page);
        pump_until(app, |frame| frame.page.id == page, page);
    }

    fn select_in_tree(app: &App, page: &str) {
        let frame = app.frame().expect("a frame");
        let index = frame
            .navigation
            .iter()
            .flat_map(|group| &group.items)
            .position(|item| item.id == page)
            .unwrap_or_else(|| panic!("no page {page:?}"));
        assert!(app.select_page(index));
    }

    fn the_demo_types_into_a_field() {
        let app = demo(TestHost::default());
        go_to(&app, "download");
        let edit = app
            .controls()
            .into_iter()
            .find(|control| control.class == Class::Edit && control.enabled)
            .expect("a field");
        sys::set_text(edit.window, "");
        app.pump(Duration::from_millis(50));
        for character in ["R", "M", "-", "9", "7", "6"] {
            app.type_into(&edit.key, character);
            app.pump(Duration::from_millis(20));
        }
        assert_eq!(sys::text(edit.window), "RM-976");
        assert_eq!(sys::selection(edit.window), (6, 6));
        sys::select(edit.window, 2, 2);
        app.type_into(&edit.key, "X");
        app.pump(Duration::from_millis(100));
        assert_eq!(sys::text(edit.window), "RMX-976");
        assert_eq!(
            sys::selection(edit.window),
            (3, 3),
            "the caret stays behind the letter"
        );
        let mut held = None;
        each_item(&mut app.frame().expect("a frame"), &mut |item| {
            if let Item::Field(field) = item
                && field.text.starts_with("RMX")
            {
                held = Some(field.text.clone());
            }
        });
        assert_eq!(
            held.as_deref(),
            Some("RMX-976"),
            "the session holds what was typed"
        );
        shoot(&app, "demo-typing-1000-light");
        let ending = app.end();
        assert!(ending.panic.is_none());
        assert!(ending.frame.is_some());
    }

    fn current_step(frame: &Frame) -> Option<String> {
        let mut found = None;
        each_item(&mut frame.clone(), &mut |item| {
            if let Item::Steps(steps) = item
                && let Some(step) = steps.steps.iter().find(|step| step.current)
            {
                found = Some(step.label.clone());
            }
        });
        found
    }

    /// The control of a button of the frame, found by its label among the
    /// enabled buttons of the window.
    fn button_control(app: &App, label: &str) -> Option<Shown> {
        app.controls().into_iter().find(|control| {
            control.class == Class::Button
                && control.enabled
                && control.visible
                && control.text == label
        })
    }

    /// Goes through the unlock assistant by clicking the window. `stop`
    /// ends the walk early when it says so.
    fn walk_unlock(app: &App, stop: &dyn Fn(&App, &Frame) -> bool) -> Vec<String> {
        go_to(app, "unlock_assistant");
        let mut visited: Vec<String> = Vec::new();
        for turn in 0..80 {
            app.pump(Duration::from_millis(150));
            let frame = app.frame().expect("a frame");
            let missing = missing_words(app, &frame, true);
            assert!(
                missing.is_empty(),
                "turn {turn}: not in the window: {missing:?}"
            );
            if let Some(step) = current_step(&frame)
                && visited.last() != Some(&step)
            {
                shoot(app, &format!("demo-unlock-{}-1000-light", visited.len()));
                visited.push(step);
            }
            if stop(app, &frame) {
                break;
            }
            if let Some(overlay) = &frame.overlay {
                if overlay.kind == OverlayKind::Operation {
                    continue;
                }
                let answer = overlay.buttons.first().expect("an answer");
                let control = button_control(app, &answer.label).expect("the answer is a button");
                assert_eq!(control.place, Place::Popup);
                app.click(&control.key);
                continue;
            }
            let mut buttons = Vec::new();
            let mut checks = Vec::new();
            each_item(&mut frame.clone(), &mut |item| match item {
                Item::Buttons(row) => buttons.extend(row.buttons.iter().cloned()),
                Item::Checklist(list) => {
                    for entry in &list.entries {
                        buttons.extend(entry.buttons.iter().cloned());
                    }
                }
                Item::Check(check) => checks.push(check.clone()),
                _ => {}
            });
            if let Some(check) = checks.iter().find(|check| check.enabled && !check.checked) {
                let control = app
                    .controls()
                    .into_iter()
                    .find(|control| control.class == Class::Check && control.text == check.label)
                    .expect("the check box");
                app.click(&control.key);
                continue;
            }
            let pick = buttons
                .iter()
                .find(|button| button.enabled && button.role == ButtonRole::Danger)
                .or_else(|| {
                    buttons
                        .iter()
                        .find(|button| button.enabled && button.role == ButtonRole::Main)
                })
                .or_else(|| {
                    buttons
                        .iter()
                        .find(|button| button.enabled && !button.label.contains("again"))
                });
            match pick {
                Some(button) => {
                    let control = button_control(app, &button.label)
                        .unwrap_or_else(|| panic!("turn {turn}: no button {:?}", button.label));
                    app.click(&control.key);
                }
                None => break,
            }
        }
        visited
    }

    fn the_demo_goes_through_the_unlock_assistant() {
        let app = demo(TestHost::default());
        app.pump(Duration::from_millis(300));
        let visited = walk_unlock(&app, &|_, _| false);
        let names: Vec<&str> = visited.iter().map(String::as_str).collect();
        assert_eq!(names.first(), Some(&"1. Check"), "{names:?}");
        assert!(names.contains(&"2. Confirm"), "{names:?}");
        assert_eq!(names.last(), Some(&"4. Done"), "{names:?}");
        let ending = app.end();
        assert!(ending.panic.is_none());
        assert!(ending.frame.is_some());
    }

    fn closing_waits_for_the_operation() {
        let host = TestHost {
            close_when_done: true,
            ..TestHost::default()
        };
        let app = demo(host.clone());
        app.pump(Duration::from_millis(300));
        assert!(
            sys::may_end_session(app.window()),
            "nothing runs: the user may log off"
        );
        let mut asked = false;
        walk_unlock(&app, &|app, frame| {
            let running = frame
                .overlay
                .as_ref()
                .is_some_and(|overlay| overlay.kind == OverlayKind::Operation);
            if running {
                // Logging off would end the process in the middle of it.
                assert!(
                    !sys::may_end_session(app.window()),
                    "an operation runs: Windows is asked to wait"
                );
                app.close();
                true
            } else {
                false
            }
        });
        assert_eq!(host.notes.borrow().asked_close, 1, "the window asked");
        if app.find("closing/text").is_some() {
            asked = true;
            shoot(&app, "demo-closing-1000-light");
        }
        // The window closes by itself once the operation has ended.
        let mut ended = false;
        for _ in 0..400 {
            if !app.pump(Duration::from_millis(25)) {
                ended = true;
                break;
            }
        }
        assert!(asked || ended, "the waiting band was shown");
        assert!(ended, "the window closed after the operation");
        let ending = app.end();
        assert!(ending.panic.is_none());
        assert!(ending.frame.is_some());
    }

    /// The first shown control of one of `classes` at `place`.
    fn first_of(app: &App, place: Place, classes: &[Class]) -> Option<Shown> {
        app.controls().into_iter().find(|control| {
            control.visible && control.place == place && classes.contains(&control.class)
        })
    }

    fn escape_in_a_text_closes_nothing() {
        // A text of several lines that gets Escape asks its parent to
        // close. On a page that must not take the page away.
        for class in [Class::Doc, Class::Value] {
            let mut found = false;
            for scene in scenes::all() {
                let frame = ui::frame(&scene.state);
                if frame.overlay.is_some() {
                    continue;
                }
                let (app, _) = still(frame, 1000, 720, Appearance::Light);
                if let Some(text) = first_of(&app, Place::Page, &[class]) {
                    found = true;
                    let what = format!("{class:?} of {}", scene.name);
                    let before = app.controls().len();
                    app.key(text.window, sys::KEY_ESCAPE);
                    assert!(app.pump(Duration::from_millis(20)), "{what}: it runs");
                    assert!(sys::exists(text.window), "{what}: the text is there");
                    assert_eq!(app.controls().len(), before, "{what}: the page is whole");
                    assert!(app.sent().is_empty(), "{what}: nothing to close");
                    // Also when the request to close does reach the page.
                    sys::ask_to_close(sys::parent(text.window));
                    assert!(app.pump(Duration::from_millis(20)), "{what}: it runs");
                    assert!(sys::exists(text.window), "{what}: the page stays");
                }
                app.end();
                if found {
                    break;
                }
            }
            assert!(found, "a scene has a {class:?} on its page");
        }

        // In the log it must not end the program.
        let mut frame = scene("flash-ready");
        frame.log.shown = true;
        let (app, _) = still(frame, 1000, 720, Appearance::Light);
        let (_, log) = app.nav_and_log();
        assert!(sys::is_visible(log));
        app.key(log, sys::KEY_ESCAPE);
        assert!(app.pump(Duration::from_millis(20)), "the program runs on");
        assert!(sys::exists(app.window()));
        assert!(app.sent().is_empty());
        app.end();

        // In the text of an overlay it is the Escape of the overlay.
        let mut places = Vec::new();
        let frames = scenes::all()
            .into_iter()
            .map(|scene| ui::frame(&scene.state))
            .chain(fixtures().into_iter().map(|(_, frame)| frame));
        for frame in frames {
            let Some(overlay) = frame.overlay.clone() else {
                continue;
            };
            let place = match overlay.kind {
                OverlayKind::Disclaimer => Place::Disclaimer,
                OverlayKind::Confirmation | OverlayKind::Result => Place::Popup,
                _ => continue,
            };
            if places.contains(&place) {
                continue;
            }
            let (app, _) = still(frame, 1000, 720, Appearance::Light);
            if let Some(text) = first_of(&app, place, &[Class::Doc, Class::Value]) {
                places.push(place);
                let before = app.controls().len();
                app.key(text.window, sys::KEY_ESCAPE);
                assert!(app.pump(Duration::from_millis(20)));
                assert!(sys::exists(text.window), "{place:?}: the text is there");
                assert_eq!(app.controls().len(), before, "{place:?}: it is whole");
                match &overlay.close {
                    Some(close) => assert_eq!(app.sent(), [(close.clone(), None)]),
                    None => assert!(app.sent().is_empty()),
                }
            }
            app.end();
        }
        assert!(
            places.contains(&Place::Disclaimer),
            "the disclaimer has a text of several lines"
        );
    }

    fn a_panic_is_contained() {
        let host = TestHost {
            panic_on_copy: true,
            ..TestHost::default()
        };
        let app = demo(host.clone());
        // Show the log and copy it: the host panics in the window procedure.
        let toggle = app.find("head/log").expect("the log toggle");
        app.click(&toggle.key);
        app.pump(Duration::from_millis(50));
        let copy = app
            .controls()
            .into_iter()
            .find(|control| {
                control.place == Place::LogHead
                    && control.class == Class::Button
                    && control.text.contains("Copy")
            })
            .expect("the copy button of the log");
        app.click(&copy.key);
        let mut alive = true;
        for _ in 0..20 {
            alive = app.pump(Duration::from_millis(10));
            if !alive {
                break;
            }
        }
        assert!(!alive, "the loop stops after the panic");
        assert!(sys::panicked().is_some());
        let main = app.window();
        assert!(
            sys::exists(main),
            "nothing is torn down before the session ended"
        );
        let ending = app.end();
        assert_eq!(ending.panic.as_deref(), Some("a test asked for this panic"));
        assert!(ending.frame.is_some(), "the session was finished");
        let told = host.notes.borrow().told.clone();
        assert_eq!(told.len(), 1, "one message: {told:?}");
        assert!(told[0].0.contains("a test asked for this panic"));
        assert!(
            told[0].1,
            "the window still existed when the message was shown"
        );
        assert!(!sys::exists(main), "the windows are gone after the end");
    }

    // ------------------------------------------------------------------
    // The tour of a phone, simulated or real
    // ------------------------------------------------------------------

    /// How long the tour waits.
    #[derive(Clone, Copy)]
    struct Patience {
        /// For a boot loader mode, and for what is read from the phone.
        short: Duration,
        /// For Windows to start on the phone.
        boot: Duration,
    }

    const IN_NORMAL_MODE: &str = "The phone is in Normal (Windows Phone OS) mode.";
    const IN_FLASH_MODE: &str = "The phone is in Flash mode.";
    const RESULT_OK: &str = "o:result/answers/b:ok";

    fn the_tour_goes_through_the_demo_phone() {
        let limit = Duration::from_secs(5);
        tour(
            None,
            Patience {
                short: limit,
                boot: limit,
            },
        );
    }

    /// Opens the phones that are plugged in: only `--ignored` runs it.
    fn the_tour_goes_through_a_real_phone() {
        let patience = Patience {
            short: Duration::from_secs(120),
            // The program itself gives a phone 600 s to start Windows.
            boot: Duration::from_secs(660),
        };
        each_phone(|phone| {
            // One of the phone before would keep the window from working.
            sys::forget_panic();
            tour(Some(phone), patience);
        });
    }

    /// Reads a phone and restarts it between modes by clicking the window.
    /// It writes nothing to the phone and says yes to no question. Without a
    /// phone on USB it is the simulated one.
    fn tour(phone: Option<&PluggedIn>, patience: Patience) {
        let results = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("phone-tests");
        let mut report = Report::start(&results, "win32", phone.is_none());
        // A run with the demo leaves the files of a real phone alone.
        let (mut name, mut folder) = ("win32-demo", results.clone());
        let mut options = wpi_app::Options::demo(false);
        if let Some(phone) = phone {
            report = report.on(phone);
            (name, folder) = ("win32", phone.folder(&results));
            options = wpi_app::Options::system();
            options.socket = Some(phone.socket.clone());
        }
        std::fs::create_dir_all(&folder).expect("the folder of the tour");
        let xml = folder.join(format!("{name}-gpt.xml"));
        // The file of an earlier run must not pass for the one of this run.
        let _ = std::fs::remove_file(&xml);
        let preferences = PreferencesFile::in_memory();
        preferences
            .save(Preferences {
                mode: UiMode::Advanced,
                show_log: true,
            })
            .expect("memory takes the preferences");
        let host = TestHost {
            pick: Some(xml.display().to_string()),
            ..TestHost::default()
        };
        let app = App::live(
            wpi_app::Options {
                preferences,
                disclaimer_accepted: true,
                ..options
            },
            Box::new(host.clone()),
            config(Appearance::Light, 1000, 860),
        );
        app.resize(1000, 860);

        report.step("go to Normal mode");
        let mut outcome = catch_unwind(AssertUnwindSafe(|| bring_to_normal(&app, patience)));
        if outcome.is_ok() {
            outcome = catch_unwind(AssertUnwindSafe(|| {
                read_and_save(&app, patience, &xml, &report);
            }));
            if outcome.is_err() {
                report.failed();
            }
            // Also after a failure: the phone must not stay in another mode.
            let back = catch_unwind(AssertUnwindSafe(|| {
                report.step("back to Normal mode");
                bring_to_normal(&app, patience);
                report.step("save the log");
            }));
            outcome = outcome.and(back);
        }
        if let Some(detail) = app.frame().and_then(|frame| frame.phone_line.detail) {
            report.learn(&detail);
        }
        let log = catch_unwind(AssertUnwindSafe(|| {
            report.learn(&save_log(&app, &host, &folder.join(format!("{name}.log"))));
        }));
        // This waits for an operation that still runs. A panic that drops
        // the app would cut it off.
        let ending = app.end();
        if let Err(panic) = outcome.and(log) {
            resume_unwind(panic);
        }
        assert!(ending.panic.is_none());
        report.passed();
    }

    /// Brings the phone to Normal mode, also after a step that failed.
    fn bring_to_normal(app: &App, patience: Patience) {
        wait_for(
            app,
            patience.boot,
            |frame| !frame.phone_line.busy,
            "the end of the operation",
        );
        if app.find(RESULT_OK).is_some() {
            press(app, RESULT_OK);
            wait_for(
                app,
                patience.short,
                |frame| frame.overlay.is_none(),
                "the result to close",
            );
        }
        visit(app, "manual_mode", patience);
        // After an operation the page shows the old mode until the program
        // has looked at the bus again, which it does every 500 ms.
        let start = Instant::now();
        wait_for(
            app,
            patience.short,
            |frame| start.elapsed() >= Duration::from_secs(1) && mode_text(frame).is_some(),
            "the connected phone",
        );
        let frame = app.frame().expect("a frame");
        if mode_text(&frame) != Some(IN_NORMAL_MODE) {
            press(app, "c:mode-normal/i:switch/b:switch");
            wait_for(
                app,
                patience.boot,
                |frame| mode_text(frame) == Some(IN_NORMAL_MODE),
                "Normal mode",
            );
        }
    }

    /// From Normal mode: reads the info again, goes to Flash mode and saves
    /// the partition table there.
    fn read_and_save(app: &App, patience: Patience, xml: &Path, report: &Report) {
        const READ: &str = "c:actions/i:actions/b:read";
        const PRODUCT_CODE: &str = "c:section-general-info/i:rows/r:product-code/value";
        const CHOOSE: &str = "c:partition-table/i:file/buttons/b:choose";
        const START: &str = "c:partition-table/i:start/b:start";
        let enabled = |key: &str| app.find(key).is_some_and(|control| control.enabled);

        report.step("read the info");
        visit(app, "info", patience);
        wait_for(app, patience.short, |_| enabled(READ), "the info");
        // Reading again is no operation that the frame shows as busy. This
        // line of the log comes once each time the phone is read.
        let reads = |frame: &Frame| {
            let lines = frame.log.lines.iter();
            lines.filter(|line| line.text.starts_with("HWID: ")).count()
        };
        let before = reads(&app.frame().expect("a frame"));
        press(app, READ);
        wait_for(
            app,
            patience.short,
            |frame| {
                reads(frame) > before
                    && app
                        .find(PRODUCT_CODE)
                        .is_some_and(|code| !["", "Not reported"].contains(&code.text.as_str()))
            },
            "the product code of the phone, read again",
        );

        report.step("switch to Flash mode");
        visit(app, "manual_mode", patience);
        press(app, "c:mode-flash/i:switch/b:switch");
        wait_for(
            app,
            patience.short,
            |frame| mode_text(frame) == Some(IN_FLASH_MODE),
            "Flash mode",
        );

        report.step("save the partition table");
        visit(app, "backup", patience);
        press(app, CHOOSE);
        wait_for(app, patience.short, |_| enabled(START), "the chosen file");
        press(app, START);
        wait_for(
            app,
            patience.short,
            |frame| frame.overlay.as_ref().is_some_and(|o| o.id == "result"),
            "the partition table",
        );
        let frame = app.frame().expect("a frame");
        let result = frame.overlay.expect("the result");
        assert_eq!(result.tone, Tone::Good, "{result:?}");
        press(app, RESULT_OK);
        wait_for(
            app,
            patience.short,
            |frame| frame.overlay.is_none(),
            "the result to close",
        );
        let written = std::fs::read_to_string(xml).expect("the partition table was saved");
        assert!(written.contains("MainOS"), "{written}");
    }

    /// Writes the log of the program, as its copy button gives it, and
    /// returns it.
    fn save_log(app: &App, host: &TestHost, path: &Path) -> String {
        assert!(app.click("log/b:copy"), "the log cannot be copied");
        app.pump(Duration::from_millis(100));
        let copied = host.notes.borrow().copied.last().cloned();
        let copied = copied.expect("the copied log");
        std::fs::write(path, &copied).expect("the log is written");
        println!("    log: {}", path.display());
        copied
    }

    /// What Manual mode says about the phone, while one is connected.
    fn mode_text(frame: &Frame) -> Option<&str> {
        let mut cards = frame.page.cards.iter();
        let card = cards.find(|card| card.id == "manual-mode")?;
        card.items.iter().find_map(|item| match item {
            Item::Text(text) if text.id == "mode" => Some(text.text.as_str()),
            _ => None,
        })
    }

    /// Goes to a page as [`go_to`] does, with the waiting of the tour.
    fn visit(app: &App, page: &str, patience: Patience) {
        refuse_questions(app);
        select_in_tree(app, page);
        wait_for(app, patience.short, |frame| frame.page.id == page, page);
    }

    /// Clicks a button of the tour. One that is disabled or missing fails it.
    fn press(app: &App, key: &str) {
        refuse_questions(app);
        assert!(app.click(key), "{key} cannot be clicked");
    }

    /// [`pump_until`] with a time limit. It lets no question stand and does
    /// not wait on after an operation that failed.
    fn wait_for(app: &App, limit: Duration, done: impl Fn(&Frame) -> bool, what: &str) {
        let end = Instant::now() + limit;
        loop {
            refuse_questions(app);
            assert!(
                app.pump(Duration::from_millis(25)),
                "the window ended while waiting for {what}"
            );
            let frame = app.frame().expect("a frame");
            if done(&frame) {
                return;
            }
            if let Some(overlay) = &frame.overlay {
                assert_ne!(overlay.tone, Tone::Bad, "no {what}: {overlay:?}");
            }
            assert!(
                Instant::now() < end,
                "waited in vain for {what}: {}",
                frame.phone_line.text
            );
        }
    }

    /// Whether the program waits for an answer, or for a hand on the phone.
    fn asks(frame: &Frame) -> bool {
        let overlay = frame.overlay.as_ref();
        frame.attention.is_some() || overlay.is_some_and(|o| o.kind == OverlayKind::Confirmation)
    }

    /// The tour needs no confirmation. When the program asks for one all the
    /// same, this cancels, never confirms, and fails the tour.
    fn refuse_questions(app: &App) {
        let Some(frame) = app.frame().filter(asks) else {
            return;
        };
        let overlay = frame.overlay.as_ref();
        let cancelled = overlay.is_some_and(|o| app.click(&format!("o:{}/answers/b:cancel", o.id)));
        // The question has to go before the phone can be brought back.
        for _ in 0..200 {
            if !app.pump(Duration::from_millis(25)) || !app.frame().is_some_and(|f| asks(&f)) {
                break;
            }
        }
        panic!(
            "the program asks for something that is not part of the tour \
             (cancelled: {cancelled}): {:?} {overlay:?}",
            frame.attention
        );
    }
}
