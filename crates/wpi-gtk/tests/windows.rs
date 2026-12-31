//! Tests that open windows: every frame of the demo is drawn into a picture,
//! and the controls are checked against what a frame says.
//!
//! They need a display, so they run under `xvfb-run -a`, with
//! `GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=none`. Without a display they
//! say so and pass. GTK only works on the main thread, so the tests have a
//! main of their own and run one after the other.
//!
//! No test opens a phone unless asked for: sessions are `Options::demo`, and
//! the frames of the scenes of `wpi-app` come without any session. Pictures go
//! to `target/agent-wpi-gtk/screenshots/` unless `WPI_GTK_NO_SCREENSHOTS` is
//! set.
//!
//! `cargo test -p wpi-gtk --test windows -- --ignored` runs only the tour of
//! the real phones on USB, one after the other. It needs a display. It reads a
//! phone and restarts it between modes, and writes nothing to it.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::RefCell;
    use std::panic::AssertUnwindSafe;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use adw::prelude::*;
    use gtk::{gio, glib};
    use wpi_app::demo::scenes;
    use wpi_app::model::{Preferences, PreferencesFile, UiMode};
    use wpi_app::ui::{self, Action, Frame, Value};
    use wpi_gtk::Ui;
    use wpi_phone_report::{PluggedIn, Report, each_phone};

    type Done = Rc<RefCell<Vec<(Action, Option<Value>)>>>;

    pub fn main() {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let real_phone = arguments.iter().any(|argument| argument == "--ignored");
        let filters: Vec<String> = arguments
            .into_iter()
            .filter(|argument| !argument.starts_with('-'))
            .collect();
        if adw::init().is_err() {
            if real_phone {
                eprintln!("no display: the tour of the phone cannot run");
                std::process::exit(101);
            }
            println!("no display: the window tests are skipped");
            return;
        }
        let with_a_phone: &[(&str, fn())] = &[(
            "the_tour_goes_through_the_real_phone",
            the_tour_goes_through_the_real_phone,
        )];
        let without_a_phone: &[(&str, fn())] = &[
            ("every_scene_is_drawn", every_scene_is_drawn),
            (
                "the_long_pages_are_drawn_whole",
                the_long_pages_are_drawn_whole,
            ),
            ("the_fixtures_are_drawn", the_fixtures_are_drawn),
            (
                "controls_stay_when_a_frame_changes",
                controls_stay_when_a_frame_changes,
            ),
            (
                "the_page_stays_where_it_was_scrolled",
                the_page_stays_where_it_was_scrolled,
            ),
            (
                "the_header_and_the_sidebar_send_their_actions",
                the_header_and_the_sidebar_send_their_actions,
            ),
            ("the_log_only_grows", the_log_only_grows),
            ("a_dialog_follows_its_overlay", a_dialog_follows_its_overlay),
            ("the_demo_types_into_a_field", the_demo_types_into_a_field),
            (
                "the_icon_is_only_named_when_it_can_be_drawn",
                the_icon_is_only_named_when_it_can_be_drawn,
            ),
            (
                "the_demo_goes_through_the_unlock_assistant",
                the_demo_goes_through_the_unlock_assistant,
            ),
            (
                "the_tour_goes_through_the_demo_phone",
                the_tour_goes_through_the_demo_phone,
            ),
        ];
        let tests = if real_phone {
            with_a_phone
        } else {
            without_a_phone
        };
        let mut failed = Vec::new();
        let mut passed = 0;
        for (name, test) in tests {
            if !filters.is_empty() && !filters.iter().any(|filter| name.contains(filter.as_str())) {
                continue;
            }
            print!("test {name} ... ");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            match std::panic::catch_unwind(test) {
                Ok(()) => {
                    println!("ok");
                    passed += 1;
                }
                Err(_) => {
                    println!("FAILED");
                    failed.push(*name);
                }
            }
        }
        println!(
            "\ntest result: {}. {passed} passed; {} failed",
            if failed.is_empty() { "ok" } else { "FAILED" },
            failed.len()
        );
        if !failed.is_empty() {
            std::process::exit(101);
        }
    }

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    fn application() -> adw::Application {
        thread_local! {
            static APP: adw::Application = {
                let app = adw::Application::builder()
                    .application_id("io.github.balcsida.wpi.tests")
                    .flags(gio::ApplicationFlags::NON_UNIQUE)
                    .build();
                app.register(gio::Cancellable::NONE).expect("the test application registers");
                app
            };
        }
        APP.with(Clone::clone)
    }

    /// Lets the main loop work for `time`, so that windows map, lay out and
    /// draw.
    fn pump(time: Duration) {
        let end = Instant::now() + time;
        let context = glib::MainContext::default();
        while Instant::now() < end {
            while context.iteration(false) {}
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// How long a frame needs before it is drawn: a dialog slides in, and a
    /// picture of it halfway is of no use.
    fn settle(frame: &Frame) -> Duration {
        let dialog = frame.overlay.as_ref().is_some_and(|overlay| {
            matches!(
                overlay.kind,
                ui::OverlayKind::Confirmation | ui::OverlayKind::Result
            )
        });
        Duration::from_millis(if dialog { 1200 } else { 400 })
    }

    fn set_dark(dark: bool) {
        adw::StyleManager::default().set_color_scheme(if dark {
            adw::ColorScheme::ForceDark
        } else {
            adw::ColorScheme::ForceLight
        });
    }

    fn picture_folder() -> Option<PathBuf> {
        if std::env::var_os("WPI_GTK_NO_SCREENSHOTS").is_some() {
            return None;
        }
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/agent-wpi-gtk/screenshots");
        std::fs::create_dir_all(&folder).expect("the picture folder is made");
        Some(folder)
    }

    /// A window of this size that sends what the user does into `done`.
    fn window(width: i32, height: i32, dark: bool) -> (Rc<Ui>, Done) {
        set_dark(dark);
        let done: Done = Rc::default();
        let sink = done.clone();
        let ui = Ui::new(
            &application(),
            Rc::new(move |action, value| sink.borrow_mut().push((action, value))),
        );
        ui.window().set_default_size(width, height);
        ui.window().present();
        pump(Duration::from_millis(150));
        (ui, done)
    }

    fn close(ui: &Ui) {
        ui.window().destroy();
        pump(Duration::from_millis(30));
    }

    /// Writes a picture of the window, with what lies over it.
    fn shoot(ui: &Ui, name: &str) {
        let Some(folder) = picture_folder() else {
            return;
        };
        let window = ui.window();
        let widget: &gtk::Widget = window.upcast_ref();
        let paintable = gtk::WidgetPaintable::new(Some(widget));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(
            &snapshot,
            f64::from(widget.width()),
            f64::from(widget.height()),
        );
        let node = snapshot.to_node().unwrap_or_else(|| {
            panic!(
                "{name}: nothing was drawn, the window is {}x{}",
                widget.width(),
                widget.height()
            )
        });
        let renderer = window
            .native()
            .and_then(|native| native.renderer())
            .expect("a realized window has a renderer");
        let texture = renderer.render_texture(node, None);
        texture
            .save_to_png(folder.join(format!("{name}.png")))
            .expect("the picture is saved");
    }

    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        fn walk(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
            out.push(widget.clone());
            let mut child = widget.first_child();
            while let Some(current) = child {
                walk(&current, out);
                child = current.next_sibling();
            }
        }
        let mut out = Vec::new();
        walk(root, &mut out);
        out
    }

    fn scene(name: &str) -> Frame {
        ui::frame(&scenes::named(name).unwrap_or_else(|| panic!("no scene {name:?}")))
    }

    // ------------------------------------------------------------------
    // What a frame says
    // ------------------------------------------------------------------

    fn words_of(items: &[ui::Item], out: &mut Vec<String>) {
        use ui::{Block, Item};
        let buttons = |buttons: &[ui::Button], out: &mut Vec<String>| {
            out.extend(buttons.iter().map(|button| button.label.clone()));
        };
        for item in items {
            match item {
                Item::Text(text) => out.push(text.text.clone()),
                Item::Note(note) => out.extend([note.label.clone(), note.text.clone()]),
                Item::Doc(doc) => {
                    for block in &doc.blocks {
                        if let Block::Heading { text } | Block::Subheading { text } = block {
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
                Item::Choice(choice) => out.extend(choice.label.clone()),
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
                Item::Details(_) => {}
            }
        }
    }

    /// The words of a frame that have to be on the screen of a wide window.
    fn words(frame: &Frame) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(overlay) = &frame.overlay {
            out.extend(overlay.title.clone());
            words_of(&overlay.items, &mut out);
            out.extend(overlay.buttons.iter().map(|button| button.label.clone()));
            if overlay.kind == ui::OverlayKind::Disclaimer {
                return out;
            }
        }
        out.push(frame.phone_line.text.clone());
        out.extend(frame.badges.iter().map(|badge| badge.text.clone()));
        for group in &frame.navigation {
            out.extend(group.title.clone());
            out.extend(group.items.iter().map(|item| item.title.clone()));
        }
        words_of(&frame.status, &mut out);
        for card in &frame.page.cards {
            out.extend(card.title.clone());
            words_of(&card.items, &mut out);
        }
        out.retain(|word| !word.is_empty());
        out
    }

    fn normal(text: &str) -> String {
        text.trim().trim_end_matches(':').trim().to_owned()
    }

    /// Every text that a label of the window shows.
    fn shown_texts(ui: &Ui) -> Vec<String> {
        descendants(ui.window().upcast_ref())
            .iter()
            .filter_map(|widget| widget.downcast_ref::<gtk::Label>())
            .filter(|label| label.is_visible())
            .map(|label| normal(&label.text()))
            .collect()
    }

    fn missing_words(ui: &Ui, frame: &Frame) -> Vec<String> {
        let shown = shown_texts(ui);
        words(frame)
            .into_iter()
            .map(|word| normal(&word))
            .filter(|word| !shown.iter().any(|text| text == word))
            .collect()
    }

    /// The width that the content of the window needs at least.
    fn least_width(ui: &Ui) -> i32 {
        let content = ui.window().content().expect("the window has content");
        content.measure(gtk::Orientation::Horizontal, -1).0
    }

    /// Prints the narrowest widgets that need more than `width`, to find out
    /// what keeps a window from being narrow.
    fn explain_width(ui: &Ui, width: i32) {
        for widget in descendants(ui.window().upcast_ref()) {
            let needs = widget.measure(gtk::Orientation::Horizontal, -1).0;
            if needs <= width {
                continue;
            }
            let mut child = widget.first_child();
            let mut deeper = false;
            while let Some(current) = child {
                deeper |= current.measure(gtk::Orientation::Horizontal, -1).0 > width;
                child = current.next_sibling();
            }
            if !deeper {
                let text = widget
                    .downcast_ref::<gtk::Label>()
                    .map(|label| label.text().to_string())
                    .unwrap_or_default();
                let mut chain = Vec::new();
                let mut up = widget.parent();
                while let Some(parent) = up {
                    chain.push(parent.type_().name().to_owned());
                    up = parent.parent();
                    if chain.len() >= 6 {
                        break;
                    }
                }
                println!(
                    "  {} needs {needs} {:?} in {}",
                    widget.type_(),
                    text.chars().take(40).collect::<String>(),
                    chain.join(" < ")
                );
            }
        }
    }

    // ------------------------------------------------------------------
    // Tests
    // ------------------------------------------------------------------

    fn every_scene_is_drawn() {
        let mut all = scenes::all();
        assert!(all.len() > 50);
        // To look at a few scenes quickly: WPI_GTK_SCENES=home,flash
        if let Ok(only) = std::env::var("WPI_GTK_SCENES") {
            all.retain(|each| only.split(',').any(|name| name == each.name));
        }
        let mut too_wide = Vec::new();
        let mut missing = Vec::new();
        for each in all {
            let frame = ui::frame(&each.state);
            for (width, height, dark, tag) in [
                (1000, 720, false, "1000-light"),
                (400, 720, true, "400-dark"),
            ] {
                let (ui, done) = window(width, height, dark);
                ui.show(&frame);
                pump(settle(&frame));
                shoot(&ui, &format!("{}-{tag}", each.name));
                assert!(
                    done.borrow().is_empty(),
                    "{}: {:?}",
                    each.name,
                    done.borrow()
                );
                if width == 400 && least_width(&ui) > width {
                    too_wide.push(format!("{} needs {}", each.name, least_width(&ui)));
                    if std::env::var_os("WPI_GTK_WHY_WIDE").is_some_and(|name| name == each.name) {
                        explain_width(&ui, width);
                    }
                }
                if width == 1000 {
                    let words = missing_words(&ui, &frame);
                    if !words.is_empty() {
                        missing.push(format!("{}: {words:?}", each.name));
                    }
                }
                close(&ui);
            }
        }
        assert!(
            too_wide.is_empty(),
            "pages that do not fit a narrow window: {too_wide:#?}"
        );
        assert!(
            missing.is_empty(),
            "words that are not on the screen: {missing:#?}"
        );
    }

    fn the_long_pages_are_drawn_whole() {
        for name in [
            "home-phone",
            "home-advanced",
            "getting-started",
            "about",
            "help",
            "info-flash",
            "info-normal",
            "manual-mode-normal",
            "flash-ready",
            "dump-image",
            "backup-files",
            "unlock-spec-b",
            "root-enable-images",
            "download-results",
            "download-running",
            "download-repository",
            "assistant-check-missing",
            "assistant-confirm",
            "assistant-working",
            "assistant-done",
            "restore-assistant-check",
        ] {
            let frame = scene(name);
            for (width, height, dark, tag) in [
                (1000, 2200, true, "1000-dark-tall"),
                (400, 3200, false, "400-light-tall"),
            ] {
                let (ui, _) = window(width, height, dark);
                ui.show(&frame);
                pump(settle(&frame));
                shoot(&ui, &format!("{name}-{tag}"));
                close(&ui);
            }
        }
    }

    fn the_fixtures_are_drawn() {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../wpi-app/tests/fixtures");
        let mut count = 0;
        for entry in std::fs::read_dir(&folder).expect("the fixtures are there") {
            let path = entry.expect("an entry").path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a fixture can be read");
            let frame: Frame = serde_json::from_str(&text).expect("a fixture is a frame");
            let name = path
                .file_stem()
                .expect("a name")
                .to_string_lossy()
                .into_owned();
            for (width, height, dark, tag) in [
                (1000, 720, false, "1000-light"),
                (400, 720, true, "400-dark"),
            ] {
                let (ui, _) = window(width, height, dark);
                ui.show(&frame);
                pump(settle(&frame));
                shoot(&ui, &format!("fixture-{name}-{tag}"));
                close(&ui);
            }
            count += 1;
        }
        assert!(count >= 8, "{count} fixtures");
    }

    /// Applies `change` to every item of a frame, also inside lists and
    /// folded items.
    fn each_item(frame: &mut Frame, change: &mut dyn FnMut(&mut ui::Item)) {
        fn deep(items: &mut [ui::Item], change: &mut dyn FnMut(&mut ui::Item)) {
            for item in items {
                change(item);
                match item {
                    ui::Item::List(list) => {
                        for row in &mut list.rows {
                            deep(&mut row.items, change);
                        }
                    }
                    ui::Item::Details(details) => deep(&mut details.items, change),
                    _ => {}
                }
            }
        }
        deep(&mut frame.status, change);
        for card in &mut frame.page.cards {
            deep(&mut card.items, change);
        }
    }

    fn entry_row(ui: &Ui, title: &str) -> adw::EntryRow {
        descendants(ui.window().upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<adw::EntryRow>().ok())
            .find(|row| row.title() == title)
            .unwrap_or_else(|| panic!("no entry {title:?}"))
    }

    fn inside(window: &adw::ApplicationWindow, widget: &impl IsA<gtk::Widget>) -> bool {
        gtk::prelude::GtkWindowExt::focus(window)
            .is_some_and(|focus| focus == *widget.upcast_ref() || focus.is_ancestor(widget))
    }

    fn controls_stay_when_a_frame_changes() {
        let before = scene("download");
        let (ui, done) = window(1000, 900, false);
        ui.show(&before);
        pump(Duration::from_millis(300));
        let row = entry_row(&ui, "Product type");
        row.grab_focus();
        pump(Duration::from_millis(100));
        assert!(inside(ui.window(), &row), "the field has the focus");

        // The same page with other values, and a card that is new at the
        // top: nothing that is still there is made again.
        let mut after = before.clone();
        each_item(&mut after, &mut |item| {
            if let ui::Item::Field(field) = item
                && field.label.starts_with("Product code")
            {
                field.text = "059X159".to_owned();
            }
        });
        let mut extra = after.page.cards[0].clone();
        extra.id = "extra".to_owned();
        extra.title = Some("A new card".to_owned());
        extra.items.truncate(1);
        after.page.cards.insert(0, extra);
        ui.show(&after);
        pump(Duration::from_millis(300));
        assert_eq!(entry_row(&ui, "Product type"), row, "the entry was kept");
        assert!(inside(ui.window(), &row), "the focus stayed in the entry");
        assert_eq!(entry_row(&ui, "Product code").text(), "059X159");
        assert!(shown_texts(&ui).iter().any(|text| text == "A new card"));

        // And back: the card goes, the entry stays.
        ui.show(&before);
        pump(Duration::from_millis(300));
        assert_eq!(entry_row(&ui, "Product type"), row);
        assert!(inside(ui.window(), &row));
        assert!(!shown_texts(&ui).iter().any(|text| text == "A new card"));
        assert!(
            done.borrow().is_empty(),
            "following a frame sends nothing: {:?}",
            done.borrow()
        );
        close(&ui);
    }

    // ------------------------------------------------------------------
    // A session behind the window
    // ------------------------------------------------------------------

    fn demo_shell() -> Rc<wpi_gtk::Shell> {
        set_dark(false);
        let shell = wpi_gtk::Shell::start(&application(), wpi_app::Options::demo(false));
        shell.keep_effects();
        shell.ui().window().set_default_size(1000, 900);
        shell.ui().window().present();
        pump(Duration::from_millis(300));
        // The disclaimer comes first, as at every start of a demo.
        let frame = shell.frame().expect("a frame is shown");
        let overlay = frame.overlay.expect("the disclaimer");
        assert_eq!(overlay.kind, ui::OverlayKind::Disclaimer);
        shell.act(overlay.buttons[0].action.clone(), None);
        pump(Duration::from_millis(200));
        shell
    }

    fn go_to(shell: &Rc<wpi_gtk::Shell>, page: &str) {
        let frame = shell.frame().expect("a frame");
        let entry = frame
            .navigation
            .iter()
            .flat_map(|group| &group.items)
            .find(|item| item.id == page)
            .unwrap_or_else(|| panic!("no page {page:?}"))
            .clone();
        shell.act(entry.action, None);
        pump(Duration::from_millis(200));
        assert_eq!(shell.frame().expect("a frame").page.id, page);
    }

    fn finish(shell: Rc<wpi_gtk::Shell>) {
        shell.ui().window().destroy();
        pump(Duration::from_millis(50));
    }

    /// In the unpacked archive the icon lies next to the program. Without it
    /// the program names no icon, because GTK draws a name that it doesn't
    /// know as a broken picture.
    fn the_icon_is_only_named_when_it_can_be_drawn() {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("icon-next-to-the-program");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("the folder of the test");
        let program = folder.join("wpi-gtk");
        // A theme that searches nowhere, so that an installed icon doesn't count.
        let theme = gtk::IconTheme::new();
        theme.set_search_path(&[]);
        assert_eq!(wpi_gtk::icon_name(&theme, Some(&program)), None);
        assert_eq!(wpi_gtk::icon_name(&theme, None), None);

        let icon = folder.join(format!("{}.svg", wpi_gtk::APP_ID));
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/logo.svg"),
            &icon,
        )
        .expect("the logo of the repository");
        assert_eq!(
            wpi_gtk::icon_name(&theme, Some(&program)),
            Some(wpi_gtk::APP_ID)
        );
        let found = theme.lookup_icon(
            wpi_gtk::APP_ID,
            &[],
            48,
            1,
            gtk::TextDirection::None,
            gtk::IconLookupFlags::empty(),
        );
        assert_eq!(found.file().and_then(|file| file.path()), Some(icon));
    }

    fn the_demo_types_into_a_field() {
        let shell = demo_shell();
        go_to(&shell, "download");
        let ui = shell.ui().clone();
        let row = entry_row(&ui, "Product type");
        row.grab_focus();
        pump(Duration::from_millis(100));
        // What the phone told is in the field: start from nothing.
        row.set_text("");
        pump(Duration::from_millis(100));

        // Typing, as the user does it: characters at the cursor.
        for character in ["R", "M", "-", "9", "7", "6"] {
            let mut position = row.position();
            row.insert_text(character, &mut position);
            row.set_position(position);
            pump(Duration::from_millis(20));
        }
        assert_eq!(row.text(), "RM-976");
        assert_eq!(row.position(), 6);
        // The session holds what was typed.
        let held = shell.frame().expect("a frame");
        let mut held_text = None;
        let mut frame = held;
        each_item(&mut frame, &mut |item| {
            if let ui::Item::Field(field) = item
                && field.label.starts_with("Product type")
            {
                held_text = Some(field.text.clone());
            }
        });
        assert_eq!(held_text.as_deref(), Some("RM-976"));

        // A letter in the middle: the cursor stays behind it.
        row.set_position(2);
        let mut position = 2;
        row.insert_text("X", &mut position);
        row.set_position(position);
        pump(Duration::from_millis(300));
        assert_eq!(row.text(), "RMX-976");
        assert_eq!(row.position(), 3);
        assert!(inside(ui.window(), &row), "the focus stayed in the field");
        shoot(&ui, "demo-typing-1000");
        finish(shell);
    }

    /// The buttons of the page, with the id of the card they are in, and every
    /// box to tick.
    fn controls_of(frame: &Frame) -> (Vec<ui::Button>, Vec<ui::Check>) {
        let mut buttons = Vec::new();
        let mut checks = Vec::new();
        each_item(&mut frame.clone(), &mut |item| match item {
            ui::Item::Buttons(row) => buttons.extend(row.buttons.iter().cloned()),
            ui::Item::Checklist(list) => {
                for entry in &list.entries {
                    buttons.extend(entry.buttons.iter().cloned());
                }
            }
            ui::Item::Check(check) => checks.push(check.clone()),
            _ => {}
        });
        (buttons, checks)
    }

    /// The label of the step the assistant is at.
    fn current_step(frame: &Frame) -> Option<String> {
        let mut found = None;
        each_item(&mut frame.clone(), &mut |item| {
            if let ui::Item::Steps(steps) = item
                && let Some(step) = steps.steps.iter().find(|step| step.current)
            {
                found = Some(step.label.clone());
            }
        });
        found
    }

    /// The buttons with this label in the window, in order of appearance.
    fn buttons_with(ui: &wpi_gtk::Ui, label: &str) -> Vec<gtk::Button> {
        descendants(ui.window().upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .filter(|button| button.is_mapped())
            .filter(|button| {
                button
                    .child()
                    .and_downcast::<gtk::Label>()
                    .is_some_and(|inner| inner.text() == label)
            })
            .collect()
    }

    /// Whether each button with this label in the window can be pressed, in
    /// order of appearance.
    fn buttons_are_sensitive(ui: &wpi_gtk::Ui, label: &str) -> Vec<bool> {
        buttons_with(ui, label)
            .iter()
            .map(|button| button.is_sensitive())
            .collect()
    }

    fn the_demo_goes_through_the_unlock_assistant() {
        let shell = demo_shell();
        pump(Duration::from_millis(500));
        go_to(&shell, "unlock_assistant");
        let ui = shell.ui().clone();
        let mut visited: Vec<String> = Vec::new();
        for turn in 0..60 {
            pump(Duration::from_millis(300));
            let frame = shell.frame().expect("a frame");
            let missing = missing_words(&ui, &frame);
            assert!(
                missing.is_empty(),
                "turn {turn}: not on the screen: {missing:?}"
            );
            if let Some(step) = current_step(&frame)
                && visited.last() != Some(&step)
            {
                shoot(&ui, &format!("demo-unlock-{}", visited.len()));
                visited.push(step);
            }
            let (buttons, checks) = controls_of(&frame);
            // What is enabled in the frame is enabled in the window.
            for button in &buttons {
                let mut wanted: Vec<bool> = buttons
                    .iter()
                    .filter(|other| other.label == button.label)
                    .map(|other| other.enabled)
                    .collect();
                let mut shown = buttons_are_sensitive(&ui, &button.label);
                wanted.sort_unstable();
                shown.sort_unstable();
                assert_eq!(shown, wanted, "turn {turn}: {}", button.label);
            }
            if let Some(overlay) = &frame.overlay {
                if overlay.kind == ui::OverlayKind::Operation {
                    // It runs; wait for its end.
                    continue;
                }
                let answer = overlay.buttons.first().expect("an answer").clone();
                shell.act(answer.action, None);
                continue;
            }
            if let Some(check) = checks.iter().find(|check| check.enabled && !check.checked) {
                shell.act(check.action.clone(), Some(Value::Flag(true)));
                continue;
            }
            let pick = buttons
                .iter()
                .find(|button| button.enabled && button.role == ui::ButtonRole::Danger)
                .or_else(|| {
                    buttons
                        .iter()
                        .find(|button| button.enabled && button.role == ui::ButtonRole::Main)
                })
                .or_else(|| {
                    buttons
                        .iter()
                        .find(|button| button.enabled && !button.label.contains("again"))
                });
            match pick {
                Some(button) => shell.act(button.action.clone(), None),
                None => break,
            }
        }
        let names: Vec<&str> = visited.iter().map(String::as_str).collect();
        assert_eq!(names.first(), Some(&"1. Check"), "{names:?}");
        assert!(names.contains(&"2. Confirm"), "{names:?}");
        assert_eq!(names.last(), Some(&"4. Done"), "{names:?}");
        finish(shell);
    }

    // ------------------------------------------------------------------
    // The tour of a phone, the simulated one or a real one
    // ------------------------------------------------------------------

    /// How long the tour waits for the phone.
    #[derive(Clone, Copy)]
    struct Patience {
        /// For flash mode, and for what the phone is asked.
        short: Duration,
        /// For the start of Windows.
        boot: Duration,
    }

    const IN_NORMAL: &str = "The phone is in Normal (Windows Phone OS) mode.";
    const IN_FLASH: &str = "The phone is in Flash mode.";

    /// Advanced with the log, kept in memory, and the disclaimer accepted.
    fn tour_options(options: wpi_app::Options) -> wpi_app::Options {
        let preferences = PreferencesFile::in_memory();
        preferences
            .save(Preferences {
                mode: UiMode::Advanced,
                show_log: true,
            })
            .expect("the memory takes the preferences");
        wpi_app::Options {
            preferences,
            disclaimer_accepted: true,
            ..options
        }
    }

    fn items_of<'a>(frame: &'a Frame, card: &str) -> &'a [ui::Item] {
        frame
            .page
            .cards
            .iter()
            .find(|each| each.id == card)
            .map_or(&[], |card| card.items.as_slice())
    }

    /// The button with this id on a card of the page.
    fn button_on(frame: &Frame, card: &str, id: &str) -> Option<ui::Button> {
        items_of(frame, card)
            .iter()
            .flat_map(|item| match item {
                ui::Item::Buttons(row) => row.buttons.as_slice(),
                ui::Item::File(file) => file.buttons.as_slice(),
                _ => &[],
            })
            .find(|button| button.id == id)
            .cloned()
    }

    /// What the Manual mode page says about the phone, while there is one.
    fn mode_text(frame: &Frame) -> Option<&str> {
        items_of(frame, "manual-mode")
            .iter()
            .find_map(|item| match item {
                ui::Item::Text(text) if text.id == "mode" => Some(text.text.as_str()),
                _ => None,
            })
    }

    /// Clicks the widget of a button of the frame that is on the screen.
    fn click(shell: &Rc<wpi_gtk::Shell>, button: &ui::Button) {
        let found = buttons_with(shell.ui(), &button.label);
        assert_eq!(found.len(), 1, "buttons {:?} in the window", button.label);
        assert!(
            found[0].is_sensitive(),
            "{:?} cannot be pressed: {:?}",
            button.label,
            button.why_disabled
        );
        found[0].emit_clicked();
    }

    /// Presses the button with this id on a card of the page.
    fn press(shell: &Rc<wpi_gtk::Shell>, card: &str, id: &str) {
        let frame = shell.frame().expect("a frame");
        let button = button_on(&frame, card, id)
            .unwrap_or_else(|| panic!("no button {id:?} on the card {card:?}"));
        click(shell, &button);
    }

    /// Presses the answer with this id in what lies over the page, if it is
    /// there. Never by its place: the first answer of a question is the one
    /// that changes the phone.
    fn answer(shell: &Rc<wpi_gtk::Shell>, id: &str) {
        pump(settle(&shell.frame().expect("a frame")));
        let overlay = shell.frame().expect("a frame").overlay;
        let button = overlay
            .iter()
            .flat_map(|overlay| &overlay.buttons)
            .find(|button| button.id == id && button.enabled);
        if let Some(button) = button {
            click(shell, button);
            pump(Duration::from_millis(200));
        }
    }

    /// Cancels what the program asks the user for, and tells what it was. The
    /// tour never needs a confirmation or a restart by hand.
    fn refuse(shell: &Rc<wpi_gtk::Shell>) -> Option<String> {
        let frame = shell.frame().expect("a frame");
        let asked = match (&frame.attention, &frame.overlay) {
            (Some(attention), _) => format!("{}. {}", attention.title, attention.text),
            (None, Some(overlay))
                if ["confirm", "confirm-flash"].contains(&overlay.id.as_str()) =>
            {
                format!("{:?}", overlay.title)
            }
            _ => return None,
        };
        answer(shell, "cancel");
        Some(asked)
    }

    /// Lets the main loop work until the frame is as asked, and returns it. A
    /// question to the user or a failed operation ends the wait at once.
    fn pump_until(
        shell: &Rc<wpi_gtk::Shell>,
        limit: Duration,
        what: &str,
        done: impl Fn(&Frame) -> bool,
    ) -> Frame {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(asked) = refuse(shell) {
                panic!("the tour waited for {what:?} and was asked: {asked}");
            }
            let frame = shell.frame().expect("a frame");
            if let Some(overlay) = &frame.overlay {
                assert!(
                    overlay.tone != ui::Tone::Bad,
                    "the tour waited for {what:?} and got: {:?} {:?}",
                    overlay.title,
                    overlay.items
                );
            }
            if done(&frame) {
                return frame;
            }
            assert!(
                Instant::now() < deadline,
                "waited {limit:?} in vain for {what:?}: {:?}",
                frame.phone_line
            );
            pump(Duration::from_millis(50));
        }
    }

    /// Sends the phone to a mode with the button on `card` of the Manual mode
    /// page, unless the page says `wanted` already.
    fn switch_to(shell: &Rc<wpi_gtk::Shell>, limit: Duration, card: &str, wanted: &str) {
        go_to(shell, "manual_mode");
        let frame = pump_until(shell, limit, "the mode of the phone", |frame| {
            mode_text(frame).is_some()
        });
        if mode_text(&frame) != Some(wanted) {
            press(shell, card, "switch");
            pump_until(shell, limit, wanted, |frame| {
                mode_text(frame) == Some(wanted)
            });
        }
        let shown = shown_texts(shell.ui());
        assert!(shown.iter().any(|text| text == wanted), "{shown:?}");
    }

    /// The part of the tour that a phone in normal mode starts and that may
    /// leave it in another one. `file` gets the partition table.
    fn read_the_phone(shell: &Rc<wpi_gtk::Shell>, limit: Duration, file: &Path, report: &Report) {
        report.step("read the info");
        go_to(shell, "info");
        // Reading does not make the session busy and gives the same page
        // again. The log says that the phone answered once more.
        let answers = |frame: &Frame| {
            frame
                .log
                .lines
                .iter()
                .filter_map(|line| line.text.strip_prefix("Firmware: "))
                .filter(|version| !version.is_empty())
                .count()
        };
        let frame = pump_until(shell, limit, "the info of the phone", |frame| {
            button_on(frame, "actions", "read").is_some()
        });
        let before = answers(&frame);
        press(shell, "actions", "read");
        let frame = pump_until(shell, limit, "the info to be read again", |frame| {
            answers(frame) > before
        });
        let firmware = items_of(&frame, "section-general-info")
            .iter()
            .find_map(|item| match item {
                ui::Item::Rows(rows) => rows.rows.iter().find(|row| row.id == "firmware-version"),
                _ => None,
            })
            .expect("the page has the firmware version");
        // A value that the phone did not give is muted.
        assert_ne!(firmware.tone, ui::Tone::Muted, "{firmware:?}");
        let shown = shown_texts(shell.ui());
        assert!(shown.contains(&normal(&firmware.value)), "{shown:?}");

        report.step("switch to Flash mode");
        switch_to(shell, limit, "mode-flash", IN_FLASH);

        report.step("save the partition table");
        go_to(shell, "backup");
        press(shell, "partition-table", "choose");
        let effects = shell.take_effects();
        let [ui::Effect::PickFile { then, .. }] = effects.as_slice() else {
            panic!("a dialog is asked for: {effects:?}");
        };
        // One of an earlier run would say nothing about this one.
        let _ = std::fs::remove_file(file);
        let path = file.to_string_lossy().into_owned();
        shell.act(then.clone(), Some(Value::Path(path)));
        press(shell, "partition-table", "start");
        let frame = pump_until(shell, limit, "the partition table", |frame| {
            frame
                .overlay
                .as_ref()
                .is_some_and(|overlay| overlay.id == "result")
        });
        let result = frame.overlay.expect("the result");
        assert_eq!(result.tone, ui::Tone::Good, "{result:?}");
        answer(shell, "ok");
        assert_eq!(shell.frame().expect("a frame").overlay, None);
        let table = std::fs::read_to_string(file).expect("the partition table was written");
        assert!(table.contains("MainOS"), "{table}");
    }

    /// Lets the operation of a failed step end and takes its result away, so
    /// that the phone can be sent to another mode.
    fn clear_up(shell: &Rc<wpi_gtk::Shell>, limit: Duration) {
        let deadline = Instant::now() + limit;
        refuse(shell);
        while shell.is_busy() && Instant::now() < deadline {
            refuse(shell);
            pump(Duration::from_millis(50));
        }
        answer(shell, "ok");
        // shortcut: nothing tells when the phone was looked for again after an
        // operation, and until then the page shows the mode of before. Wait
        // for an event when the session gets one.
        pump(Duration::from_secs(5));
    }

    /// Writes the log of the program to a file, and gives it.
    fn save_log(shell: &Rc<wpi_gtk::Shell>, path: &Path) -> String {
        let frame = shell.frame().expect("a frame");
        let copy = frame.log.buttons.iter().find(|button| button.id == "copy");
        click(shell, copy.expect("the log can be copied"));
        let effects = shell.take_effects();
        let Some(ui::Effect::Copy { text }) = effects.last() else {
            panic!("the log is copied: {effects:?}");
        };
        std::fs::write(path, text).expect("the log is written");
        println!("Log: {}", path.display());
        text.clone()
    }

    /// Reads a phone in normal and in flash mode and brings it back to normal
    /// mode. Writes nothing to it. Without a phone on USB it is the simulated
    /// one.
    fn tour(phone: Option<&PluggedIn>, patience: Patience) {
        let results = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("phone-tests");
        let mut report = Report::start(&results, "gtk", phone.is_none());
        // A run with the demo leaves the files of a real phone alone.
        let (mut name, mut folder) = ("gtk-demo", results.clone());
        let mut options = wpi_app::Options::demo(false);
        if let Some(phone) = phone {
            report = report.on(phone);
            (name, folder) = ("gtk", phone.folder(&results));
            options = wpi_app::Options::system();
            options.socket = Some(phone.socket.clone());
        }
        std::fs::create_dir_all(&folder).expect("the folder of the tour is made");
        let table = folder.join(format!("{name}-gpt.xml"));
        let log = folder.join(format!("{name}.log"));
        report.step("find the phone");
        set_dark(false);
        let shell = wpi_gtk::Shell::start(&application(), tour_options(options));
        shell.keep_effects();
        shell.ui().window().set_default_size(1000, 900);
        shell.ui().window().present();

        let catch = |step: &dyn Fn()| std::panic::catch_unwind(AssertUnwindSafe(step));
        let back = || switch_to(&shell, patience.boot, "mode-normal", IN_NORMAL);
        let mut result = catch(&|| {
            let frame = pump_until(&shell, patience.short, "the phone", |frame| {
                frame.phone_line.detail.is_some()
            });
            report.learn(&frame.phone_line.detail.expect("what the phone is"));
            report.step("go to Normal mode");
            back();
        });
        if result.is_ok() {
            result = catch(&|| read_the_phone(&shell, patience.short, &table, &report));
            // Also after a failed step: the phone goes back to Windows.
            let failed = result.is_err();
            let returned = catch(&|| {
                if failed {
                    report.failed();
                    clear_up(&shell, patience.boot);
                }
                report.step("back to Normal mode");
                back();
                report.step("save the log");
            });
            result = result.and(returned);
        }
        let saved = catch(&|| report.learn(&save_log(&shell, &log)));
        finish(shell);
        if let Err(panic) = result.and(saved) {
            std::panic::resume_unwind(panic);
        }
        report.passed();
    }

    fn the_tour_goes_through_the_demo_phone() {
        let patience = Patience {
            short: Duration::from_secs(30),
            boot: Duration::from_secs(30),
        };
        tour(None, patience);
    }

    /// Only with `--ignored`: this opens the phones on USB.
    fn the_tour_goes_through_the_real_phone() {
        let patience = Patience {
            short: Duration::from_secs(120),
            // A phone may take 600 s to start Windows.
            boot: Duration::from_secs(660),
        };
        each_phone(|phone| tour(Some(phone), patience));
    }

    fn the_page_stays_where_it_was_scrolled() {
        let before = scene("getting-started");
        let (ui, done) = window(1000, 400, false);
        ui.show(&before);
        pump(Duration::from_millis(300));
        let adjustment = ui.page_scroller().vadjustment();
        assert!(
            adjustment.upper() > adjustment.page_size() + 200.0,
            "the page is long enough"
        );
        adjustment.set_value(180.0);
        pump(Duration::from_millis(100));

        // A new frame of the same page: a word changes, nothing else.
        let mut after = before.clone();
        each_item(&mut after, &mut |item| {
            if let ui::Item::Text(text) = item {
                text.text.push_str(" Again.");
            }
        });
        ui.show(&after);
        pump(Duration::from_millis(300));
        assert!(
            (adjustment.value() - 180.0).abs() < 1.0,
            "scrolled to {}",
            adjustment.value()
        );

        // Another page starts at the top.
        let other = scene("flash");
        ui.show(&other);
        pump(Duration::from_millis(300));
        assert!(
            adjustment.value() < 1.0,
            "scrolled to {}",
            adjustment.value()
        );
        assert!(done.borrow().is_empty());
        close(&ui);
    }

    fn the_header_and_the_sidebar_send_their_actions() {
        let frame = scene("home");
        let (ui, done) = window(1000, 700, false);
        ui.show(&frame);
        pump(Duration::from_millis(300));
        assert!(done.borrow().is_empty(), "showing a frame sends nothing");

        let advanced = frame
            .mode
            .options
            .iter()
            .position(|o| o.label == "Advanced")
            .expect("an Advanced option");
        let button = descendants(ui.window().upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::ToggleButton>().ok())
            .find(|button| button.label().is_some_and(|text| text == "Advanced"))
            .expect("the switch");
        button.set_active(true);
        pump(Duration::from_millis(100));
        {
            let sent = done.borrow();
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert_eq!(
                sent[0].0, frame.mode.action,
                "the action comes back as it was"
            );
            assert_eq!(sent[0].1, Some(Value::Index(advanced)));
        }
        done.borrow_mut().clear();

        // Clicking a page of the sidebar sends the action of that page.
        let wanted = frame
            .navigation
            .iter()
            .flat_map(|group| &group.items)
            .find(|item| !item.selected)
            .expect("another page")
            .clone();
        let row = descendants(ui.window().upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::ListBoxRow>().ok())
            .find(|row| {
                descendants(row.upcast_ref())
                    .iter()
                    .filter_map(|widget| widget.downcast_ref::<gtk::Label>())
                    .any(|label| label.text() == wanted.title)
            })
            .expect("a row of the sidebar");
        row.activate();
        row.parent()
            .and_downcast::<gtk::ListBox>()
            .expect("the list")
            .select_row(Some(&row));
        pump(Duration::from_millis(100));
        {
            let sent = done.borrow();
            assert!(
                sent.iter()
                    .any(|(action, value)| *action == wanted.action && value.is_none()),
                "{sent:?}"
            );
        }
        close(&ui);
    }

    fn the_log_only_grows() {
        let mut frame = scene("flash-ready");
        frame.log.shown = true;
        let (ui, _done) = window(1000, 700, false);
        ui.show(&frame);
        pump(Duration::from_millis(300));
        let before = ui.log_text();

        let mut more = frame.clone();
        more.log.lines.push(ui::LogLine {
            time: "00:09".to_owned(),
            severity: ui::Severity::Info,
            text: "One more line.".to_owned(),
        });
        ui.show(&more);
        pump(Duration::from_millis(200));
        let after = ui.log_text();
        assert!(after.starts_with(&before), "the old lines stay");
        assert!(after.contains("One more line."));
        assert_eq!(after.matches("One more line.").count(), 1);
        close(&ui);
    }

    fn a_dialog_follows_its_overlay() {
        let frame = scene("unlock-confirm");
        let overlay = frame.overlay.clone().expect("a question");
        assert_eq!(overlay.kind, ui::OverlayKind::Confirmation);
        let (ui, done) = window(1000, 800, false);
        ui.show(&frame);
        pump(Duration::from_millis(600));
        let dialog = ui.open_dialog().expect("the dialog is open");
        assert_eq!(dialog.can_close(), overlay.close.is_some());
        assert!(done.borrow().is_empty());

        // The question goes away when the frame no longer has it, and that
        // is not an answer.
        let mut without = frame.clone();
        without.overlay = None;
        ui.show(&without);
        pump(Duration::from_millis(600));
        assert!(ui.open_dialog().is_none(), "the dialog closed");
        assert!(
            done.borrow().is_empty(),
            "closing it by the frame sends nothing: {:?}",
            done.borrow()
        );
        close(&ui);
    }
}
