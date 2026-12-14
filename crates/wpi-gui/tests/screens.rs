//! A smoke test of the drawer: the frames of the scenes of `wpi-app` are
//! drawn without a window, wide and narrow, light and dark, and checked for
//! panics and for words that are missing on the screen. A few controls are
//! used, to see that what the user does comes back as the action of the
//! frame. The pictures land as PNG files under
//! `target/agent-wpi-gui/screenshots/` when a graphics adapter can be
//! found, to be looked at.
//!
//! What each page shows in each state is tested in `wpi-app`, on the frame,
//! without a toolkit.

use std::path::PathBuf;
use std::sync::Mutex;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use wpi_app::demo::scenes;
use wpi_app::model::{AppState, Command, Screen};
use wpi_app::ui::{self, Action, Block, Button, Frame, Item, OverlayKind, Value};
use wpi_gui::view::{self, Done};

/// A state, drawn as a session would show it, and what the user did.
struct Shown {
    state: AppState,
    done: Vec<Done>,
}

fn window(state: AppState, size: [f32; 2], theme: egui::Theme) -> Harness<'static, Shown> {
    Harness::builder()
        .with_size(size)
        .with_theme(theme)
        .build_ui_state(
            |ui, shown: &mut Shown| {
                let frame = ui::frame(&shown.state);
                for done in view::show(ui, &frame) {
                    // What a session does with it, without a phone thread.
                    if let Ok(Some(command)) = done.action.to_command(done.value.as_ref()) {
                        shown.state.command(command);
                    }
                    shown.done.push(done);
                }
            },
            Shown {
                state,
                done: Vec::new(),
            },
        )
}

fn scene(name: &str) -> AppState {
    scenes::named(name).unwrap_or_else(|| panic!("no scene {name:?}"))
}

fn screenshots() -> PathBuf {
    let folder =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/agent-wpi-gui/screenshots");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// The graphics driver of the test machine crashed when several tests
/// rendered at the same time, so they take turns.
static RENDERING: Mutex<()> = Mutex::new(());

/// Draws a state a few frames long, and saves a picture of it when the
/// machine can render one.
fn draw(name: &str, state: AppState, size: [f32; 2], theme: egui::Theme) {
    let _turn = RENDERING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut harness = window(state, size, theme);
    // Spinners ask for frames all the time, so a fixed number is run.
    harness.run_steps(4);
    assert!(
        harness.state().done.is_empty(),
        "{name}: something happened without the user: {:?}",
        harness.state().done
    );
    if std::env::var_os("WPI_GUI_NO_SCREENSHOTS").is_none() {
        match harness.render() {
            Ok(image) => image
                .save(screenshots().join(format!("{name}.png")))
                .unwrap(),
            Err(error) => eprintln!("{name}: no picture, the screen cannot be rendered: {error}"),
        }
    }
}

const WIDE: [f32; 2] = [1000.0, 720.0];
const NARROW: [f32; 2] = [460.0, 640.0];
/// For the long pages, so that their buttons at the bottom are in the picture.
const TALL: [f32; 2] = [1000.0, 1800.0];
/// The same for a narrow window, where the pages are longer still.
const NARROW_TALL: [f32; 2] = [460.0, 2400.0];

#[test]
fn every_scene_is_drawn_wide_and_narrow() {
    let all = scenes::all();
    assert!(all.len() > 50, "the scenes of wpi-app are drawn");
    for each in all {
        draw(each.name, each.state.clone(), WIDE, egui::Theme::Light);
        draw(
            &format!("{}-narrow", each.name),
            each.state,
            NARROW,
            egui::Theme::Dark,
        );
    }
}

#[test]
fn the_long_pages_are_drawn_whole() {
    for name in [
        "home-phone",
        "home-advanced",
        "getting-started",
        "info-flash",
        "manual-mode-normal",
        "flash-ready",
        "dump-image",
        "backup-files",
        "unlock-spec-b",
        "root-enable-images",
        "download-results",
        "download-running",
        "download-repository",
        "assistant-check",
        "assistant-confirm",
        "assistant-working",
        "assistant-done",
    ] {
        draw(
            &format!("{name}-tall"),
            scene(name),
            TALL,
            egui::Theme::Dark,
        );
        draw(
            &format!("{name}-narrow-tall"),
            scene(name),
            NARROW_TALL,
            egui::Theme::Light,
        );
    }
}

/// The words of items that have to be on the screen. What is folded away
/// and the running text of documents are left out.
fn words_of(items: &[Item], out: &mut Vec<String>) {
    let buttons = |buttons: &[Button], out: &mut Vec<String>| {
        out.extend(buttons.iter().map(|button| button.label.clone()));
    };
    for item in items {
        match item {
            Item::Text(text) => out.push(text.text.clone()),
            Item::Note(note) => out.extend([note.label.clone(), note.text.clone()]),
            Item::Doc(doc) => {
                for block in &doc.blocks {
                    if let Block::Heading { text }
                    | Block::Subheading { text }
                    | Block::Code { text } = block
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
                out.extend(choice.options.iter().map(|option| option.label.clone()));
            }
            Item::File(file) => {
                out.extend(file.label.clone());
                out.extend(file.path.clone());
                buttons(&file.buttons, out);
                out.extend(file.clear.iter().map(|clear| clear.label.clone()));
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
                    out.extend(entry.progress_text.clone());
                    buttons(&entry.buttons, out);
                }
            }
            Item::Steps(steps) => out.extend(steps.steps.iter().map(|step| step.label.clone())),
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

/// The words of a frame that have to be on the screen of a wide window.
fn words(frame: &Frame) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(overlay) = &frame.overlay {
        out.extend(overlay.title.clone());
        words_of(&overlay.items, &mut out);
        out.extend(overlay.buttons.iter().map(|button| button.label.clone()));
        if overlay.kind == OverlayKind::Disclaimer {
            // It takes the whole window.
            return out;
        }
    }
    out.push(frame.title.clone());
    out.push(frame.phone_line.text.clone());
    out.extend(frame.badges.iter().map(|badge| badge.text.clone()));
    out.extend(frame.mode.options.iter().map(|option| option.label.clone()));
    out.push(frame.log.toggle.label.clone());
    for group in &frame.navigation {
        out.extend(group.title.clone());
        out.extend(group.items.iter().map(|item| item.title.clone()));
    }
    words_of(&frame.status, &mut out);
    for card in &frame.page.cards {
        out.extend(card.title.clone());
        words_of(&card.items, &mut out);
    }
    if frame.log.shown {
        out.push(frame.log.title.clone());
        out.extend(frame.log.buttons.iter().map(|button| button.label.clone()));
    }
    out.retain(|word| !word.is_empty());
    out
}

#[test]
fn what_a_frame_says_is_on_the_screen() {
    for each in scenes::all() {
        let frame = ui::frame(&each.state);
        let mut harness = window(each.state, TALL, egui::Theme::Light);
        harness.run_steps(3);
        let missing: Vec<String> = words(&frame)
            .into_iter()
            .filter(|word| harness.query_all_by_label(word).next().is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "{}: not on the screen: {missing:#?}",
            each.name
        );
    }
}

#[test]
fn the_disclaimer_is_answered_with_the_keyboard() {
    let mut harness = window(scene("disclaimer"), WIDE, egui::Theme::Light);
    harness.run_steps(2);
    // The focus starts on "Continue".
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert_eq!(
        harness.state().done,
        [Done {
            action: Action::command(Command::AcceptDisclaimer),
            value: None
        }]
    );
    assert!(harness.state().state.disclaimer_accepted);
    assert!(harness.query_by_label("Continue").is_none());

    // Tall enough for the buttons under the text: a click needs them on the
    // screen.
    let mut harness = window(scene("disclaimer"), NARROW_TALL, egui::Theme::Dark);
    harness.run_steps(2);
    harness.get_by_label("Exit").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().done,
        [Done {
            action: Action::Quit,
            value: None
        }]
    );
}

#[test]
fn the_navigation_goes_to_another_page_wide_and_narrow() {
    let state = scene("home-advanced");
    let frame = ui::frame(&state);
    let flash = frame
        .navigation
        .iter()
        .flat_map(|group| &group.items)
        .find(|item| item.id == "flash")
        .expect("Advanced lists the Flash page")
        .clone();

    let mut wide = window(state.clone(), WIDE, egui::Theme::Light);
    wide.run_steps(2);
    // The list on the left comes first; a page may have a button with the
    // same words.
    wide.get_all_by_role_and_label(egui::accesskit::Role::Button, &flash.title)
        .next()
        .expect("the entry is drawn")
        .click();
    wide.run_steps(2);
    assert_eq!(wide.state().state.screen, Screen::Flash);
    assert_eq!(
        wide.state().done,
        [Done {
            action: flash.action.clone(),
            value: None
        }]
    );

    // A narrow window has the pages in a list that opens at the top. The
    // list scrolls, so an entry near its top is taken: a click needs it on
    // the screen.
    let near = frame
        .navigation
        .iter()
        .flat_map(|group| &group.items)
        .find(|item| !item.selected)
        .expect("there is another page")
        .clone();
    let mut narrow = window(state, NARROW, egui::Theme::Light);
    narrow.run_steps(2);
    assert!(
        narrow
            .query_all_by_role_and_label(egui::accesskit::Role::Button, &near.title)
            .next()
            .is_none(),
        "the list is closed"
    );
    narrow.get_by_label("Page:").click();
    narrow.run_steps(2);
    narrow
        .get_by_role_and_label(egui::accesskit::Role::Button, &near.title)
        .click();
    narrow.run_steps(2);
    assert_eq!(
        narrow.state().done,
        [Done {
            action: near.action.clone(),
            value: None
        }]
    );
    assert_eq!(ui::frame(&narrow.state().state).page.id, near.id);
}

#[test]
fn the_switch_of_the_header_sends_the_index_of_the_option() {
    for size in [WIDE, NARROW] {
        let state = scene("home-phone");
        let frame = ui::frame(&state);
        assert_eq!(frame.mode.selected, Some(0));
        let mut harness = window(state, size, egui::Theme::Light);
        harness.run_steps(2);
        harness.get_by_label(&frame.mode.options[1].label).click();
        harness.run_steps(2);
        // Advanced shows the log, so its button hides it now.
        let toggle = ui::frame(&harness.state().state).log.toggle;
        harness.get_by_label(&toggle.label).click();
        harness.run_steps(2);
        let done = &harness.state().done;
        assert_eq!(done.last().map(|done| &done.action), Some(&toggle.action));
        assert_eq!(
            done[0],
            Done {
                action: frame.mode.action.clone(),
                value: Some(Value::Index(1))
            },
            "{size:?}"
        );
        assert_eq!(done.len(), 2, "{done:?}");
        // The option that is chosen already sends nothing.
        harness.get_by_label(&frame.mode.options[1].label).click();
        harness.run_steps(2);
        assert_eq!(harness.state().done.len(), 2);
    }
}

fn page_items(frame: &Frame) -> Vec<&Item> {
    fn deep<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
        for item in items {
            out.push(item);
            if let Item::List(list) = item {
                list.rows.iter().for_each(|row| deep(&row.items, out));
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
fn typing_and_ticking_send_the_value_with_the_action_of_the_control() {
    let state = scene("download");
    let frame = ui::frame(&state);
    let items = page_items(&frame);
    let field = items
        .iter()
        .find_map(|item| match item {
            Item::Field(field) => Some(field.clone()),
            _ => None,
        })
        .expect("the page has a text field");
    let check = items
        .iter()
        .find_map(|item| match item {
            Item::Check(check) => Some(check.clone()),
            _ => None,
        })
        .expect("the page has a box to tick");

    let mut harness = window(state, WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness.get_by_label(&field.label).focus();
    harness.run_steps(2);
    harness.get_by_label(&field.label).type_text("RM-1085");
    harness.run_steps(2);
    assert_eq!(
        harness.state().done.last(),
        Some(&Done {
            action: field.action.clone(),
            value: Some(Value::Text(format!("{}RM-1085", field.text)))
        })
    );
    // The text went to the program and came back with the next frame, and
    // the field is still the one that is typed into.
    assert_eq!(
        harness.get_by_label(&field.label).value().as_deref(),
        Some(format!("{}RM-1085", field.text).as_str())
    );
    assert!(harness.get_by_label(&field.label).is_focused());
    harness.get_by_label(&field.label).type_text("_x");
    harness.run_steps(2);
    assert_eq!(
        harness.get_by_label(&field.label).value().as_deref(),
        Some(format!("{}RM-1085_x", field.text).as_str())
    );

    harness.get_by_label(&check.label).click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().done.last(),
        Some(&Done {
            action: check.action.clone(),
            value: Some(Value::Flag(!check.checked))
        })
    );
}

#[test]
fn a_question_is_answered_with_a_button_or_closed_with_escape() {
    let state = scene("flash-confirm");
    let overlay = ui::frame(&state).overlay.expect("the question is asked");
    assert_eq!(overlay.kind, OverlayKind::Confirmation);

    let mut cancelled = window(state.clone(), WIDE, egui::Theme::Light);
    cancelled.run_steps(2);
    cancelled.get_by_label("Cancel").click();
    cancelled.run_steps(2);
    assert_eq!(cancelled.state().done.len(), 1);
    assert_eq!(cancelled.state().done[0].action, overlay.buttons[1].action);
    assert_eq!(ui::frame(&cancelled.state().state).overlay, None);

    let mut closed = window(state.clone(), NARROW, egui::Theme::Dark);
    closed.run_steps(2);
    closed.key_press(egui::Key::Escape);
    closed.run_steps(2);
    assert_eq!(
        closed.state().done,
        [Done {
            action: overlay.close.clone().expect("the question can be closed"),
            value: None
        }]
    );

    // Enter does not answer a question: the keyboard does not start on the
    // button that writes to the phone.
    let mut waiting = window(state, WIDE, egui::Theme::Light);
    waiting.run_steps(2);
    waiting.key_press(egui::Key::Enter);
    waiting.run_steps(2);
    assert!(waiting.state().done.is_empty());
    // The page behind the question has a button with the same words; the
    // question is drawn after it.
    waiting
        .get_all_by_label(&overlay.buttons[0].label)
        .last()
        .expect("the answer is drawn")
        .click();
    waiting.run_steps(2);
    assert_eq!(waiting.state().done.len(), 1);
    assert_eq!(waiting.state().done[0].action, overlay.buttons[0].action);
}

#[test]
fn a_result_is_closed_with_the_keyboard() {
    for name in ["result", "result-failed"] {
        let state = scene(name);
        let overlay = ui::frame(&state).overlay.expect("the result is shown");
        assert_eq!(overlay.kind, OverlayKind::Result);
        let mut harness = window(state, WIDE, egui::Theme::Light);
        harness.run_steps(2);
        // The focus starts on "OK".
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        assert_eq!(
            harness.state().done,
            [Done {
                action: overlay.buttons[0].action.clone(),
                value: None
            }],
            "{name}"
        );
        assert_eq!(ui::frame(&harness.state().state).overlay, None);
    }
}

#[test]
fn the_running_operation_is_shown_above_the_page_with_its_button() {
    let state = scene("operation");
    let frame = ui::frame(&state);
    let overlay = frame.overlay.clone().expect("the operation is shown");
    assert_eq!(overlay.kind, OverlayKind::Operation);
    let mut harness = window(state, WIDE, egui::Theme::Dark);
    harness.run_steps(2);
    harness.get_by_label(overlay.title.as_deref().expect("it has a title"));
    // The page under it can still be used.
    let other = frame
        .navigation
        .iter()
        .flat_map(|group| &group.items)
        .find(|item| !item.selected)
        .expect("there is another page");
    harness
        .get_all_by_role_and_label(egui::accesskit::Role::Button, &other.title)
        .next()
        .expect("the entry is drawn")
        .click();
    harness.run_steps(2);
    assert_eq!(harness.state().done[0].action, other.action);
    for button in &overlay.buttons {
        harness.get_by_label(&button.label).click();
        harness.run_steps(2);
        assert_eq!(
            harness.state().done.last().map(|done| &done.action),
            Some(&button.action)
        );
    }
}

#[test]
fn a_link_and_a_file_button_send_actions_for_the_window() {
    // A link in a text.
    let state = scene("getting-started");
    let frame = ui::frame(&state);
    let link = page_items(&frame)
        .into_iter()
        .find_map(|item| match item {
            Item::Doc(doc) => doc.blocks.iter().find_map(|block| match block {
                Block::Para { spans } => spans.iter().find(|span| span.link.is_some()).cloned(),
                _ => None,
            }),
            _ => None,
        })
        .expect("the page has a link");
    let mut harness = window(state, TALL, egui::Theme::Light);
    harness.run_steps(2);
    harness
        .get_all_by_label(&link.text)
        .next()
        .expect("the link is drawn")
        .click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().done,
        [Done {
            action: link.link.clone().expect("it is a link"),
            value: None
        }]
    );

    // A file: the button asks for the dialog, which the window shows.
    let state = scene("dump");
    let frame = ui::frame(&state);
    let pick = page_items(&frame)
        .into_iter()
        .find_map(|item| match item {
            Item::File(file) => file.buttons.first().cloned(),
            _ => None,
        })
        .expect("the page asks for a file");
    assert!(matches!(pick.action, Action::PickFile { .. }));
    let mut harness = window(state.clone(), WIDE, egui::Theme::Light);
    harness.run_steps(2);
    harness
        .get_all_by_label(&pick.label)
        .next()
        .expect("the button is drawn")
        .click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().done,
        [Done {
            action: pick.action.clone(),
            value: None
        }]
    );
    assert_eq!(ui::frame(&harness.state().state), ui::frame(&state));
}

#[test]
fn the_log_is_drawn_with_its_buttons() {
    let state = scene("log");
    let frame = ui::frame(&state);
    assert!(frame.log.shown);
    let line = frame.log.lines.last().expect("the log has lines");
    let mut harness = window(state, WIDE, egui::Theme::Dark);
    harness.run_steps(2);
    harness
        .get_all_by_label(&format!("{}  {}", line.time, line.text))
        .next()
        .expect("the last line is drawn");
    for button in &frame.log.buttons {
        harness.get_by_label(&button.label).click();
        harness.run_steps(2);
        assert_eq!(
            harness.state().done.last().map(|done| &done.action),
            Some(&button.action)
        );
    }
    // The log goes away with its button.
    harness.get_by_label(&frame.log.toggle.label).click();
    harness.run_steps(2);
    assert!(!ui::frame(&harness.state().state).log.shown);
}
