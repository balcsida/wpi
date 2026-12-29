//! What the frames hold, page by page and overlay by overlay, on the scenes
//! of the demo.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

use super::*;
use crate::content;
use crate::demo::scenes::{self, Scene};
use crate::model::state::CONNECT_FIRST;
use crate::model::{AppState, Event, Outcome, RepoChange, Screen, Target};

fn given(name: &str) -> AppState {
    static SCENES: OnceLock<Vec<Scene>> = OnceLock::new();
    SCENES
        .get_or_init(scenes::all)
        .iter()
        .find(|scene| scene.name == name)
        .unwrap_or_else(|| panic!("there is no scene {name}"))
        .state
        .clone()
}

fn shown(name: &str) -> Frame {
    frame(&given(name))
}

fn every_scene() -> Vec<(&'static str, AppState)> {
    scenes::all()
        .into_iter()
        .map(|scene| (scene.name, scene.state))
        .collect()
}

// ----------------------------------------------------------------------
// Walking a frame
// ----------------------------------------------------------------------

/// Every item of a list of items, with those inside lists and details.
fn deep<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
    for item in items {
        out.push(item);
        match item {
            Item::List(list) => {
                for row in &list.rows {
                    deep(&row.items, out);
                }
            }
            Item::Details(details) => deep(&details.items, out),
            _ => {}
        }
    }
}

fn items(frame: &Frame) -> Vec<&Item> {
    let mut out = Vec::new();
    deep(&frame.status, &mut out);
    for card in &frame.page.cards {
        deep(&card.items, &mut out);
    }
    if let Some(overlay) = &frame.overlay {
        deep(&overlay.items, &mut out);
    }
    out
}

fn page_items(frame: &Frame) -> Vec<&Item> {
    let mut out = Vec::new();
    for card in &frame.page.cards {
        deep(&card.items, &mut out);
    }
    out
}

fn buttons_of(frame: &Frame) -> Vec<&Button> {
    let mut out: Vec<&Button> = Vec::new();
    for item in items(frame) {
        match item {
            Item::Buttons(row) => out.extend(&row.buttons),
            Item::File(file) => {
                out.extend(&file.buttons);
                out.extend(&file.clear);
            }
            Item::Checklist(list) => {
                for entry in &list.entries {
                    out.extend(&entry.buttons);
                }
            }
            _ => {}
        }
    }
    if let Some(overlay) = &frame.overlay {
        out.extend(&overlay.buttons);
    }
    out.push(&frame.log.toggle);
    out.extend(&frame.log.buttons);
    out
}

#[track_caller]
fn button<'a>(frame: &'a Frame, label: &str) -> &'a Button {
    buttons_of(frame)
        .into_iter()
        .find(|button| button.label == label)
        .unwrap_or_else(|| panic!("there is no button \"{label}\""))
}

fn has_button(frame: &Frame, label: &str) -> bool {
    buttons_of(frame)
        .into_iter()
        .any(|button| button.label == label)
}

#[track_caller]
fn card<'a>(frame: &'a Frame, id: &str) -> &'a Card {
    frame
        .page
        .cards
        .iter()
        .find(|card| card.id == id)
        .unwrap_or_else(|| {
            let ids: Vec<&str> = frame
                .page
                .cards
                .iter()
                .map(|card| card.id.as_str())
                .collect();
            panic!("there is no card {id} among {ids:?}")
        })
}

fn card_ids(frame: &Frame) -> Vec<&str> {
    frame
        .page
        .cards
        .iter()
        .map(|card| card.id.as_str())
        .collect()
}

#[track_caller]
fn item<'a>(items: &'a [Item], id: &str) -> &'a Item {
    items
        .iter()
        .find(|item| item.id() == id)
        .unwrap_or_else(|| {
            let ids: Vec<&str> = items.iter().map(Item::id).collect();
            panic!("there is no item {id} among {ids:?}")
        })
}

fn has_item(items: &[Item], id: &str) -> bool {
    items.iter().any(|item| item.id() == id)
}

#[track_caller]
fn text_of<'a>(items: &'a [Item], id: &str) -> &'a Text {
    match item(items, id) {
        Item::Text(text) => text,
        other => panic!("{id} is not a text: {other:?}"),
    }
}

#[track_caller]
fn file_of<'a>(items: &'a [Item], id: &str) -> &'a FileRow {
    match item(items, id) {
        Item::File(file) => file,
        other => panic!("{id} is not a file row: {other:?}"),
    }
}

#[track_caller]
fn check_of<'a>(items: &'a [Item], id: &str) -> &'a Check {
    match item(items, id) {
        Item::Check(check) => check,
        other => panic!("{id} is not a check box: {other:?}"),
    }
}

#[track_caller]
fn list_of<'a>(items: &'a [Item], id: &str) -> &'a List {
    match item(items, id) {
        Item::List(list) => list,
        other => panic!("{id} is not a list: {other:?}"),
    }
}

#[track_caller]
fn rows_of<'a>(items: &'a [Item], id: &str) -> &'a Rows {
    match item(items, id) {
        Item::Rows(rows) => rows,
        other => panic!("{id} is not a table: {other:?}"),
    }
}

#[track_caller]
fn progress_of<'a>(items: &'a [Item], id: &str) -> &'a Progress {
    match item(items, id) {
        Item::Progress(progress) => progress,
        other => panic!("{id} is not a progress: {other:?}"),
    }
}

#[track_caller]
fn value<'a>(rows: &'a Rows, label: &str) -> &'a str {
    rows.rows
        .iter()
        .find(|row| row.label == label)
        .map(|row| row.value.as_str())
        .unwrap_or_else(|| panic!("there is no row {label}"))
}

/// Whether a text is somewhere in the frame.
fn says(frame: &Frame, text: &str) -> bool {
    let json = serde_json::to_value(frame).expect("a frame is JSON");
    fn search(value: &serde_json::Value, text: &str) -> bool {
        match value {
            serde_json::Value::String(string) => string.contains(text),
            serde_json::Value::Array(values) => values.iter().any(|value| search(value, text)),
            serde_json::Value::Object(map) => map.values().any(|value| search(value, text)),
            _ => false,
        }
    }
    search(&json, text)
}

#[track_caller]
fn command_of(action: &Action, value: Option<Value>) -> Command {
    action
        .to_command(value.as_ref())
        .expect("the value fits")
        .expect("the action is a command")
}

#[track_caller]
fn overlay(frame: &Frame) -> &Overlay {
    frame.overlay.as_ref().expect("there is an overlay")
}

// ----------------------------------------------------------------------
// Ids
// ----------------------------------------------------------------------

#[track_caller]
fn assert_unique<'a>(scene: &str, parent: &str, ids: impl IntoIterator<Item = &'a str>) {
    let mut seen = HashSet::new();
    for id in ids {
        assert!(!id.is_empty(), "{scene}: an id in {parent} is empty");
        assert!(seen.insert(id), "{scene}: the id {id} is twice in {parent}");
    }
}

fn check_buttons(scene: &str, parent: &str, buttons: &[Button]) {
    assert_unique(
        scene,
        parent,
        buttons.iter().map(|button| button.id.as_str()),
    );
}

fn check_items(scene: &str, parent: &str, items: &[Item]) {
    assert_unique(scene, parent, items.iter().map(Item::id));
    for item in items {
        let here = format!("{parent}/{}", item.id());
        match item {
            Item::Rows(rows) => {
                assert_unique(scene, &here, rows.rows.iter().map(|row| row.id.as_str()));
            }
            Item::Choice(choice) => assert_unique(
                scene,
                &here,
                choice.options.iter().map(|option| option.id.as_str()),
            ),
            Item::File(file) => {
                let mut all = file.buttons.clone();
                all.extend(file.clear.clone());
                check_buttons(scene, &here, &all);
            }
            Item::Buttons(row) => check_buttons(scene, &here, &row.buttons),
            Item::Checklist(list) => {
                assert_unique(
                    scene,
                    &here,
                    list.entries.iter().map(|entry| entry.id.as_str()),
                );
                for entry in &list.entries {
                    check_buttons(scene, &format!("{here}/{}", entry.id), &entry.buttons);
                }
            }
            Item::Steps(steps) => {
                assert_unique(
                    scene,
                    &here,
                    steps.steps.iter().map(|step| step.id.as_str()),
                );
            }
            Item::List(list) => {
                assert_unique(scene, &here, list.rows.iter().map(|row| row.id.as_str()));
                for row in &list.rows {
                    check_items(scene, &format!("{here}/{}", row.id), &row.items);
                }
            }
            Item::Details(details) => check_items(scene, &here, &details.items),
            Item::Text(_)
            | Item::Note(_)
            | Item::Doc(_)
            | Item::Field(_)
            | Item::Check(_)
            | Item::Progress(_)
            | Item::Term(_) => {}
        }
    }
}

fn check_ids(scene: &str, frame: &Frame) {
    assert_unique(
        scene,
        "badges",
        frame.badges.iter().map(|badge| badge.id.as_str()),
    );
    assert_unique(
        scene,
        "mode",
        frame.mode.options.iter().map(|option| option.id.as_str()),
    );
    assert_unique(
        scene,
        "navigation",
        frame.navigation.iter().map(|group| group.id.as_str()),
    );
    for group in &frame.navigation {
        assert_unique(
            scene,
            &format!("navigation/{}", group.id),
            group.items.iter().map(|item| item.id.as_str()),
        );
    }
    check_items(scene, "status", &frame.status);
    assert_unique(
        scene,
        "page",
        frame.page.cards.iter().map(|card| card.id.as_str()),
    );
    for card in &frame.page.cards {
        check_items(scene, &format!("page/{}", card.id), &card.items);
    }
    if let Some(overlay) = &frame.overlay {
        assert!(!overlay.id.is_empty());
        check_items(scene, "overlay", &overlay.items);
        check_buttons(scene, "overlay", &overlay.buttons);
    }
    check_buttons(scene, "log", &frame.log.buttons);
}

/// Every id of a frame with the ids above it, in order.
fn id_paths(frame: &Frame) -> Vec<String> {
    fn of_items(parent: &str, items: &[Item], out: &mut Vec<String>) {
        for item in items {
            let here = format!("{parent}/{}", item.id());
            out.push(here.clone());
            match item {
                Item::Rows(rows) => {
                    out.extend(rows.rows.iter().map(|row| format!("{here}/{}", row.id)));
                }
                Item::Choice(choice) => out.extend(
                    choice
                        .options
                        .iter()
                        .map(|option| format!("{here}/{}", option.id)),
                ),
                Item::File(file) => {
                    out.extend(
                        file.buttons
                            .iter()
                            .chain(&file.clear)
                            .map(|button| format!("{here}/{}", button.id)),
                    );
                }
                Item::Buttons(row) => out.extend(
                    row.buttons
                        .iter()
                        .map(|button| format!("{here}/{}", button.id)),
                ),
                Item::Checklist(list) => {
                    for entry in &list.entries {
                        out.push(format!("{here}/{}", entry.id));
                        out.extend(
                            entry
                                .buttons
                                .iter()
                                .map(|button| format!("{here}/{}/{}", entry.id, button.id)),
                        );
                    }
                }
                Item::Steps(steps) => {
                    out.extend(steps.steps.iter().map(|step| format!("{here}/{}", step.id)));
                }
                Item::List(list) => {
                    for row in &list.rows {
                        let row_path = format!("{here}/{}", row.id);
                        out.push(row_path.clone());
                        of_items(&row_path, &row.items, out);
                    }
                }
                Item::Details(details) => of_items(&here, &details.items, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for group in &frame.navigation {
        out.push(format!("navigation/{}", group.id));
        out.extend(
            group
                .items
                .iter()
                .map(|item| format!("navigation/{}/{}", group.id, item.id)),
        );
    }
    of_items("status", &frame.status, &mut out);
    out.push(format!("page/{}", frame.page.id));
    for card in &frame.page.cards {
        let here = format!("page/{}", card.id);
        out.push(here.clone());
        of_items(&here, &card.items, &mut out);
    }
    if let Some(overlay) = &frame.overlay {
        let here = format!("overlay/{}", overlay.id);
        out.push(here.clone());
        of_items(&here, &overlay.items, &mut out);
        out.extend(
            overlay
                .buttons
                .iter()
                .map(|button| format!("{here}/{}", button.id)),
        );
    }
    out
}

#[test]
fn ids_are_unique_within_their_parent_in_every_scene() {
    for (name, state) in every_scene() {
        check_ids(name, &frame(&state));
    }
}

#[test]
fn every_page_is_among_the_scenes_in_both_modes_of_the_navigation() {
    let scenes = every_scene();
    for screen in Screen::ALL {
        assert!(
            scenes.iter().any(|(_, state)| state.screen == screen),
            "no scene shows {screen:?}"
        );
    }
    // And each page on its own, without a phone, in both modes.
    for mode in UiMode::ALL {
        for screen in Screen::ALL {
            let mut state = AppState::new(true);
            state.command(Command::SetMode(mode));
            state.command(Command::Navigate(screen));
            let frame = frame(&state);
            check_ids(&format!("{screen:?} in {mode:?}"), &frame);
            assert!(!frame.page.cards.is_empty(), "{screen:?} is empty");
            assert!(!frame.page.title.is_empty());
        }
    }
}

#[test]
fn typing_into_a_field_changes_no_id() {
    let mut typed_into = 0;
    for (name, mut state) in every_scene() {
        let before = frame(&state);
        let fields: Vec<Field> = items(&before)
            .into_iter()
            .filter_map(|item| match item {
                Item::Field(field) => Some(field.clone()),
                _ => None,
            })
            .collect();
        for field in fields {
            let typed = format!("{}x", field.text);
            let command = command_of(&field.action, Some(Value::Text(typed.clone())));
            state.command(command);
            let after = frame(&state);
            assert_eq!(
                id_paths(&before),
                id_paths(&after),
                "{name}: typing into {} changed an id",
                field.id
            );
            let now = items(&after)
                .into_iter()
                .find_map(|item| match item {
                    Item::Field(now) if now.id == field.id => Some(now.text.clone()),
                    _ => None,
                })
                .expect("the field is still there");
            assert_eq!(now, typed, "{name}: the field {} took the text", field.id);
            typed_into += 1;
        }
    }
    assert!(
        typed_into >= 2,
        "the scenes have the fields of the Download page"
    );
}

#[test]
fn ticking_a_box_changes_no_id_of_its_card() {
    // The partitions of a dump: every box keeps its place and its id.
    let mut state = given("dump-image");
    let before = frame(&state);
    let boxes = list_of(&card(&before, "dump").items, "partitions");
    let first = check_of(&boxes.rows[0].items, "include");
    assert!(first.checked);
    state.command(command_of(&first.action, Some(Value::Flag(false))));
    let after = frame(&state);
    assert_eq!(id_paths(&before), id_paths(&after));
    let boxes = list_of(&card(&after, "dump").items, "partitions");
    assert!(!check_of(&boxes.rows[0].items, "include").checked);
}

// ----------------------------------------------------------------------
// JSON
// ----------------------------------------------------------------------

#[test]
fn the_frame_of_every_scene_survives_json() {
    for (name, state) in every_scene() {
        let frame = frame(&state);
        let json = serde_json::to_string(&frame).expect("a frame is JSON");
        let back: Frame = serde_json::from_str(&json).unwrap_or_else(|error| {
            panic!("{name}: the frame does not come back from JSON: {error}")
        });
        assert_eq!(back, frame, "{name}");
        // And once more, as a front end that keeps the text would send it.
        assert_eq!(serde_json::to_string(&back).expect("JSON"), json, "{name}");
    }
}

fn actions(frame: &Frame) -> Vec<Action> {
    fn of_doc(doc: &Doc, out: &mut Vec<Action>) {
        for block in &doc.blocks {
            let spans: Vec<&Span> = match block {
                Block::Para { spans } => spans.iter().collect(),
                Block::Bullets { entries } | Block::Numbered { entries } => {
                    entries.iter().flatten().collect()
                }
                Block::Heading { .. } | Block::Subheading { .. } | Block::Code { .. } => Vec::new(),
            };
            out.extend(spans.into_iter().filter_map(|span| span.link.clone()));
        }
    }
    let mut out = vec![frame.mode.action.clone()];
    for group in &frame.navigation {
        out.extend(group.items.iter().map(|item| item.action.clone()));
    }
    for item in items(frame) {
        match item {
            Item::Field(field) => out.push(field.action.clone()),
            Item::Check(check) => out.push(check.action.clone()),
            Item::Choice(choice) => out.push(choice.action.clone()),
            Item::Doc(doc) => of_doc(doc, &mut out),
            _ => {}
        }
    }
    out.extend(
        buttons_of(frame)
            .into_iter()
            .map(|button| button.action.clone()),
    );
    if let Some(overlay) = &frame.overlay {
        out.extend(overlay.close.clone());
    }
    out
}

#[test]
fn actions_come_back_from_json_unchanged() {
    let mut kinds = BTreeSet::new();
    let mut count = 0;
    for (name, state) in every_scene() {
        for action in actions(&frame(&state)) {
            let json = serde_json::to_string(&action).expect("an action is JSON");
            let back: Action = serde_json::from_str(&json)
                .unwrap_or_else(|error| panic!("{name}: {json} does not come back: {error}"));
            assert_eq!(back, action, "{name}");
            assert_eq!(serde_json::to_string(&back).expect("JSON"), json);
            let tagged: serde_json::Value = serde_json::from_str(&json).expect("JSON");
            kinds.insert(tagged["kind"].as_str().expect("a kind").to_owned());
            count += 1;
        }
    }
    assert!(count > 500, "only {count} actions were found");
    // `copy` is the one kind that no page uses yet.
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        [
            "command",
            "copy_log",
            "input",
            "open_url",
            "pick_file",
            "quit"
        ]
    );
}

#[test]
fn the_data_is_tagged_with_plain_names() {
    let action = Action::command(Command::Navigate(Screen::UnlockAssistant));
    assert_eq!(
        serde_json::to_string(&action).unwrap(),
        r#"{"kind":"command","command":{"navigate":"unlock_assistant"}}"#
    );
    let action = Action::command(Command::Switch(Target::Mode(wpi_core::Mode::MassStorage)));
    assert_eq!(
        serde_json::to_string(&action).unwrap(),
        r#"{"kind":"command","command":{"switch":{"mode":"mass_storage"}}}"#
    );
    assert_eq!(
        serde_json::to_string(&Action::input(Input::ProductType)).unwrap(),
        r#"{"kind":"input","input":"product_type"}"#
    );
    assert_eq!(
        serde_json::to_string(&Action::Quit).unwrap(),
        r#"{"kind":"quit"}"#
    );
    assert_eq!(
        serde_json::to_string(&Value::Text("RM-1077".to_owned())).unwrap(),
        r#"{"text":"RM-1077"}"#
    );
    assert_eq!(
        serde_json::to_string(&Value::Flag(true)).unwrap(),
        r#"{"flag":true}"#
    );
    assert_eq!(
        serde_json::to_string(&Value::Index(1)).unwrap(),
        r#"{"index":1}"#
    );
    assert_eq!(
        serde_json::to_string(&Value::Path("/tmp/a.ffu".to_owned())).unwrap(),
        r#"{"path":"/tmp/a.ffu"}"#
    );
    assert_eq!(
        serde_json::to_string(&Effect::Quit).unwrap(),
        r#"{"kind":"quit"}"#
    );
    assert_eq!(
        serde_json::to_string(&Action::UseAdministratorRights).unwrap(),
        r#"{"kind":"use_administrator_rights"}"#
    );
    assert_eq!(
        serde_json::to_string(&Effect::UseAdministratorRights).unwrap(),
        r#"{"kind":"use_administrator_rights"}"#
    );
    let text = super::build::frame(&AppState::new(true));
    let json = serde_json::to_value(&text).unwrap();
    assert_eq!(json["page"]["id"], "home");
    assert_eq!(json["page"]["cards"][0]["items"][0]["kind"], "text");
    assert_eq!(json["page"]["cards"][0]["items"][0]["role"], "strong");
    assert_eq!(json["mode"]["action"]["kind"], "input");
}

#[test]
fn a_value_of_the_wrong_kind_gives_no_command() {
    let anyway = Action::input(Input::FlashAnyway);
    assert_eq!(
        anyway.to_command(Some(&Value::Flag(true))),
        Ok(Some(Command::SetFlashAnyway(true)))
    );
    assert!(anyway.to_command(None).is_err());
    assert!(
        anyway
            .to_command(Some(&Value::Text("yes".to_owned())))
            .is_err()
    );
    assert_eq!(
        Action::input(Input::Mode).to_command(Some(&Value::Index(7))),
        Err(ValueError::NoSuchOption { index: 7 })
    );
    assert_eq!(Action::Quit.to_command(None), Ok(None));
    assert_eq!(
        Action::input(Input::FlashImage).to_command(Some(&Value::Path("a.ffu".to_owned()))),
        Ok(Some(Command::ChooseFlashImage(PathBuf::from("a.ffu"))))
    );
}

// ----------------------------------------------------------------------
// The header, the navigation and the log
// ----------------------------------------------------------------------

#[test]
fn the_header_names_the_program_the_phone_and_the_mode() {
    let home = shown("home");
    assert_eq!(home.title, "Windows Phone Internals");
    assert_eq!(home.phone_line.text, given("home").phone_summary());
    assert_eq!(home.phone_line.detail, None);
    assert!(!home.phone_line.busy);
    assert_eq!(home.badges.len(), 1);
    assert_eq!(home.badges[0].text, "DEMO: simulated phone");
    assert_eq!(home.badges[0].tone, Tone::Warning);
    assert!(frame(&AppState::new(true)).badges.is_empty());

    let labels: Vec<&str> = home
        .mode
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(labels, ["Simple", "Advanced"]);
    assert!(home.mode.options.iter().all(|option| option.hint.is_some()));
    assert_eq!(home.mode.selected, Some(0));
    assert_eq!(
        command_of(&home.mode.action, Some(Value::Index(1))),
        Command::SetMode(UiMode::Advanced)
    );
    assert_eq!(shown("home-advanced").mode.selected, Some(1));

    let phone = shown("home-phone");
    assert!(phone.phone_line.detail.is_some());
    assert!(shown("operation").phone_line.busy);
}

#[test]
fn the_navigation_lists_the_pages_of_the_mode() {
    let simple = shown("home");
    assert_eq!(simple.navigation.len(), 1);
    assert_eq!(simple.navigation[0].title, None);
    let titles: Vec<&str> = simple.navigation[0]
        .items
        .iter()
        .map(|item| item.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Home",
            "Unlock",
            "Restore",
            "Back up",
            "Get firmware",
            "Help"
        ]
    );
    assert!(simple.navigation[0].items[0].selected);
    assert_eq!(simple.page.id, "home");
    assert_eq!(simple.page.title, "Home");

    let advanced = shown("info-flash");
    let groups: Vec<Option<&str>> = advanced
        .navigation
        .iter()
        .map(|group| group.title.as_deref())
        .collect();
    assert_eq!(
        groups,
        [
            Some("General"),
            Some("Phone"),
            Some("Unlock"),
            Some("Platform"),
            Some("Help")
        ]
    );
    let selected: Vec<&NavItem> = advanced
        .navigation
        .iter()
        .flat_map(|group| &group.items)
        .filter(|item| item.selected)
        .collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, "info");

    // Every entry goes to its page, and the page then carries its id.
    for entry in advanced.navigation.iter().flat_map(|group| &group.items) {
        let mut state = given("info-flash");
        state.command(command_of(&entry.action, None));
        let frame = frame(&state);
        assert_eq!(frame.page.id, entry.id);
        assert_eq!(frame.page.title, entry.title);
    }

    // A page that the navigation of Simple does not list has no entry
    // selected, and keeps its own name.
    let mut state = given("home");
    state.command(Command::Navigate(Screen::GettingStarted));
    let frame = frame(&state);
    assert!(
        frame
            .navigation
            .iter()
            .flat_map(|group| &group.items)
            .all(|item| !item.selected)
    );
    assert_eq!(frame.page.title, Screen::GettingStarted.title());
}

#[test]
fn the_status_tells_a_broken_bus_and_offers_the_phones() {
    assert!(shown("home-phone").status.is_empty());
    let frame = shown("log");
    let error = text_of(&frame.status, "bus-error");
    assert_eq!(
        error.text,
        "The list of USB devices cannot be read: Access is denied."
    );
    assert_eq!(error.tone, Tone::Bad);
    let Item::Choice(phones) = item(&frame.status, "phone") else {
        panic!("the phones are a choice");
    };
    assert_eq!(phones.label.as_deref(), Some("Phone:"));
    assert_eq!(phones.options.len(), 2);
    assert!(phones.options[0].label.contains("(socket USB 1)"));
    assert_eq!(phones.selected, Some(0));
    assert!(phones.enabled);
    assert_eq!(
        command_of(&phones.action, Some(Value::Index(1))),
        Command::UsePhone("USB 2".to_owned())
    );
    assert!(phones.action.to_command(Some(&Value::Index(2))).is_err());

    // No phone is chosen yet: none is marked.
    let frame = shown("info-two-phones");
    let Item::Choice(phones) = item(&frame.status, "phone") else {
        panic!("the phones are a choice");
    };
    assert_eq!(phones.selected, None);
}

#[test]
fn the_copied_log_has_the_time_and_text_of_every_line() {
    let mut state = AppState::new(true);
    state.log = vec![
        crate::model::state::LogLine {
            at: std::time::Duration::from_secs(5),
            severity: Severity::Info,
            text: "Connected device: Lumia".to_owned(),
        },
        crate::model::state::LogLine {
            at: std::time::Duration::from_secs(75),
            severity: Severity::Error,
            text: "the answer of the phone is not JSON".to_owned(),
        },
    ];
    assert_eq!(
        state.log_text(),
        "00:05  Connected device: Lumia\n01:15  the answer of the phone is not JSON\n"
    );
    // The frame shows the same times, and says which line is an error.
    state.command(Command::SetShowLog(true));
    let lines = frame(&state).log.lines;
    assert_eq!(
        lines,
        [
            LogLine {
                time: "00:05".to_owned(),
                severity: Severity::Info,
                text: "Connected device: Lumia".to_owned(),
            },
            LogLine {
                time: "01:15".to_owned(),
                severity: Severity::Error,
                text: "the answer of the phone is not JSON".to_owned(),
            },
        ]
    );
}

#[test]
fn the_log_holds_its_lines_only_while_it_is_shown() {
    let frame = shown("log");
    assert!(frame.log.shown);
    assert_eq!(frame.log.title, "Log");
    assert_eq!(frame.log.toggle.label, "Hide log");
    assert_eq!(
        command_of(&frame.log.toggle.action, None),
        Command::SetShowLog(false)
    );
    let last = frame.log.lines.last().expect("the log has lines");
    assert_eq!(last.time, "01:15");
    assert_eq!(last.severity, Severity::Error);
    assert_eq!(last.text, "The answer of the phone is not JSON.");
    assert!(
        frame
            .log
            .lines
            .iter()
            .any(|line| line.severity == Severity::Warning)
    );
    assert_eq!(frame.log.lines.len(), given("log").log.len());
    assert_eq!(
        command_of(&button(&frame, "Clear").action, None),
        Command::ClearLog
    );
    let copy = button(&frame, "Copy");
    assert_eq!(copy.action, Action::CopyLog);
    assert_eq!(
        copy.hint.as_deref(),
        Some("Copy the whole log to the clipboard")
    );
    let Action::PickFile { dialog, then } = &button(&frame, "Export...").action else {
        panic!("the folder is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Folder);
    assert_eq!(
        command_of(then, Some(Value::Path("logs".to_owned()))),
        Command::ExportLogs(PathBuf::from("logs"))
    );

    let hidden = shown("log-hidden");
    assert!(!hidden.log.shown);
    assert!(hidden.log.lines.is_empty());
    assert_eq!(hidden.log.toggle.label, "Show log");
    assert_eq!(
        command_of(&hidden.log.toggle.action, None),
        Command::SetShowLog(true)
    );
    // Simple mode starts without the log.
    assert!(!shown("home").log.shown);
}

// ----------------------------------------------------------------------
// The overlays
// ----------------------------------------------------------------------

#[test]
fn the_disclaimer_comes_first_and_can_be_read_again() {
    let frame = shown("disclaimer");
    let first = overlay(&frame);
    assert_eq!(first.kind, OverlayKind::Disclaimer);
    assert_eq!(first.id, "disclaimer");
    assert!(matches!(first.items[0], Item::Doc(_)));
    let labels: Vec<&str> = first
        .buttons
        .iter()
        .map(|button| button.label.as_str())
        .collect();
    assert_eq!(labels, ["Continue", "Exit"]);
    assert_eq!(first.buttons[0].role, ButtonRole::Main);
    assert_eq!(first.buttons[1].action, Action::Quit);
    assert_eq!(first.close, None);

    let mut state = given("disclaimer");
    state.command(command_of(&first.buttons[0].action, None));
    assert!(state.disclaimer_accepted);
    assert_eq!(super::frame(&state).overlay, None);

    // The link on Getting started shows it again, now with Close only.
    let page = shown("getting-started");
    let link = actions(&page)
        .into_iter()
        .find(|action| *action == Action::command(Command::ShowDisclaimer))
        .expect("Getting started links to the disclaimer");
    state.command(command_of(&link, None));
    let frame = super::frame(&state);
    let again = overlay(&frame);
    assert_eq!(again.kind, OverlayKind::Disclaimer);
    assert_eq!(again.buttons.len(), 1);
    assert_eq!(again.buttons[0].label, "Close");
    assert_eq!(again.buttons[0].id, first.buttons[0].id);
    assert!(again.close.is_some());
    assert_eq!(shown("disclaimer-again").overlay, frame.overlay);
    state.command(command_of(&again.buttons[0].action, None));
    assert_eq!(super::frame(&state).overlay, None);
}

#[test]
fn a_question_is_a_confirmation_with_a_dangerous_answer() {
    let frame = shown("flash-confirm");
    let question = overlay(&frame);
    assert_eq!(question.kind, OverlayKind::Confirmation);
    assert_eq!(question.title.as_deref(), Some("Flash original FFU"));
    assert!(
        text_of(&question.items, "text")
            .text
            .starts_with("When you flash an original FFU")
    );
    let image = text_of(&question.items, "image");
    assert_eq!(image.role, TextRole::Monospace);
    assert!(image.text.ends_with(".ffu"));
    assert_eq!(question.buttons[0].label, "Flash FFU image");
    assert_eq!(question.buttons[0].role, ButtonRole::Danger);
    assert_eq!(
        command_of(&question.buttons[0].action, None),
        Command::ConfirmFlash
    );
    assert_eq!(question.buttons[1].label, "Cancel");
    assert_eq!(question.close, Some(Action::command(Command::CancelFlash)));
    let mut state = given("flash-confirm");
    state.command(Command::CancelFlash);
    assert_eq!(super::frame(&state).overlay, None);

    // The question of a page: its lines as a list, its own word on the
    // button.
    let state = given("unlock-confirm");
    let asked = state.confirmation.clone().expect("the unlock asks first");
    let frame = super::frame(&state);
    let question = overlay(&frame);
    assert_eq!(question.kind, OverlayKind::Confirmation);
    assert_eq!(question.id, "confirm");
    assert_eq!(question.title, Some(asked.title.clone()));
    let Item::Doc(doc) = &question.items[0] else {
        panic!("the lines are a list");
    };
    let Block::Bullets { entries } = &doc.blocks[0] else {
        panic!("the lines are a list with bullets");
    };
    assert_eq!(entries.len(), asked.lines.len());
    assert_eq!(entries[0][0].text, asked.lines[0]);
    assert_eq!(question.buttons[0].label, asked.button);
    assert_eq!(
        command_of(&question.buttons[0].action, None),
        Command::Confirm
    );
    assert_eq!(
        command_of(&question.buttons[1].action, None),
        Command::Decline
    );
    assert_eq!(question.close, Some(Action::command(Command::Decline)));
}

#[test]
fn an_operation_shows_how_far_it_is_without_taking_the_page_away() {
    let frame = shown("operation");
    let running = overlay(&frame);
    assert_eq!(running.kind, OverlayKind::Operation);
    assert_eq!(running.title.as_deref(), Some("Flashing original FFU..."));
    assert_eq!(
        text_of(&running.items, "step").text,
        "Flashing partitions..."
    );
    assert_eq!(
        progress_of(&running.items, "progress").fraction,
        Some(0.402)
    );
    assert!(
        text_of(&running.items, "rule")
            .text
            .starts_with("Do not unplug the phone")
    );
    assert_eq!(running.close, None);
    assert_eq!(running.buttons.len(), 1);
    assert_eq!(running.buttons[0].label, "Cancel");
    assert!(running.buttons[0].enabled);
    assert_eq!(
        command_of(&running.buttons[0].action, None),
        Command::CancelOperation
    );
    // The page is still there, with everything that would start an
    // operation switched off.
    assert_eq!(frame.page.id, "flash");
    assert!(!button(&frame, "Flash FFU image").enabled);
    assert!(!button(&frame, "Select the FFU-file to flash to the phone...").enabled);

    let cancelling = shown("operation-cancelling");
    let running = overlay(&cancelling);
    assert_eq!(running.buttons[0].label, "Cancelling...");
    assert_eq!(running.buttons[0].id, "cancel");
    assert!(!running.buttons[0].enabled);

    // It follows the user to the other pages.
    let other = shown("operation-other-page");
    assert_eq!(other.page.id, "home");
    assert_eq!(overlay(&other).kind, OverlayKind::Operation);

    // What the user has to do stands out; without a known part the
    // progress only says that it runs.
    let reset = shown("operation-reset");
    let running = overlay(&reset);
    let now = text_of(&running.items, "do-now");
    assert_eq!((now.role, now.tone), (TextRole::Strong, Tone::Warning));
    assert_eq!(text_of(&running.items, "detail").text, "Attempt 2 of 3");
    assert_eq!(progress_of(&running.items, "progress").fraction, None);
    assert!(running.buttons.is_empty());
}

#[test]
fn a_result_stays_until_it_was_seen() {
    let frame = shown("result");
    let result = overlay(&frame);
    assert_eq!(result.kind, OverlayKind::Result);
    assert_eq!(
        result.title.as_deref(),
        Some("The phone was flashed and restarts now.")
    );
    assert_eq!(result.tone, Tone::Good);
    assert!(result.items.is_empty());
    assert_eq!(result.buttons[0].label, "OK");
    assert_eq!(result.close, Some(Action::command(Command::DismissResult)));

    let frame = shown("result-failed");
    let result = overlay(&frame);
    assert_eq!(result.tone, Tone::Bad);
    assert_eq!(result.title.as_deref(), Some("The flash failed"));
    assert!(
        text_of(&result.items, "detail")
            .text
            .starts_with("The phone stopped answering")
    );
    let mut state = given("result-failed");
    state.command(command_of(&result.buttons[0].action, None));
    let frame = super::frame(&state);
    assert_eq!(frame.overlay, None);
    assert!(button(&frame, "Flash FFU image").enabled);
}

// ----------------------------------------------------------------------
// Home, Help and the texts
// ----------------------------------------------------------------------

#[test]
fn a_phone_that_does_not_answer_gets_advice_on_home_and_on_info() {
    let mut state = given("home-phone");
    let page = state.info.as_mut().expect("the scene has read the phone");
    page.incomplete = Some("no answer from the phone".to_owned());
    page.silent = true;

    let home = super::frame(&state);
    let phone = card(&home, "phone");
    assert!(says(
        &home,
        "It does not answer when this program asks it about itself."
    ));
    let Item::Doc(help) = item(&phone.items, "help") else {
        panic!("the help is a list");
    };
    let Block::Bullets { entries } = &help.blocks[0] else {
        panic!("the help is a list with bullets");
    };
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0][0].text, "Unplug the phone and plug it in again.");

    state.command(Command::SetMode(UiMode::Advanced));
    state.command(Command::Navigate(Screen::Info));
    let info = super::frame(&state);
    let incomplete = card(&info, "incomplete");
    assert!(
        text_of(&incomplete.items, "advice")
            .text
            .starts_with("Unplug the phone and plug it in again.")
    );

    // Without the flag the page only says that it is not complete.
    state.info.as_mut().unwrap().silent = false;
    let info = super::frame(&state);
    assert!(!has_item(&card(&info, "incomplete").items, "advice"));
    assert!(!has_item(
        &card(&super::frame(&given("home-phone")), "phone").items,
        "help"
    ));
}

#[test]
fn home_tells_about_the_phone_and_lists_the_tasks() {
    let frame = shown("home");
    assert_eq!(card_ids(&frame), ["phone", "tasks"]);
    let phone = card(&frame, "phone");
    assert_eq!(phone.title.as_deref(), Some("Your phone"));
    let headline = text_of(&phone.items, "headline");
    assert_eq!(headline.text, "No phone is connected.");
    assert_eq!(headline.role, TextRole::Strong);
    let Item::Doc(help) = item(&phone.items, "help") else {
        panic!("the help is a list");
    };
    let Block::Bullets { entries } = &help.blocks[0] else {
        panic!("the help is a list with bullets");
    };
    assert_eq!(
        entries[0][0].text,
        "Connect the phone to this computer with a USB cable."
    );
    assert!(!has_item(&phone.items, "buttons"));

    let tasks = card(&frame, "tasks");
    assert_eq!(tasks.title.as_deref(), Some("What do you want to do?"));
    let list = list_of(&tasks.items, "tasks");
    assert_eq!(list.rows.len(), 5);
    let unlock = &list.rows[0];
    assert_eq!(unlock.id, "unlock-the-boot-loader");
    let title = text_of(&unlock.items, "title");
    assert_eq!(title.text, "Unlock the boot loader");
    assert!(title.help.is_some(), "the term of the task is explained");
    let status = text_of(&unlock.items, "status");
    assert_eq!(status.text, "Connect a phone first.");
    assert_eq!(status.role, TextRole::Hint);
    let open = button(&frame, "Unlock...");
    assert_eq!(open.role, ButtonRole::Main);
    assert_eq!(
        command_of(&open.action, None),
        Command::Navigate(Screen::UnlockAssistant)
    );
    assert_eq!(
        command_of(&button(&frame, "Switch to Advanced mode").action, None),
        Command::SetMode(UiMode::Advanced)
    );

    let frame = shown("home-phone");
    let phone = card(&frame, "phone");
    assert!(
        text_of(&phone.items, "headline")
            .text
            .contains("is connected")
    );
    assert!(has_item(&phone.items, "line-0"));
    assert!(!has_item(&phone.items, "help"));
    let list = list_of(&card(&frame, "tasks").items, "tasks");
    let status = text_of(&list.rows[0].items, "status");
    assert_eq!(status.tone, Tone::Good);
    assert!(status.text.starts_with("Can start now."));

    // Two phones: one button each.
    let frame = shown("home-two-phones");
    let phone = card(&frame, "phone");
    let Item::Buttons(row) = item(&phone.items, "buttons") else {
        panic!("the phones are buttons");
    };
    assert_eq!(row.buttons.len(), 2);
    assert_eq!(
        command_of(&row.buttons[1].action, None),
        Command::UsePhone("USB 2".to_owned())
    );

    // A phone whose boot loader only takes an image: what to do with it, and
    // the two ways on.
    let frame = shown("home-simple-io");
    let phone = card(&frame, "phone");
    let Item::Doc(help) = item(&phone.items, "help") else {
        panic!("the help is a list");
    };
    let Block::Bullets { entries } = &help.blocks[0] else {
        panic!("the help is a list with bullets");
    };
    assert_eq!(entries.len(), 2);
    assert!(entries[0][0].text.contains("use the Flash page"));
    assert_eq!(
        command_of(&button(&frame, "Flash page...").action, None),
        Command::Navigate(Screen::Flash)
    );
    let windows = button(&frame, "Start Windows");
    assert!(windows.enabled);
    assert_eq!(
        command_of(&windows.action, None),
        Command::Switch(Target::Mode(wpi_core::Mode::Normal))
    );
    let list = list_of(&card(&frame, "tasks").items, "tasks");
    let status = text_of(&list.rows[0].items, "status");
    assert_eq!(status.text, "Start Windows on the phone first.");
    assert_eq!(status.role, TextRole::Hint);
    assert!(
        text_of(&list.rows[2].items, "status")
            .text
            .starts_with("Can start now.")
    );

    // A phone that could not be opened: the reason, the help and a retry.
    let frame = shown("home-failed");
    assert!(says(
        &frame,
        "The reason: The phone did not answer in time."
    ));
    assert_eq!(
        command_of(&button(&frame, "Try again").action, None),
        Command::Refresh
    );

    // Advanced mode goes to the pages of the original.
    let frame = shown("home-advanced");
    assert_eq!(
        command_of(&button(&frame, "Phone info...").action, None),
        Command::Navigate(Screen::Info)
    );

    // While an operation runs the tasks say so.
    let frame = shown("operation-other-page");
    assert!(says(
        &frame,
        "Another task is running. Wait until it has ended."
    ));
}

#[test]
fn help_links_on_and_explains_the_terms() {
    let frame = shown("help");
    assert_eq!(card_ids(&frame), ["help", "glossary"]);
    assert_eq!(
        command_of(&button(&frame, "Getting started").action, None),
        Command::Navigate(Screen::GettingStarted)
    );
    assert_eq!(
        command_of(&button(&frame, "About this program").action, None),
        Command::Navigate(Screen::About)
    );
    let glossary = card(&frame, "glossary");
    assert_eq!(glossary.title.as_deref(), Some("Glossary"));
    assert_eq!(glossary.items.len(), crate::model::Term::ALL.len());
    for (item, term) in glossary.items.iter().zip(crate::model::Term::ALL) {
        let Item::Term(entry) = item else {
            panic!("the glossary holds terms");
        };
        assert_eq!(entry.name, term.name());
        assert_eq!(entry.explanation, term.explanation());
    }
}

#[test]
fn the_text_pages_keep_their_texts_and_links() {
    let frame = shown("getting-started");
    assert_eq!(frame.page.cards.len(), content::GETTING_STARTED.len());
    let Item::Doc(first) = &frame.page.cards[0].items[0] else {
        panic!("a text page holds texts");
    };
    assert_eq!(
        first.blocks[0],
        Block::Heading {
            text: "Getting started".to_owned()
        }
    );
    let links = actions(&frame);
    assert!(links.contains(&Action::command(Command::ShowDisclaimer)));
    assert!(
        links
            .iter()
            .any(|action| matches!(action, Action::OpenUrl { url } if url.starts_with("https://")))
    );
    // Bold, italic and fixed-width pieces are told apart.
    let mut styles = HashSet::new();
    for card in &frame.page.cards {
        for item in &card.items {
            let Item::Doc(doc) = item else { continue };
            for block in &doc.blocks {
                match block {
                    Block::Para { spans } => styles.extend(spans.iter().map(|span| span.style)),
                    Block::Bullets { entries } | Block::Numbered { entries } => {
                        styles.extend(entries.iter().flatten().map(|span| span.style));
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(styles.contains(&SpanStyle::Plain) && styles.contains(&SpanStyle::Bold));

    let about = shown("about");
    assert_eq!(card_ids(&about), ["about"]);
    assert_eq!(
        text_of(&card(&about, "about").items, "version").text,
        content::version()
    );
}

// ----------------------------------------------------------------------
// Info and Manual mode
// ----------------------------------------------------------------------

#[test]
fn info_shows_what_the_phone_tells_in_every_mode() {
    for name in [
        "info-normal",
        "info-label",
        "info-bootmgr",
        "info-flash",
        "info-phoneinfo",
        "info-massstorage",
    ] {
        let state = given(name);
        let page = state.info.clone().expect("the info was read");
        let frame = frame(&state);
        let sections: Vec<&Card> = frame
            .page
            .cards
            .iter()
            .filter(|card| card.id.starts_with("section-"))
            .collect();
        assert_eq!(sections.len(), page.sections.len(), "{name}");
        for (card, section) in sections.iter().zip(&page.sections) {
            assert_eq!(card.title.as_deref(), Some(section.title.as_str()));
            if !section.rows.is_empty() {
                let rows = rows_of(&card.items, "rows");
                assert_eq!(rows.rows.len(), section.rows.len());
                assert_eq!(rows.rows[0].label, section.rows[0].label);
                assert_eq!(rows.rows[0].value, section.rows[0].value);
            }
        }
        let read = button(&frame, "Read again");
        assert!(read.enabled);
        assert_eq!(command_of(&read.action, None), Command::Refresh);
        assert_eq!(
            has_button(&frame, "Save device logs..."),
            !page.log_files.is_empty(),
            "{name}"
        );
    }

    // The tones of the values travel as roles, not as colours.
    let tones: HashSet<Tone> = ["info-normal", "info-flash"]
        .into_iter()
        .flat_map(|name| {
            let frame = shown(name);
            items(&frame)
                .into_iter()
                .filter_map(|item| match item {
                    Item::Rows(rows) => Some(rows.rows.iter().map(|row| row.tone).collect()),
                    _ => None,
                })
                .collect::<Vec<Vec<Tone>>>()
        })
        .flatten()
        .collect();
    assert!(tones.contains(&Tone::Plain));
    assert!(tones.len() > 1, "some values stand out: {tones:?}");
}

#[test]
fn the_logs_of_the_phone_are_saved_to_a_folder_that_a_dialog_gives() {
    let name = [
        "info-normal",
        "info-label",
        "info-bootmgr",
        "info-flash",
        "info-phoneinfo",
        "info-massstorage",
    ]
    .into_iter()
    .find(|name| has_button(&shown(name), "Save device logs..."));
    let Some(name) = name else {
        // The simulated phone hands out no log files in any mode.
        return;
    };
    let frame = shown(name);
    let Action::PickFile { dialog, then } = &button(&frame, "Save device logs...").action else {
        panic!("the folder is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Folder);
    assert_eq!(dialog.title, "Select the folder for the device logs");
    assert_eq!(
        command_of(then, Some(Value::Path("logs".to_owned()))),
        Command::SaveDeviceLogs(PathBuf::from("logs"))
    );
}

#[test]
fn a_page_for_a_phone_says_what_is_wrong_while_none_is_used() {
    let frame = shown("info-no-phone");
    assert_eq!(card_ids(&frame), ["no-phone"]);
    assert_eq!(
        card(&frame, "no-phone").title.as_deref(),
        Some("No phone connected")
    );

    let frame = shown("info-two-phones");
    let choose = card(&frame, "choose-phone");
    assert_eq!(
        choose.title.as_deref(),
        Some("Several phones are connected")
    );
    let list = list_of(&choose.items, "phones");
    assert_eq!(list.rows.len(), 2);
    assert!(
        text_of(&list.rows[0].items, "phone")
            .text
            .ends_with("(socket USB 1)")
    );
    let Item::Buttons(row) = item(&list.rows[1].items, "use") else {
        panic!("a phone is chosen with a button");
    };
    assert_eq!(row.buttons[0].label, "Use this phone");
    assert_eq!(
        command_of(&row.buttons[0].action, None),
        Command::UsePhone("USB 2".to_owned())
    );

    let frame = shown("info-failed");
    let failed = card(&frame, "phone-failed");
    assert_eq!(
        failed.title.as_deref(),
        Some("The phone could not be opened")
    );
    let error = text_of(&failed.items, "error");
    assert_eq!(error.text, "The phone did not answer in time.");
    assert_eq!(error.tone, Tone::Bad);
    assert_eq!(
        command_of(&button(&frame, "Try again").action, None),
        Command::Refresh
    );

    let frame = shown("info-reading");
    let reading = progress_of(&card(&frame, "reading").items, "reading");
    assert_eq!(reading.fraction, None);
    assert_eq!(reading.label.as_deref(), Some("Reading the phone..."));

    // The same cards stand on Manual mode.
    let mut state = given("info-no-phone");
    state.command(Command::Navigate(Screen::ManualMode));
    assert_eq!(card_ids(&super::frame(&state)), ["no-phone"]);
}

#[test]
fn manual_mode_offers_the_modes_the_phone_can_go_to() {
    for name in [
        "manual-mode-normal",
        "manual-mode-label",
        "manual-mode-bootmgr",
        "manual-mode-flash",
        "manual-mode-phoneinfo",
        "manual-mode-massstorage",
    ] {
        let state = given(name);
        let screen = state.mode_screen().expect("a phone is connected");
        let frame = frame(&state);
        assert_eq!(frame.page.cards[0].id, "manual-mode");
        assert!(
            text_of(&frame.page.cards[0].items, "mode")
                .text
                .starts_with("The phone is in ")
        );
        for choice in &screen.choices {
            let switch = button(&frame, choice.title);
            assert_eq!(switch.role, ButtonRole::Main);
            assert!(switch.enabled);
            assert_eq!(
                command_of(&switch.action, None),
                Command::Switch(choice.target)
            );
            assert!(says(&frame, &choice.description));
        }
        assert_eq!(
            has_item(&frame.page.cards[0].items, "no-choices"),
            screen.no_choices.is_some()
        );
        let offers_label = screen
            .choices
            .iter()
            .any(|choice| choice.target == Target::Mode(wpi_core::Mode::Label));
        assert_eq!(
            card_ids(&frame).contains(&"test-mode-package"),
            offers_label,
            "{name}"
        );
        assert_eq!(
            card_ids(&frame).contains(&"warnings"),
            !screen.warnings.is_empty()
        );
        if let Some((label, text)) = screen.warnings.first() {
            let Item::Note(note) = &card(&frame, "warnings").items[0] else {
                panic!("a warning is a note");
            };
            assert_eq!((note.label.as_str(), note.text.as_str()), (*label, *text));
            assert_eq!(note.tone, Tone::Bad);
        }
    }

    // The package for label mode: chosen with a dialog, taken back with
    // Clear.
    let mut state = given("manual-mode-normal");
    let frame = super::frame(&state);
    let package = file_of(&card(&frame, "test-mode-package").items, "package");
    assert_eq!(package.path, None);
    assert_eq!(package.clear, None);
    let Action::PickFile { dialog, then } = &package.buttons[0].action else {
        panic!("the package is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Open);
    assert_eq!(dialog.filters[0].extensions, ["secwim"]);
    assert_eq!(dialog.filters[1].extensions, ["*"]);
    state.command(command_of(
        then,
        Some(Value::Path("label.secwim".to_owned())),
    ));
    let frame = super::frame(&state);
    let package = file_of(&card(&frame, "test-mode-package").items, "package");
    assert_eq!(package.path.as_deref(), Some("label.secwim"));
    let clear = package
        .clear
        .as_ref()
        .expect("the choice can be taken back");
    state.command(command_of(&clear.action, None));
    assert_eq!(state.test_mode_package, None);

    // While an operation runs nothing can be switched.
    let frame = shown("operation-reset");
    let screen = state_screen_choices("operation-reset");
    assert!(!screen.is_empty());
    for title in screen {
        assert!(!button(&frame, title).enabled);
    }
}

fn state_screen_choices(name: &str) -> Vec<&'static str> {
    given(name)
        .mode_screen()
        .map(|screen| screen.choices.iter().map(|choice| choice.title).collect())
        .unwrap_or_default()
}

// ----------------------------------------------------------------------
// Flash, Dump, Backup
// ----------------------------------------------------------------------

#[test]
fn the_flash_page_follows_the_image_and_the_phone() {
    // Nothing chosen, no phone.
    let frame = shown("flash");
    assert_eq!(
        card_ids(&frame),
        ["flash", "custom-rom", "flash-partitions", "flash-mmos"]
    );
    let flash = card(&frame, "flash");
    assert_eq!(flash.title.as_deref(), Some("Flash original FFU"));
    let image = file_of(&flash.items, "image");
    let Action::PickFile { dialog, then } = &image.buttons[0].action else {
        panic!("the image is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Open);
    assert_eq!(dialog.title, "Select the FFU-file");
    assert_eq!(dialog.filters[0].name, "FFU image");
    assert_eq!(dialog.filters[0].extensions, ["ffu"]);
    assert_eq!(dialog.filters[1].name, "All files");
    assert_eq!(**then, Action::input(Input::FlashImage));
    let start = button(&frame, "Flash FFU image");
    assert!(!start.enabled);
    assert_eq!(start.role, ButtonRole::Main);
    assert!(start.why_disabled.is_some());
    assert!(!has_item(&flash.items, "anyway"));

    // The image is being read.
    let frame = shown("flash-reading");
    let reading = progress_of(&card(&frame, "flash").items, "image-reading");
    assert_eq!(reading.fraction, None);
    assert!(reading.label.as_deref().unwrap().starts_with("Reading "));

    // It is no image.
    let frame = shown("flash-not-an-image");
    let flash = card(&frame, "flash");
    assert_eq!(
        text_of(&flash.items, "image-path").role,
        TextRole::Monospace
    );
    assert_eq!(text_of(&flash.items, "image-error").tone, Tone::Bad);
    assert!(!button(&frame, "Flash FFU image").enabled);

    // It fits the phone.
    let frame = shown("flash-ready");
    let flash = card(&frame, "flash");
    let summary = rows_of(&flash.items, "image-summary");
    assert!(value(summary, "File").ends_with(".ffu"));
    assert_eq!(value(summary, "Platform"), crate::demo::DEMO_PLATFORM);
    assert_eq!(value(summary, "Firmware version"), "3058.50000.1425.0005");
    assert_eq!(
        value(summary, "Partitions"),
        "4 in the image, 5 in the partition table"
    );
    let start = button(&frame, "Flash FFU image");
    assert!(start.enabled);
    assert_eq!(start.why_disabled, None);
    assert_eq!(command_of(&start.action, None), Command::StartFlash);

    // It is made for another phone: a warning, and a box to go on anyway.
    let frame = shown("flash-other-platform");
    let flash = card(&frame, "flash");
    assert_eq!(text_of(&flash.items, "warning-0").tone, Tone::Warning);
    let anyway = check_of(&flash.items, "anyway");
    assert_eq!(anyway.label, "Flash anyway");
    assert!(!anyway.checked);
    assert!(!button(&frame, "Flash FFU image").enabled);
    assert_eq!(
        command_of(&anyway.action, Some(Value::Flag(true))),
        Command::SetFlashAnyway(true)
    );
    let frame = shown("flash-anyway");
    assert!(check_of(&card(&frame, "flash").items, "anyway").checked);
    assert!(button(&frame, "Flash FFU image").enabled);
}

/// The scene `name` with its phone in `mode`.
fn with_phone_in(name: &str, mode: wpi_core::Mode) -> AppState {
    let mut state = given(name);
    let crate::model::Connection::Connected { mode: current, .. } = &mut state.connection else {
        panic!("the scene {name} has no phone");
    };
    *current = mode;
    state
}

#[test]
fn a_page_says_when_the_phone_cannot_go_to_the_mode_it_starts_in() {
    use wpi_core::Mode;
    for mode in [Mode::SimpleIo, Mode::Ufp] {
        // The custom flashes start in flash mode.
        let state = with_phone_in("flash-ready", mode);
        let no_way = state.no_way_to(Mode::Flash).expect("there is no way");
        let frame = frame(&state);
        let rom = card(&frame, "custom-rom");
        assert_eq!(text_of(&rom.items, "phone-line").text, no_way);
        // It is said once, by the line about the phone.
        let said = rom
            .items
            .iter()
            .filter(|item| matches!(item, Item::Text(text) if text.text == no_way))
            .count();
        assert_eq!(said, 1, "{mode:?}");
        assert!(!button(&frame, "Flash custom ROM").enabled);
        assert!(!button(&frame, "Flash partitions").enabled);
        // The original image is taken where the phone is.
        assert!(button(&frame, "Flash FFU image").enabled, "{mode:?}");

        // So do the unlock and the look at the phone before it.
        let state = with_phone_in("unlock-spec-b", mode);
        let frame = super::frame(&state);
        let read = button(&frame, "Read again");
        assert!(!read.enabled);
        assert_eq!(read.why_disabled.as_deref(), Some(no_way.as_str()));
        let unlock = button(&frame, "Unlock");
        assert!(!unlock.enabled);
        assert_eq!(unlock.why_disabled.as_deref(), Some(no_way.as_str()));

        let state = with_phone_in("unlock-unread", mode);
        let frame = super::frame(&state);
        assert!(!button(&frame, "Read the phone").enabled);
        let info = card(&frame, "general-info");
        assert_eq!(text_of(&info.items, "no-way").text, no_way);

        // A backup starts in mass storage mode, which the phone is sent to.
        assert_eq!(state.no_way_to(Mode::MassStorage), None, "{mode:?}");
    }

    // The partition table is read in the boot manager, which only the
    // flashing platform leads to.
    let mut state = with_phone_in("backup-files", Mode::SimpleIo);
    let no_way = state.no_way_to(Mode::BootManager).expect("there is no way");
    let frame = super::frame(&state);
    let table = card(&frame, "partition-table");
    assert_eq!(text_of(&table.items, "phone-line").text, no_way);
    let save = button(&frame, "Save partition table");
    assert!(!save.enabled);
    assert_eq!(save.why_disabled.as_deref(), Some(no_way.as_str()));
    assert_eq!(state.command(Command::StartBackup), None);
    let mut state = with_phone_in("backup-files", Mode::Ufp);
    assert!(button(&super::frame(&state), "Save partition table").enabled);
    assert!(matches!(
        state.command(Command::StartBackup),
        Some(crate::model::Request::BackupPartitionTable { .. })
    ));
    // A phone that has a way is switched, as the original says.
    let state = with_phone_in("flash-ready", wpi_core::Mode::Normal);
    assert_eq!(state.no_way_to(wpi_core::Mode::Flash), None);
    let frame = super::frame(&state);
    let line = &text_of(&card(&frame, "custom-rom").items, "phone-line").text;
    assert!(line.starts_with("When you continue, the phone will be switched to Flash mode"));
    // And one in emergency mode is left to the operation, which may take it
    // where it is.
    let state = with_phone_in("unlock-spec-b", wpi_core::Mode::QualcommDownload);
    assert_eq!(state.no_way_to(wpi_core::Mode::Flash), None);
}

#[test]
fn the_custom_flashes_take_their_files() {
    let mut state = given("flash");
    let frame = frame(&state);
    let rom = card(&frame, "custom-rom");
    assert_eq!(rom.title.as_deref(), Some("Flash Custom ROM"));
    let Item::Note(note) = item(&rom.items, "note") else {
        panic!("the note is a note");
    };
    assert_eq!(note.label, "NOTE:");
    assert_eq!(note.tone, Tone::Plain);
    let start = button(&frame, "Flash custom ROM");
    assert!(!start.enabled);
    assert_eq!(
        text_of(&card(&frame, "flash-mmos").items, "text").role,
        TextRole::Hint
    );

    let parts = card(&frame, "flash-partitions");
    let efiesp = file_of(&parts.items, "efiesp");
    assert_eq!(
        efiesp.buttons[0].label,
        "Select the source-file to flash to the EFIESP partition..."
    );
    let Action::PickFile { then, .. } = &efiesp.buttons[0].action else {
        panic!("the file is asked for with a dialog");
    };
    state.command(command_of(then, Some(Value::Path("efiesp.bin".to_owned()))));
    let frame = super::frame(&state);
    let efiesp = file_of(&card(&frame, "flash-partitions").items, "efiesp");
    assert_eq!(efiesp.path.as_deref(), Some("efiesp.bin"));
    assert_eq!(
        efiesp.clear.as_ref().map(|clear| clear.label.as_str()),
        Some("Clear")
    );
    // The other rows have nothing to take back.
    assert_eq!(
        file_of(&card(&frame, "flash-partitions").items, "main_os").clear,
        None
    );
}

#[test]
fn the_dump_page_lists_the_partitions_of_the_image() {
    let frame = shown("dump");
    let dump = card(&frame, "dump");
    assert!(!has_item(&dump.items, "partitions"));
    assert!(!button(&frame, "Dump partitions").enabled);
    assert_eq!(file_of(&dump.items, "folder").path, None);

    let frame = shown("dump-image");
    let dump = card(&frame, "dump");
    assert_eq!(
        text_of(&dump.items, "partitions-title").role,
        TextRole::Strong
    );
    let list = list_of(&dump.items, "partitions");
    // Only the partitions that the image holds.
    let ids: Vec<&str> = list.rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["sbl1", "uefi", "efiesp", "mainos"]);
    let uefi = check_of(&list.rows[1].items, "include");
    assert_eq!(uefi.label, "UEFI (2 MB)");
    assert!(!uefi.checked);
    assert_eq!(
        command_of(&uefi.action, Some(Value::Flag(true))),
        Command::SetDumpPartition("UEFI".to_owned(), true)
    );
    assert!(check_of(&list.rows[2].items, "include").checked);
    let compress = check_of(&dump.items, "compress");
    assert!(compress.checked);
    assert_eq!(
        command_of(&compress.action, Some(Value::Flag(false))),
        Command::SetDumpCompress(false)
    );
    let folder = file_of(&dump.items, "folder");
    assert_eq!(folder.path.as_deref(), Some(r"C:\Dumps"));
    let Action::PickFile { dialog, then } = &folder.buttons[0].action else {
        panic!("the folder is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Folder);
    assert!(dialog.filters.is_empty());
    assert_eq!(**then, Action::input(Input::DumpFolder));
    let start = button(&frame, "Dump partitions");
    assert!(start.enabled);
    assert_eq!(command_of(&start.action, None), Command::StartDump);
}

#[test]
fn the_backup_page_takes_its_files_and_waits_for_a_phone() {
    let frame = shown("backup");
    assert_eq!(
        card_ids(&frame),
        [
            "partition-table",
            "backup-archive",
            "backup-files",
            "backup-provisioning"
        ]
    );
    let table = card(&frame, "partition-table");
    assert_eq!(text_of(&table.items, "phone-line").text, CONNECT_FIRST);
    let start = button(&frame, "Save partition table");
    assert!(!start.enabled);
    assert_eq!(start.why_disabled.as_deref(), Some(CONNECT_FIRST));
    let Action::PickFile { dialog, then } = &file_of(&table.items, "file").buttons[0].action else {
        panic!("the file is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Save);
    assert_eq!(dialog.file_name.as_deref(), Some("Partitions.xml"));
    assert_eq!(dialog.filters.len(), 1);
    assert_eq!(dialog.filters[0].extensions, ["xml"]);
    assert_eq!(**then, Action::input(Input::BackupFile));
    // Three more backups, each with its own start.
    let starts: Vec<&Button> = buttons_of(&frame)
        .into_iter()
        .filter(|button| button.label == "Backup phone")
        .collect();
    assert_eq!(starts.len(), 3);
    assert!(starts.iter().all(|start| !start.enabled));
    // The first thing that is missing is the reason on the button.
    assert_eq!(
        starts[0].why_disabled,
        given("backup")
            .backup_readiness(crate::model::BackupKind::Archive)
            .blockers
            .first()
            .cloned()
    );
    assert!(starts[0].why_disabled.is_some());

    let frame = shown("backup-files");
    let table = card(&frame, "partition-table");
    assert_eq!(
        file_of(&table.items, "file").path.as_deref(),
        Some(r"C:\Backups\Partitions.xml")
    );
    assert_eq!(
        text_of(&table.items, "phone-line").text,
        "When you continue, the partition table will be read from the phone."
    );
    assert!(button(&frame, "Save partition table").enabled);
    let archive = card(&frame, "backup-archive");
    assert_eq!(
        file_of(&archive.items, "archive").path.as_deref(),
        Some(r"C:\Backups\Backup.zip")
    );
    let files = card(&frame, "backup-files");
    let efiesp = file_of(&files.items, "efiesp");
    assert_eq!(efiesp.path.as_deref(), Some(r"C:\Backups\EFIESP.bin"));
    assert!(efiesp.clear.is_some());
    assert_eq!(file_of(&files.items, "data").path, None);
    // What has to be known before the start is a warning in the card.
    assert_eq!(text_of(&archive.items, "note-0").tone, Tone::Warning);
    assert!(has_item(&archive.items, "phone-line"));
}

// ----------------------------------------------------------------------
// The pages of the unlock
// ----------------------------------------------------------------------

#[test]
fn the_unlock_page_reads_the_phone_first() {
    let frame = shown("unlock-no-phone");
    assert_eq!(
        card_ids(&frame),
        ["assistant-link", "general-info", "images"]
    );
    let link = button(&frame, "Open the step-by-step assistant");
    assert_eq!(link.role, ButtonRole::Link);
    assert_eq!(
        command_of(&link.action, None),
        Command::Navigate(Screen::UnlockAssistant)
    );
    let info = card(&frame, "general-info");
    assert_eq!(text_of(&info.items, "connect").text, CONNECT_FIRST);
    let read = button(&frame, "Read the phone");
    assert!(!read.enabled);
    assert_eq!(read.why_disabled.as_deref(), Some(CONNECT_FIRST));

    let frame = shown("unlock-unread");
    assert!(!has_item(&card(&frame, "general-info").items, "connect"));
    let read = button(&frame, "Read the phone");
    assert!(read.enabled);
    assert_eq!(read.role, ButtonRole::Main);
    assert_eq!(
        command_of(&read.action, None),
        Command::Page(PageCommand::ReadPhone)
    );
}

#[test]
fn the_unlock_page_asks_for_what_the_bootloader_needs() {
    // Spec B, with everything in the repository.
    let frame = shown("unlock-spec-b");
    assert_eq!(
        card_ids(&frame),
        ["assistant-link", "general-info", "unlock", "images"]
    );
    let facts = rows_of(&card(&frame, "general-info").items, "facts");
    assert_eq!(value(facts, "Bootloader"), "Spec B (SecureBoot Unlock V2)");
    assert_eq!(value(facts, "Unlocked before"), "No");
    let hash = facts
        .rows
        .iter()
        .find(|row| row.label == "Root Key Hash")
        .unwrap();
    assert!(hash.monospace);
    assert_eq!(hash.id, "root-key-hash");
    assert!(button(&frame, "Read again").enabled);

    let unlock = card(&frame, "unlock");
    assert_eq!(unlock.title.as_deref(), Some("SecureBoot Unlock V2"));
    assert_eq!(text_of(&unlock.items, "text").text, content::UNLOCK_V2);
    let Item::Note(warning) = item(&unlock.items, "warning-0") else {
        panic!("a warning is a note");
    };
    assert_eq!(warning.label, "Warning:");
    let profile = file_of(&unlock.items, "profile");
    assert_eq!(
        profile.path.as_deref(),
        Some(r"C:\Firmware\RM976_3058.50000.ffu")
    );
    assert_eq!(profile.clear, None);
    assert_eq!(
        text_of(&unlock.items, "profile-source").text,
        "Found on this computer."
    );
    let find = button(&frame, "Find and download one from LumiaDB...");
    assert_eq!(find.role, ButtonRole::Link);
    assert_eq!(
        command_of(&find.action, None),
        Command::Page(PageCommand::DownloadStockFfu)
    );
    assert_eq!(
        file_of(&unlock.items, "programmer").path.as_deref(),
        Some(r"C:\Firmware\RM976_ede.hex")
    );
    assert!(!has_item(&unlock.items, "loaders"));
    assert!(has_item(&unlock.items, "mounted"));
    let start = button(&frame, "Unlock");
    assert_eq!(start.role, ButtonRole::Main);
    assert_eq!(
        start.enabled,
        given("unlock-spec-b").unlock_readiness(false).ready()
    );
    assert_eq!(
        command_of(&start.action, None),
        Command::Page(PageCommand::StartUnlock)
    );

    // Nothing in the repository: the files are missing, and the start says
    // why it does not work.
    let state = given("unlock-spec-b-nothing");
    let readiness = state.unlock_readiness(false);
    let frame = super::frame(&state);
    let unlock = card(&frame, "unlock");
    assert_eq!(file_of(&unlock.items, "profile").path, None);
    assert!(!has_item(&unlock.items, "profile-source"));
    let start = button(&frame, "Unlock");
    assert!(!start.enabled);
    assert_eq!(start.why_disabled, readiness.blockers.first().cloned());
    assert!(says(&frame, &readiness.blockers[0]));

    // Spec A: loaders and an optional SBL3 in place of the programmer.
    let frame = shown("unlock-spec-a");
    let unlock = card(&frame, "unlock");
    assert_eq!(unlock.title.as_deref(), Some("SecureBoot Unlock V1"));
    assert!(!has_item(&unlock.items, "programmer"));
    assert_eq!(
        file_of(&unlock.items, "loaders").path.as_deref(),
        Some(r"C:\Firmware\Loaders")
    );
    let sbl3 = file_of(&unlock.items, "sbl3");
    assert!(sbl3.path.is_some());
    assert_eq!(
        command_of(&sbl3.clear.as_ref().unwrap().action, None),
        Command::Page(PageCommand::ChooseSbl3(None))
    );
    let mounted = file_of(&unlock.items, "mounted");
    assert_eq!(mounted.path.as_deref(), Some(r"E:\"));
    let Action::PickFile { dialog, .. } = &mounted.buttons[0].action else {
        panic!("the folder is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Folder);
}

#[test]
fn the_images_card_takes_a_file_or_a_mounted_folder() {
    let frame = shown("unlock-unread");
    let images = card(&frame, "images");
    assert_eq!(
        images.title.as_deref(),
        Some("Unlock the bootloader on ROM images")
    );
    let efiesp = file_of(&images.items, "efiesp");
    assert_eq!(efiesp.label.as_deref(), Some("EFIESP"));
    let labels: Vec<&str> = efiesp
        .buttons
        .iter()
        .map(|button| button.label.as_str())
        .collect();
    assert_eq!(labels, ["Image file...", "Mounted folder..."]);
    let modes: Vec<DialogMode> = efiesp
        .buttons
        .iter()
        .map(|button| match &button.action {
            Action::PickFile { dialog, .. } => dialog.mode,
            other => panic!("not a dialog: {other:?}"),
        })
        .collect();
    assert_eq!(modes, [DialogMode::Open, DialogMode::Folder]);
    assert!(!button(&frame, "Unlock images").enabled);

    let frame = shown("root-enable-images");
    let images = card(&frame, "images");
    assert_eq!(
        images.title.as_deref(),
        Some("Enable Root Access on ROM images")
    );
    let efiesp = file_of(&images.items, "efiesp");
    assert_eq!(efiesp.path.as_deref(), Some(r"C:\Dumps\EFIESP.bin"));
    assert_eq!(
        command_of(&efiesp.clear.as_ref().unwrap().action, None),
        Command::Page(PageCommand::ChooseImage(
            crate::model::ImageCard::Root,
            crate::model::ImageFile::Efiesp,
            None
        ))
    );
    assert_eq!(file_of(&images.items, "main_os").clear, None);
    assert_eq!(
        button(&frame, "Unlock images").enabled,
        given("root-enable-images")
            .image_readiness(crate::model::ImageCard::Root)
            .ready()
    );
}

#[test]
fn root_access_on_images_takes_no_donor_and_leaves_the_bcd_alone() {
    use crate::model::{ImageCard, ImageFile};

    let asked = |card_of: ImageCard| {
        let mut state = given("root-enable-images");
        for (file, path) in [
            (ImageFile::Efiesp, "EFIESP.bin"),
            (ImageFile::MainOs, "MainOS.bin"),
        ] {
            state.command(Command::Page(PageCommand::ChooseImage(
                card_of,
                file,
                Some(path.into()),
            )));
        }
        state.command(Command::Page(PageCommand::StartImages(card_of)));
        state.confirmation.expect("the change asks first").lines
    };
    let root = asked(ImageCard::Root).join(" ");
    assert!(root.contains("SecureBootHack-V1-EFIESP"), "{root}");
    assert!(!root.contains("BCD"), "{root}");
    let unlock = asked(ImageCard::Unlock).join(" ");
    assert!(unlock.contains("nointegritychecks in its BCD"), "{unlock}");

    let donor = |scene: &str| has_item(&card(&shown(scene), "images").items, "donor");
    assert!(!donor("root-enable-images"));
    assert!(donor("unlock-unread"));
}

#[test]
fn the_restore_and_root_pages_have_their_own_words() {
    let frame = shown("restore-unread");
    assert_eq!(card_ids(&frame), ["assistant-link", "general-info"]);
    assert_eq!(
        command_of(
            &button(&frame, "Open the step-by-step assistant").action,
            None
        ),
        Command::Navigate(Screen::RestoreAssistant)
    );

    let frame = shown("restore-spec-b");
    let restore = card(&frame, "restore");
    assert_eq!(restore.title.as_deref(), Some("Resources for boot restore"));
    let second = text_of(&restore.items, "secure-boot-title");
    assert_eq!(second.text, "Restore SecureBoot");
    assert_eq!(second.role, TextRole::Title);
    assert!(!has_item(&restore.items, "profile-missing"));
    assert!(!has_item(&restore.items, "loaders"));
    assert_eq!(
        command_of(&button(&frame, "Continue").action, None),
        Command::Page(PageCommand::StartRestore)
    );

    let frame = shown("restore-spec-a-nothing");
    let restore = card(&frame, "restore");
    assert!(!has_item(&restore.items, "secure-boot-title"));
    let Item::Note(missing) = item(&restore.items, "profile-missing") else {
        panic!("the missing profile is a note");
    };
    assert_eq!(missing.label, "WARNING:");
    assert!(has_item(&restore.items, "loaders"));
    assert!(!button(&frame, "Continue").enabled);

    let frame = shown("root-enable");
    assert_eq!(card_ids(&frame), ["root", "images"]);
    assert_eq!(
        card(&frame, "root").title.as_deref(),
        Some("Enable Root Access directly on phone")
    );
    let start = button(&frame, "Unlock phone");
    assert!(start.enabled);
    assert_eq!(
        command_of(&start.action, None),
        Command::Page(PageCommand::EnableRoot)
    );

    let frame = shown("root-disable");
    assert_eq!(card_ids(&frame), ["root"]);
    let Item::Note(warning) = item(&card(&frame, "root").items, "warning") else {
        panic!("the warning is a note");
    };
    assert_eq!(warning.text, content::UNDO_ROOT_WARNING);
    assert_eq!(
        command_of(&button(&frame, "Disable Root Access").action, None),
        Command::Page(PageCommand::DisableRoot)
    );
}

// ----------------------------------------------------------------------
// Download
// ----------------------------------------------------------------------

#[test]
fn the_download_page_takes_the_phone_to_look_up() {
    let mut state = given("download");
    let frame = frame(&state);
    assert_eq!(card_ids(&frame), ["search", "repository", "sharing"]);
    let search = card(&frame, "search");
    assert_eq!(search.title.as_deref(), Some("Download"));
    let Item::Field(product_type) = item(&search.items, "product-type") else {
        panic!("the product type is a field");
    };
    assert_eq!(product_type.label, "Product type");
    assert_eq!(product_type.placeholder.as_deref(), Some("RM-1077"));
    assert_eq!(product_type.text, "");
    assert!(product_type.enabled);
    let Item::Field(product_code) = item(&search.items, "product-code") else {
        panic!("the product code is a field");
    };
    assert_eq!(product_code.placeholder.as_deref(), Some("059X159"));
    state.command(command_of(
        &product_type.action,
        Some(Value::Text("RM-976".to_owned())),
    ));
    state.command(command_of(
        &product_code.action,
        Some(Value::Text("059W2C4".to_owned())),
    ));
    assert_eq!(state.lumiadb.product_type, "RM-976");
    assert_eq!(state.lumiadb.product_code, "059W2C4");

    let partial = check_of(&search.items, "partial");
    assert_eq!(
        partial.label,
        "Download only the needed part of an FFU-file"
    );
    assert_eq!(partial.checked, state.lumiadb.partial);
    state.command(command_of(
        &partial.action,
        Some(Value::Flag(!partial.checked)),
    ));
    assert_eq!(
        check_of(&card(&super::frame(&state), "search").items, "partial").checked,
        !partial.checked
    );

    let folder = file_of(&search.items, "folder");
    assert_eq!(folder.label.as_deref(), Some("Download folder:"));
    assert_eq!(folder.path.as_deref(), Some(r"C:\Firmware"));
    assert_eq!(folder.buttons[0].label, "Choose another folder...");
    let Action::PickFile { dialog, then } = &folder.buttons[0].action else {
        panic!("the folder is asked for with a dialog");
    };
    assert_eq!(dialog.mode, DialogMode::Folder);
    assert_eq!(
        command_of(then, Some(Value::Path("downloads".to_owned()))),
        Command::Page(PageCommand::Lumiadb(LumiadbCommand::ChooseFolder(
            PathBuf::from("downloads")
        )))
    );

    assert_eq!(
        command_of(&button(&frame, "Search").action, None),
        Command::Page(PageCommand::Lumiadb(LumiadbCommand::Search))
    );
    let all = button(&frame, "Download all");
    assert_eq!(all.role, ButtonRole::Main);
    assert!(all.enabled);

    // While the search runs both buttons wait, and the status is busy.
    let frame = shown("download-searching");
    assert!(!button(&frame, "Search").enabled);
    assert!(!button(&frame, "Download all").enabled);
    let status = progress_of(&card(&frame, "search").items, "status");
    assert_eq!(status.fraction, None);
    assert!(status.label.is_some());
    // The fields took what the phone told.
    let Item::Field(product_type) = item(&card(&frame, "search").items, "product-type") else {
        panic!("the product type is a field");
    };
    assert_eq!(
        product_type.text,
        state_named_product_type("download-searching")
    );
}

fn state_named_product_type(name: &str) -> String {
    given(name).lumiadb.product_type
}

#[test]
fn sharing_flashing_results_is_on_until_it_is_unticked() {
    let mut state = given("download");
    let sharing = card(&frame(&state), "sharing").clone();
    assert_eq!(sharing.title.as_deref(), Some("Shared flashing profiles"));
    let share = check_of(&sharing.items, "share");
    // Not answered yet counts as yes.
    assert!(share.checked);
    assert!(
        text_of(&sharing.items, "share-hint")
            .text
            .contains("This is on by default; untick it and no results are sent.")
    );
    assert!(has_item(&sharing.items, "share-details"));

    // The choice goes to the downloads, which store it.
    let unticked = command_of(&share.action, Some(Value::Flag(false)));
    assert_eq!(
        unticked,
        Command::Page(PageCommand::Lumiadb(LumiadbCommand::SetShare(false)))
    );
    assert_eq!(
        state.command(unticked),
        Some(crate::model::Request::Lumiadb(
            crate::model::download::LumiadbRequest::SetShare(false)
        ))
    );
    assert!(!check_of(&card(&frame(&state), "sharing").items, "share").checked);

    // What is stored is what is shown, also when a choice was not saved.
    state
        .lumiadb
        .apply(crate::model::download::LumiadbEvent::Share(true));
    assert!(check_of(&card(&frame(&state), "sharing").items, "share").checked);
}

#[test]
fn the_search_results_are_ticked_and_downloaded() {
    let mut state = given("download-results");
    let frame = frame(&state);
    assert_eq!(
        card_ids(&frame),
        ["search", "results", "repository", "sharing"]
    );
    let results = card(&frame, "results");
    assert_eq!(results.title.as_deref(), Some("Search results"));
    assert_eq!(
        text_of(&results.items, "ffu-title").text,
        "FFU-files, newest first"
    );
    let ffus = list_of(&results.items, "ffu");
    let found: Vec<&crate::model::FoundRow> = state
        .lumiadb
        .found
        .iter()
        .filter(|row| row.file.kind == wpi_lumiadb::search::FoundKind::Ffu)
        .collect();
    assert_eq!(ffus.rows.len(), found.len());
    let first = check_of(&ffus.rows[0].items, "select");
    assert_eq!(first.label, found[0].file.name);
    assert!(first.checked, "the scene ticked the first file");
    assert_eq!(text_of(&ffus.rows[0].items, "size").role, TextRole::Hint);
    assert!(has_item(&results.items, "emergency"));
    assert!(button(&frame, "Download selected").enabled);

    // Untick it: nothing is selected, and the button waits.
    state.command(command_of(&first.action, Some(Value::Flag(false))));
    let frame = super::frame(&state);
    let ffus = list_of(&card(&frame, "results").items, "ffu");
    assert!(!check_of(&ffus.rows[0].items, "select").checked);
    assert!(!button(&frame, "Download selected").enabled);

    // Each box names its own place in what was found.
    let emergency = list_of(&card(&frame, "results").items, "emergency");
    let tick = check_of(&emergency.rows[0].items, "select");
    state.command(command_of(&tick.action, Some(Value::Flag(true))));
    let ticked: Vec<&str> = state
        .lumiadb
        .found
        .iter()
        .filter(|row| row.selected)
        .map(|row| row.file.name.as_str())
        .collect();
    assert_eq!(ticked, [tick.label.as_str()]);
}

#[test]
fn the_downloads_show_their_state_and_their_buttons() {
    let frame = shown("download-running");
    assert_eq!(
        card_ids(&frame),
        ["search", "results", "downloads", "repository", "sharing"]
    );
    let downloads = card(&frame, "downloads");
    let list = list_of(&downloads.items, "downloads");
    let ids: Vec<&str> = list.rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["1", "2", "3", "4", "5"]);

    // Done: what was done with the file, and nothing to click.
    let done = &list.rows[0];
    assert_eq!(text_of(&done.items, "name").text, "RM-976.zip");
    assert_eq!(text_of(&done.items, "state").text, "Done");
    assert_eq!(
        text_of(&done.items, "said").text,
        "Added emergency files for 1 product type."
    );
    assert!(!has_item(&done.items, "buttons"));

    // On its way: the part that is there, the speed, and Stop.
    let running = &list.rows[1];
    let progress = progress_of(&running.items, "progress");
    assert_eq!(progress.fraction, Some(0.42));
    assert_eq!(progress.label.as_deref(), Some("Downloading"));
    assert!(progress.detail.as_deref().unwrap().contains("MB"));
    let Item::Buttons(row) = item(&running.items, "buttons") else {
        panic!("a download has buttons");
    };
    assert_eq!(row.buttons[0].label, "Stop");
    assert_eq!(
        command_of(&row.buttons[0].action, None),
        Command::Page(PageCommand::Lumiadb(LumiadbCommand::Stop(2)))
    );

    // Without a total it only runs.
    let unknown = &list.rows[2];
    assert_eq!(
        text_of(&unknown.items, "partial").text,
        "(needed part only)"
    );
    assert_eq!(progress_of(&unknown.items, "progress").fraction, None);

    // Being checked.
    let checking = progress_of(&list.rows[3].items, "progress");
    assert_eq!(checking.fraction, Some(0.75));
    assert_eq!(checking.label.as_deref(), Some("Checking"));

    // Waiting for its turn: a word, and Stop to take it off the list.
    let waiting = &list.rows[4];
    assert_eq!(text_of(&waiting.items, "state").text, "Waiting");
    assert!(!has_item(&waiting.items, "progress"));
    assert!(has_item(&waiting.items, "buttons"));
    assert!(has_button(&frame, "Clear finished"));

    // Failed, stopped, and one that is being stopped.
    let frame = shown("download-failed");
    let list = list_of(&card(&frame, "downloads").items, "downloads");
    let failed = &list.rows[0];
    let word = text_of(&failed.items, "state");
    assert_eq!((word.text.as_str(), word.tone), ("Failed", Tone::Bad));
    assert!(
        text_of(&failed.items, "said")
            .text
            .starts_with("The connection to the server was lost.")
    );
    let Item::Buttons(row) = item(&failed.items, "buttons") else {
        panic!("a download has buttons");
    };
    assert_eq!(row.buttons[0].label, "Start again");
    assert_eq!(
        command_of(&row.buttons[0].action, None),
        Command::Page(PageCommand::Lumiadb(LumiadbCommand::Restart(1)))
    );
    let stopped = &list.rows[1];
    assert_eq!(
        text_of(&stopped.items, "said").text,
        "What arrived is kept in the download folder."
    );
    let Item::Buttons(row) = item(&list.rows[2].items, "buttons") else {
        panic!("a download has buttons");
    };
    assert_eq!(row.buttons[0].label, "Stopping...");
    assert_eq!(row.buttons[0].id, "stop");
    assert!(!row.buttons[0].enabled);
    assert_eq!(
        has_button(&frame, "Clear finished"),
        given("download-failed").lumiadb.any_finished()
    );
}

#[test]
fn the_repository_lists_its_files_with_a_way_to_remove_them() {
    let frame = shown("download-opening");
    let repository = card(&frame, "repository");
    assert_eq!(
        progress_of(&repository.items, "reading").label.as_deref(),
        Some("Reading the repository...")
    );

    let frame = shown("download");
    let repository = card(&frame, "repository");
    assert_eq!(
        text_of(&repository.items, "kept").text,
        "Kept in memory for this run only."
    );
    assert_eq!(text_of(&repository.items, "ffus-none").text, "None.");
    let Action::PickFile { dialog, then } = &button(&frame, "Add existing FFU-file...").action
    else {
        panic!("the file is asked for with a dialog");
    };
    assert_eq!(dialog.title, "Add existing FFU-file");
    assert_eq!(
        command_of(then, Some(Value::Path("a.ffu".to_owned()))),
        Command::Page(PageCommand::ChangeRepository(RepoChange::AddFfu(
            PathBuf::from("a.ffu")
        )))
    );
    assert!(has_button(&frame, "Add existing Secure WIM-file..."));
    assert!(has_button(&frame, "Import emergency files from folder..."));

    let frame = shown("download-repository");
    let repository = card(&frame, "repository");
    assert_eq!(
        text_of(&repository.items, "last-change-0").text,
        "Added 1 FFU-file."
    );
    assert_eq!(
        text_of(&repository.items, "kept").text,
        r"Kept in C:\Firmware\WPInternals.config"
    );
    let ffus = list_of(&repository.items, "ffus");
    assert_eq!(ffus.rows.len(), 2);
    let there = text_of(&ffus.rows[0].items, "path");
    assert_eq!((there.role, there.tone), (TextRole::Monospace, Tone::Plain));
    let missing = text_of(&ffus.rows[1].items, "path");
    assert_eq!(missing.tone, Tone::Warning);
    assert!(
        text_of(&ffus.rows[1].items, "about")
            .text
            .ends_with("(file is missing)")
    );
    let Item::Buttons(row) = item(&ffus.rows[1].items, "buttons") else {
        panic!("a file has buttons");
    };
    assert_eq!(row.buttons[0].label, "Remove");
    assert_eq!(
        command_of(&row.buttons[0].action, None),
        Command::Page(PageCommand::ChangeRepository(RepoChange::RemoveFfu(
            r"D:\Old\RM976_1028.3562.1407.0001.ffu".to_owned()
        )))
    );
    assert_eq!(text_of(&repository.items, "sec-wims-none").text, "None.");
    let emergency = list_of(&repository.items, "emergency");
    let Item::Buttons(row) = item(&emergency.rows[0].items, "buttons") else {
        panic!("a file has buttons");
    };
    assert!(matches!(
        command_of(&row.buttons[0].action, None),
        Command::Page(PageCommand::ChangeRepository(RepoChange::RemoveEmergency(
            _
        )))
    ));
}

// ----------------------------------------------------------------------
// The assistants
// ----------------------------------------------------------------------

#[track_caller]
fn steps(frame: &Frame) -> &Steps {
    match item(&card(frame, "assistant").items, "steps") {
        Item::Steps(steps) => steps,
        other => panic!("not the steps: {other:?}"),
    }
}

#[track_caller]
fn checks(frame: &Frame) -> &Checklist {
    match item(&card(frame, "checklist").items, "checks") {
        Item::Checklist(list) => list,
        other => panic!("not the checklist: {other:?}"),
    }
}

#[test]
fn the_assistant_starts_with_a_checklist() {
    let frame = shown("assistant-check-empty");
    assert_eq!(frame.page.id, "unlock_assistant");
    assert_eq!(card_ids(&frame), ["assistant", "checklist", "summary"]);
    let head = card(&frame, "assistant");
    assert!(head.title.is_some());
    assert!(text_of(&head.items, "intro").help.is_some());
    let labels: Vec<&str> = steps(&frame)
        .steps
        .iter()
        .map(|step| step.label.as_str())
        .collect();
    assert_eq!(labels, ["1. Check", "2. Confirm", "3. Working", "4. Done"]);
    assert!(steps(&frame).steps[0].current);
    assert!(steps(&frame).steps.iter().all(|step| !step.done));
    // Simple mode has no link to the page of the original.
    assert!(!has_item(&head.items, "advanced"));

    let list = checks(&frame);
    assert_eq!(list.entries[0].id, "phone");
    assert_eq!(list.entries[0].state, CheckState::Missing);
    assert_eq!(list.entries[0].state_label, "Missing");
    assert!(list.entries[0].required);
    let next = &buttons_of(&frame)
        .into_iter()
        .find(|button| button.id == "next")
        .expect("the summary has the next step")
        .clone();
    assert_eq!(next.role, ButtonRole::Main);
    assert!(!next.enabled);

    // Things missing: a download on its way, a check that was refused.
    let frame = shown("assistant-check-missing");
    let list = checks(&frame);
    let by_id = |id: &str| {
        list.entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("there is no line {id}"))
    };
    assert_eq!(by_id("phone").state, CheckState::Done);
    let disk = by_id("disk-access");
    assert_eq!(disk.state, CheckState::Missing);
    assert!(
        !disk.explanation.contains("Access is denied"),
        "it is in the log"
    );
    assert_eq!(disk.buttons.len(), 1);
    assert_eq!(disk.buttons[0].label, "Check again");
    assert_eq!(
        command_of(&disk.buttons[0].action, None),
        Command::CheckDiskAccess
    );
    assert!(disk.help.is_some());

    // A front end that can get administrator rights gets a button for it.
    let mut state = given("assistant-check-missing");
    state.can_elevate = true;
    let elevating = super::frame(&state);
    let disk = checks(&elevating)
        .entries
        .iter()
        .find(|entry| entry.id == "disk-access")
        .expect("the line is there")
        .clone();
    let labels: Vec<&str> = disk.buttons.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["Use administrator rights...", "Check again"]);
    assert_eq!(disk.buttons[0].action, Action::UseAdministratorRights);
    assert_eq!(disk.buttons[0].action.to_command(None), Ok(None));
    assert!(
        disk.explanation
            .contains("\"Use administrator rights...\" restarts")
    );
    let donor = by_id("donor-ffu");
    assert_eq!(donor.state, CheckState::Checking);
    assert_eq!(donor.fraction, Some(0.375));
    assert!(donor.progress_text.is_some());
    assert_eq!(by_id("stock-ffu").state, CheckState::Missing);
    assert!(!by_id("stock-ffu").buttons.is_empty());

    // Everything there: on to the confirmation.
    let frame = shown("assistant-check");
    let list = checks(&frame);
    assert!(
        list.entries
            .iter()
            .filter(|entry| entry.required)
            .all(|entry| matches!(entry.state, CheckState::Done | CheckState::NotNeeded)),
        "{:?}",
        list.entries
    );
    let next = buttons_of(&frame)
        .into_iter()
        .find(|button| button.id == "next")
        .unwrap();
    assert!(next.enabled);
    assert_eq!(
        command_of(&next.action, None),
        Command::Assistant(AssistantCommand::Continue)
    );

    // Advanced mode links to the page of the original.
    let frame = shown("assistant-check-advanced");
    let Item::Buttons(row) = item(&card(&frame, "assistant").items, "advanced") else {
        panic!("the link is a button");
    };
    assert_eq!(
        command_of(&row.buttons[0].action, None),
        Command::Navigate(Screen::UnlockBootloader)
    );
}

#[test]
fn the_assistant_asks_before_it_starts() {
    let frame = shown("assistant-confirm");
    assert_eq!(card_ids(&frame), ["assistant", "confirm"]);
    let marks = steps(&frame);
    assert!(marks.steps[0].done && marks.steps[1].current);
    let confirm = card(&frame, "confirm");
    assert_eq!(
        text_of(&confirm.items, "happens-title").role,
        TextRole::Strong
    );
    let Item::Doc(happens) = item(&confirm.items, "happens") else {
        panic!("what happens is a list");
    };
    assert!(matches!(&happens.blocks[0], Block::Numbered { entries } if entries.len() >= 3));
    assert_eq!(text_of(&confirm.items, "no-return").tone, Tone::Warning);
    let Item::Details(details) = item(&confirm.items, "details") else {
        panic!("the details open on a click");
    };
    assert!(!details.title.is_empty());
    assert!(matches!(details.items[0], Item::Doc(_)));
    let read = check_of(&confirm.items, "read");
    assert!(!read.checked);
    assert!(read.enabled);
    let start = buttons_of(&frame)
        .into_iter()
        .find(|button| button.id == "start")
        .unwrap();
    assert!(!start.enabled);
    assert_eq!(start.role, ButtonRole::Main);
    let blocked = text_of(&confirm.items, "blocked");
    assert_eq!(start.why_disabled.as_deref(), Some(blocked.text.as_str()));
    let back = buttons_of(&frame)
        .into_iter()
        .find(|button| button.id == "back")
        .unwrap();
    assert_eq!(
        command_of(&back.action, None),
        Command::Assistant(AssistantCommand::Back)
    );

    // Ticked: Start works, and no id has moved but the hint that left.
    let mut state = given("assistant-confirm");
    state.command(command_of(&read.action, Some(Value::Flag(true))));
    let after = super::frame(&state);
    assert_eq!(after, shown("assistant-confirm-read"));
    let confirm = card(&after, "confirm");
    assert!(check_of(&confirm.items, "read").checked);
    assert!(!has_item(&confirm.items, "blocked"));
    let start = buttons_of(&after)
        .into_iter()
        .find(|button| button.id == "start")
        .unwrap();
    assert!(start.enabled);
    assert_eq!(start.why_disabled, None);
    assert_eq!(
        command_of(&start.action, None),
        Command::Assistant(AssistantCommand::Start)
    );
    let before: Vec<String> = id_paths(&frame)
        .into_iter()
        .filter(|path| path != "page/confirm/blocked")
        .collect();
    assert_eq!(before, id_paths(&after));
}

#[test]
fn the_assistant_shows_the_work_and_how_it_ended() {
    let frame = shown("assistant-working");
    assert_eq!(card_ids(&frame), ["assistant", "working"]);
    // The page shows the progress itself: no second box above it.
    assert_eq!(frame.overlay, None);
    assert!(frame.phone_line.busy);
    assert!(steps(&frame).steps[2].current);
    let working = card(&frame, "working");
    let progress = progress_of(&working.items, "progress");
    assert_eq!(progress.fraction, Some(0.3));
    assert!(progress.label.as_deref().unwrap().starts_with("Step "));
    assert!(!text_of(&working.items, "phase").text.is_empty());
    assert_eq!(text_of(&working.items, "said").role, TextRole::Hint);
    assert!(matches!(item(&working.items, "rules"), Item::Doc(_)));
    // The log has its one switch in the frame, not a second one on the page.
    assert!(buttons_of(&frame).iter().all(|button| button.id != "log"));
    assert!(matches!(
        command_of(&frame.log.toggle.action, None),
        Command::SetShowLog(_)
    ));
    assert!(!has_item(&working.items, "do-now"));

    let frame = shown("assistant-working-reset");
    let now = text_of(&card(&frame, "working").items, "do-now");
    assert_eq!((now.role, now.tone), (TextRole::Strong, Tone::Warning));
    // The front end also tells the user outside its window.
    let attention = frame.attention.as_ref().unwrap();
    assert_eq!(attention.title, "Restart the phone now");
    assert!(attention.text.starts_with("Hold the power button"));
    assert_eq!(now.text, format!("{}. {}", attention.title, attention.text));
    assert_eq!(shown("assistant-working").attention, None);

    // On another page the operation has its own band.
    let mut state = given("assistant-working");
    state.command(Command::Navigate(Screen::Help));
    assert_eq!(overlay(&super::frame(&state)).kind, OverlayKind::Operation);

    let frame = shown("assistant-done");
    assert_eq!(card_ids(&frame), ["assistant", "finished"]);
    assert_eq!(frame.overlay, None, "the assistant tells the result itself");
    assert!(steps(&frame).steps[3].current);
    let finished = card(&frame, "finished");
    let headline = text_of(&finished.items, "headline");
    assert_eq!(
        (headline.role, headline.tone),
        (TextRole::Heading, Tone::Good)
    );
    assert!(matches!(item(&finished.items, "next"), Item::Doc(_)));
    let Item::Buttons(row) = item(&finished.items, "buttons") else {
        panic!("the end has buttons");
    };
    assert_eq!(row.buttons[0].role, ButtonRole::Main);

    let frame = shown("assistant-failed");
    let finished = card(&frame, "finished");
    assert_eq!(text_of(&finished.items, "headline").tone, Tone::Bad);
    assert!(says(&frame, "The phone did not answer."));
    let Item::Buttons(row) = item(&finished.items, "buttons") else {
        panic!("the end has buttons");
    };
    assert_eq!(row.buttons[0].role, ButtonRole::Normal);
}

#[test]
fn the_restore_assistant_is_the_same_page_with_other_words() {
    let unlock = shown("assistant-check");
    let restore = shown("restore-assistant-check");
    assert_eq!(restore.page.id, "restore_assistant");
    assert_eq!(card_ids(&restore), card_ids(&unlock));
    assert_ne!(
        card(&restore, "assistant").title,
        card(&unlock, "assistant").title
    );
    let confirm = shown("restore-assistant-confirm");
    assert_eq!(card_ids(&confirm), ["assistant", "confirm"]);
    assert!(has_item(&card(&confirm, "confirm").items, "read"));
}

// ----------------------------------------------------------------------
// Rules for every frame
// ----------------------------------------------------------------------

#[test]
fn nothing_starts_while_an_operation_runs() {
    // Every page, with the flash of the scene running: no button that
    // starts an operation or asks for a file of one is enabled.
    let starters = [
        "Flash FFU image",
        "Flash custom ROM",
        "Flash partitions",
        "Dump partitions",
        "Save partition table",
        "Backup phone",
        "Unlock",
        "Continue",
        "Unlock phone",
        "Disable Root Access",
        "Unlock images",
        "Read the phone",
        "Read again",
        "Use this phone",
        "Try again",
        "Remove",
        "Clear",
    ];
    for screen in Screen::ALL {
        let mut state = given("operation");
        state.apply(crate::model::Event::UnlockFacts(Box::new(state_facts())));
        state.command(Command::Navigate(screen));
        let frame = frame(&state);
        for button in buttons_of(&frame) {
            if starters.contains(&button.label.as_str()) && page_has(&frame, button) {
                assert!(
                    !button.enabled,
                    "{screen:?}: \"{}\" can be clicked while the flash runs",
                    button.label
                );
            }
        }
    }
}

fn state_facts() -> crate::model::UnlockFacts {
    given("unlock-spec-b")
        .unlock
        .facts
        .expect("the scene has read the phone")
}

/// Whether a button is on the page, not in the overlay or the log.
fn page_has(frame: &Frame, button: &Button) -> bool {
    page_items(frame).into_iter().any(|item| match item {
        Item::Buttons(row) => row.buttons.contains(button),
        Item::File(file) => file.buttons.contains(button) || file.clear.as_ref() == Some(button),
        _ => false,
    })
}

#[test]
fn a_disabled_button_keeps_its_reason_only_while_it_is_disabled() {
    for (name, state) in every_scene() {
        for button in buttons_of(&frame(&state)) {
            if button.enabled {
                assert_eq!(
                    button.why_disabled, None,
                    "{name}: \"{}\" works and still says why not",
                    button.label
                );
            }
        }
    }
}

#[test]
fn fractions_are_between_nought_and_one_in_steps_of_a_thousandth() {
    for (name, state) in every_scene() {
        let frame = frame(&state);
        let mut fractions = Vec::new();
        for item in items(&frame) {
            match item {
                Item::Progress(progress) => fractions.extend(progress.fraction),
                Item::Checklist(list) => {
                    fractions.extend(list.entries.iter().filter_map(|entry| entry.fraction));
                }
                _ => {}
            }
        }
        for fraction in fractions {
            assert!((0.0..=1.0).contains(&fraction), "{name}: {fraction}");
            let thousandths = fraction * 1000.0;
            assert!(
                (thousandths - thousandths.round()).abs() < 1e-3,
                "{name}: {fraction}"
            );
        }
    }
}

/// Each request to restart the phone gets a number of its own, so that a
/// front end notifies once for each. The request that is repeated while it
/// is shown is the same one, and a request ends with the operation.
#[test]
fn each_request_to_the_user_is_told_once() {
    let mut state = given("assistant-working");
    let ask = |state: &mut AppState, said: &str| {
        state.apply(Event::ManualReset(said.to_owned()));
        super::frame(state).attention.unwrap()
    };
    let first = ask(&mut state, "Restart the phone now. Hold the power button.");
    assert_eq!(first.title, "Restart the phone now");
    assert_eq!(first.text, "Hold the power button.");
    let again = ask(&mut state, "Restart the phone now. Hold the power button.");
    assert_eq!(again, first);

    // The next step of the work takes the request away; the next request
    // is a new one.
    state.apply(Event::Step("Attempt 2 of 64".to_owned()));
    assert_eq!(super::frame(&state).attention, None);
    let second = ask(&mut state, "Restart the phone now. Hold the power button.");
    assert_ne!(second.serial, first.serial);

    // Words without a short first sentence get a general heading.
    state.apply(Event::Step("Looking for the disk".to_owned()));
    let long = "The disk of the phone could not be opened: it is in use by another program";
    let other = ask(&mut state, long);
    assert_eq!(other.title, "Windows Phone Internals waits for you");
    assert_eq!(other.text, long);

    state.apply(Event::Finished(Outcome::success("Done")));
    assert_eq!(super::frame(&state).attention, None);

    // What a front end does with it: it starts once for each number and
    // stops once.
    let mut told = Told::default();
    assert_eq!(told.next(None), Tell::Keep);
    assert_eq!(told.next(Some(&first)), Tell::Start(&first));
    assert_eq!(told.next(Some(&again)), Tell::Keep);
    assert_eq!(told.next(Some(&second)), Tell::Start(&second));
    assert!(told.asking());
    assert_eq!(told.next(None), Tell::Stop);
    assert_eq!(told.next(None), Tell::Keep);
}
