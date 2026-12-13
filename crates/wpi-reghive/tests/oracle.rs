//! Compares the hive reader and editor with the two programs it has to agree
//! with, on the records of the suite `wpi-reghive`: DiscUtils, which the
//! original edits the boot configuration data with, and `offreg.dll`, the
//! offline registry library of Windows.
//!
//! Neither of them writes the bytes that this crate writes, so what is
//! compared is the tree: every key with its class name, in the order of the
//! hive, and every value with its name, type and data. Each record of an
//! edit says which of the two the port has to end up with, and why, where
//! they differ.
//!
//! The test skips itself without `WPI_ORACLE_DIR`. What it writes to
//! `rust-out/reghive` below that folder is read back by DiscUtils, by
//! Windows and by the original's own code in
//! `tools/oracle/verify-reghive.ps1`.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;

use wpi_bytes::Guid;
use wpi_reghive::bcd::{self, ElementFormat, ElementValue};
use wpi_reghive::{Error, Hive, ValueType};
use wpi_test_oracle::{
    ENV_VAR, Oracle, Value, flag, json, list, number, sha256, text, to_string_pretty,
};

const SUITE: &str = "usb/wpi-reghive";
/// The store on the partition EFIESP, with the short names that the FAT
/// library of the tests knows.
const BCD_FILE: &str = "EFI/MICROS~1/BOOT/BCD";
const BCD_FILE_RECORDED: &str = "EFI\\MICROS~1\\BOOT\\BCD";

/// A value as the records describe it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct TreeValue {
    name: String,
    value_type: u32,
    len: usize,
    /// The data in hex when it is short, its SHA-256 otherwise.
    content: String,
}

/// A key as the records describe it.
#[derive(Clone, PartialEq, Eq, Debug)]
struct TreeKey {
    path: String,
    class: Option<String>,
    values: Vec<TreeValue>,
}

type Tree = Vec<TreeKey>;

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd hex: {text}");
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn tree_value(name: &str, value_type: u32, data: &[u8]) -> TreeValue {
    TreeValue {
        name: name.to_owned(),
        value_type,
        len: data.len(),
        content: if data.len() <= 64 {
            hex(data)
        } else {
            sha256(data)
        },
    }
}

/// Every key of a hive, in depth-first order, sub-keys and values in the
/// order of the hive.
fn tree_of(hive: &Hive) -> Tree {
    common::walk(hive)
        .unwrap()
        .into_iter()
        .map(|(path, key)| TreeKey {
            path,
            class: hive.key_info(key).unwrap().class_name,
            values: hive
                .values(key)
                .unwrap()
                .iter()
                .map(|value| tree_value(&value.name, value.value_type.0, &value.data))
                .collect(),
        })
        .collect()
}

fn recorded_tree(tree: &Value) -> Tree {
    tree.as_array()
        .unwrap_or_else(|| panic!("not a tree: {tree}"))
        .iter()
        .map(|key| TreeKey {
            path: text(key, "path").unwrap().to_owned(),
            class: text(key, "class").map(str::to_owned),
            values: list(key, "values")
                .iter()
                .map(|value| TreeValue {
                    name: text(value, "name").unwrap().to_owned(),
                    value_type: number(value, "type") as u32,
                    len: number(value, "len") as usize,
                    content: text(value, "hex")
                        .or_else(|| text(value, "sha256"))
                        .unwrap()
                        .to_owned(),
                })
                .collect(),
        })
        .collect()
}

fn tree_json(tree: &Tree) -> Value {
    tree.iter()
        .map(|key| {
            let values: Vec<Value> = key
                .values
                .iter()
                .map(|value| {
                    let content = if value.len <= 64 { "hex" } else { "sha256" };
                    json!({ "name": value.name, "type": value.value_type, "len": value.len, content: value.content })
                })
                .collect();
            json!({ "path": key.path, "class": key.class, "values": values })
        })
        .collect()
}

/// The order of the values of a key is not part of what a hive means, and
/// DiscUtils keeps them in another order than Windows.
fn without_value_order(tree: &Tree) -> Tree {
    let mut tree = tree.clone();
    for key in &mut tree {
        key.values.sort();
    }
    tree
}

/// Fails with the first key that differs.
fn assert_tree(found: &Tree, expected: &Tree, what: &str) {
    for (index, (found, expected)) in found.iter().zip(expected).enumerate() {
        assert_eq!(found, expected, "{what}: key {index}");
    }
    assert_eq!(
        found.len(),
        expected.len(),
        "{what}: number of keys; the first one too many or missing is {:?}",
        found
            .get(expected.len())
            .or(expected.get(found.len()))
            .map(|key| &key.path)
    );
}

fn assert_same_content(found: &Tree, expected: &Tree, what: &str) {
    assert_tree(
        &without_value_order(found),
        &without_value_order(expected),
        what,
    );
}

fn counts_of(tree: &Tree) -> (u64, u64) {
    let values: usize = tree.iter().map(|key| key.values.len()).sum();
    (tree.len() as u64, values as u64)
}

fn blob(oracle: &Oracle, reference: &Value) -> Vec<u8> {
    let bytes = oracle.blob(text(reference, "blob").unwrap());
    assert_eq!(sha256(&bytes), text(reference, "sha256").unwrap());
    bytes
}

#[derive(Default, Debug)]
struct Counts {
    trees: usize,
    stores: usize,
    elements: usize,
    edits: usize,
    edits_refused: usize,
    edits_from_nothing: usize,
    checkpoints: usize,
    read_from_discutils: usize,
    discutils_hives_in_order: usize,
    read_from_windows: usize,
    damaged_refused_on_opening: usize,
    damaged_refused_by_verify: usize,
    upper_case_pairs: usize,
    images: usize,
}

/// Where the hives and images go that the original has to read back.
struct Output {
    dir: PathBuf,
    manifest: Vec<Value>,
}

impl Output {
    fn new() -> Self {
        let dir = PathBuf::from(std::env::var_os(ENV_VAR).unwrap())
            .join("rust-out")
            .join("reghive");
        // Nothing of an earlier run may be taken for the result of this one.
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        fs::create_dir_all(&dir).unwrap();
        Output {
            dir,
            manifest: Vec::new(),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> String {
        fs::write(self.dir.join(name), bytes).unwrap();
        format!("reghive/{name}")
    }

    fn finish(self) {
        let manifest = to_string_pretty(&Value::Array(self.manifest)).unwrap();
        fs::write(self.dir.join("manifest.json"), manifest).unwrap();
    }
}

fn check_tree(oracle: &Oracle, record: &Value, counts: &mut Counts) {
    let name = text(record, "name").unwrap();
    let bytes = blob(oracle, &record["hive"]);
    let hive = Hive::from_bytes(bytes.clone()).unwrap();
    assert_eq!(
        u64::from(hive.version().1),
        number(record, "minor"),
        "{name}"
    );
    assert_eq!(hive.version().0, 1);

    // Windows opened every one of these hives, and the port reads what
    // Windows reads, down to the order of the values.
    let found = tree_of(&hive);
    assert_eq!(number(&record["offreg"], "code"), 0, "{name}");
    assert_tree(
        &found,
        &recorded_tree(&record["offreg"]["tree"]),
        &format!("{name} against Windows"),
    );
    if flag(record, "agree") {
        assert_same_content(
            &found,
            &recorded_tree(&record["discutils"]["tree"]),
            &format!("{name} against DiscUtils"),
        );
    }

    match hive.verify() {
        Ok(summary) => {
            assert_ne!(name, "discutils-empty");
            assert_eq!((summary.keys, summary.values), counts_of(&found), "{name}");
        }
        // The one hive that is not in order: DiscUtils makes it with a
        // security descriptor that does not count the root key.
        Err(error) => {
            assert_eq!(name, "discutils-empty", "{error}");
            assert!(error.to_string().contains("reference count"), "{error}");
        }
    }

    // Read from a stream and not edited, it is the same bytes again.
    let from_stream = Hive::read_from(&mut Cursor::new(&bytes)).unwrap();
    assert!(from_stream.as_bytes() == bytes, "{name}");
    assert!(hive.into_bytes() == bytes, "{name}");
    counts.trees += 1;
}

/// The text that DiscUtils shows for the value of an element. Not for
/// devices, whose text takes apart what this crate hands out as bytes.
fn element_text(value: &ElementValue) -> Option<String> {
    let braced = |object: &Guid| format!("{{{object}}}");
    Some(match value {
        ElementValue::Device(_) => return None,
        ElementValue::String(text) => text.clone(),
        ElementValue::Object(object) => braced(object),
        ElementValue::ObjectList(objects) => {
            objects.iter().map(braced).collect::<Vec<_>>().join(",")
        }
        ElementValue::Integer(number) => number.to_string(),
        ElementValue::Boolean(true) => "True".to_owned(),
        ElementValue::Boolean(false) => "False".to_owned(),
        ElementValue::IntegerList(numbers) if numbers.is_empty() => "<none>".to_owned(),
        ElementValue::IntegerList(numbers) => numbers
            .iter()
            .map(|number| format!("{number:016X}"))
            .collect::<Vec<_>>()
            .join(" "),
    })
}

fn check_bcd(oracle: &Oracle, record: &Value, counts: &mut Counts) {
    let name = text(record, "name").unwrap();
    let hive = Hive::from_bytes(blob(oracle, &record["hive"])).unwrap();

    let expected = list(record, "objects");
    let objects = bcd::objects(&hive).unwrap();
    let ids: Vec<String> = objects
        .iter()
        .map(|object| format!("{{{object}}}"))
        .collect();
    let expected_ids: Vec<&str> = expected
        .iter()
        .map(|object| text(object, "id").unwrap())
        .collect();
    assert_eq!(ids, expected_ids, "{name}");

    for (&object, expected) in objects.iter().zip(expected) {
        let what = format!("{name} {}", text(expected, "id").unwrap());
        assert!(bcd::has_object(&hive, object).unwrap(), "{what}");
        assert_eq!(
            u64::from(bcd::object_type(&hive, object).unwrap()),
            number(expected, "type"),
            "{what}"
        );

        let expected = list(expected, "elements");
        let elements = bcd::elements(&hive, object).unwrap();
        let expected_ids: Vec<u64> = expected
            .iter()
            .map(|element| number(element, "id"))
            .collect();
        assert_eq!(
            elements.iter().map(|&id| u64::from(id)).collect::<Vec<_>>(),
            expected_ids,
            "{what}"
        );

        for (&element, expected) in elements.iter().zip(expected) {
            let what = format!("{what} {element:08X}");
            let format = ElementFormat::of(element).unwrap_or_else(|| panic!("{what}: no format"));
            assert_eq!(format as u64, number(expected, "format"), "{what}");

            // The registry value below the element, as DiscUtils reads it.
            let key = hive
                .open_key(
                    hive.root(),
                    &format!("Objects\\{{{object}}}\\Elements\\{element:08X}"),
                )
                .unwrap()
                .unwrap();
            let raw = hive.value(key, "Element").unwrap().unwrap();
            let recorded = &expected["value"];
            assert_eq!(
                u64::from(raw.value_type.0),
                number(recorded, "type"),
                "{what}"
            );
            assert_eq!(hex(&raw.data), text(recorded, "hex").unwrap(), "{what}");

            let value = bcd::element(&hive, object, element)
                .unwrap()
                .unwrap_or_else(|| panic!("{what}: missing"));
            assert_eq!(value.format(), format, "{what}");
            assert!(
                expected["text_error"].is_null(),
                "{what}: {}",
                expected["text_error"]
            );
            match element_text(&value) {
                Some(shown) => assert_eq!(shown, text(expected, "text").unwrap(), "{what}"),
                None => assert_eq!(value, ElementValue::Device(raw.data.clone()), "{what}"),
            }

            // Written back into a copy, the value is the same bytes again.
            let mut copy = hive.clone();
            bcd::remove_element(&mut copy, object, element).unwrap();
            assert_eq!(
                bcd::element(&copy, object, element).unwrap(),
                None,
                "{what}"
            );
            bcd::set_element(&mut copy, object, element, &value).unwrap();
            let key = copy
                .open_key(
                    copy.root(),
                    &format!("Objects\\{{{object}}}\\Elements\\{element:08X}"),
                )
                .unwrap()
                .unwrap();
            let rewritten = copy.value(key, "Element").unwrap().unwrap();
            // A number is written with eight bytes, as Windows writes it; one
            // store has a number of two bytes.
            if format == ElementFormat::Integer && raw.data.len() < 8 {
                let mut padded = raw.data.clone();
                padded.resize(8, 0);
                assert_eq!(
                    (rewritten.value_type, rewritten.data),
                    (ValueType::BINARY, padded),
                    "{what}"
                );
            } else {
                assert_eq!(
                    (rewritten.value_type, &rewritten.data),
                    (raw.value_type, &raw.data),
                    "{what}"
                );
            }
            counts.elements += 1;
        }
    }

    for (id, present) in record["unlock_objects"].as_object().unwrap() {
        let object: Guid = id.parse().unwrap();
        assert_eq!(
            bcd::has_object(&hive, object).unwrap(),
            present.as_bool().unwrap(),
            "{name} {id}"
        );
    }
    counts.stores += 1;
}

fn op_data(op: &Value) -> Vec<u8> {
    match op.get("pattern") {
        Some(pattern) => common::pattern(
            number(pattern, "len") as usize,
            number(pattern, "seed") as usize,
        ),
        None => unhex(text(op, "hex").unwrap()),
    }
}

/// What became of a list of edits.
struct Run {
    hive: Hive,
    tree: Tree,
    checks: Vec<Tree>,
    /// The edit that was refused, and with which error.
    failed: Option<(usize, Error)>,
}

/// Applies the edits of a record to a hive. The hive lives in a file, as it
/// does on a phone: it is read from it, and what changed is written to it.
fn run(start: Hive, ops: &[Value], what: &str) -> Run {
    let mut file = Cursor::new(Vec::new());
    start.write_to(&mut file).unwrap();
    let mut hive = Hive::read_from(&mut file).unwrap();
    let mut checks = Vec::new();
    let mut failed = None;

    for (index, op) in ops.iter().enumerate() {
        let what = format!("{what}: edit {index} {op}");
        let root = hive.root();
        let open = |hive: &Hive| {
            hive.open_key(root, text(op, "path").unwrap())
                .unwrap()
                .unwrap_or_else(|| panic!("{what}: no such key"))
        };
        match text(op, "op").unwrap() {
            "create_key" => {
                hive.create_key(root, text(op, "path").unwrap())
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
            }
            "delete_key" => {
                // A key that is not there is nothing to delete, for both
                // libraries.
                if let Some(key) = hive.open_key(root, text(op, "path").unwrap()).unwrap() {
                    hive.delete_key(key)
                        .unwrap_or_else(|error| panic!("{what}: {error}"));
                }
            }
            "set_value" => {
                let key = open(&hive);
                let value_type = ValueType(number(op, "type") as u32);
                hive.set_value(key, text(op, "name").unwrap(), value_type, &op_data(op))
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
            }
            "delete_value" => {
                let key = open(&hive);
                hive.delete_value(key, text(op, "name").unwrap())
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
            }
            "check" => checks.push(tree_of(&hive)),
            "reload" => {
                hive.write_changes_to(&mut file).unwrap();
                assert!(file.get_ref() == hive.as_bytes(), "{what}");
                hive = Hive::read_from(&mut file).unwrap();
            }
            kind @ ("bcd_unlock" | "bcd_relock") => {
                let before = hive.as_bytes().to_vec();
                let tree_before = tree_of(&hive);
                let result = if kind == "bcd_unlock" {
                    bcd::disable_integrity_checks(&mut hive)
                } else {
                    bcd::restore_integrity_checks(&mut hive)
                };
                match result {
                    // The flow says whether it had anything to do.
                    Ok(changed) => assert_eq!(changed, tree_of(&hive) != tree_before, "{what}"),
                    Err(error) => {
                        assert!(
                            hive.as_bytes() == before,
                            "{what}: a refused edit changed the hive"
                        );
                        failed = Some((index, error));
                        break;
                    }
                }
            }
            other => panic!("{what}: unknown edit {other}"),
        }
    }

    hive.write_changes_to(&mut file).unwrap();
    assert!(file.get_ref() == hive.as_bytes(), "{what}");
    let hive = Hive::read_from(&mut file).unwrap();
    Run {
        tree: tree_of(&hive),
        hive,
        checks,
        failed,
    }
}

/// Compares a run with the result of the library that the record names.
fn check_run(run: &Run, record: &Value, what: &str) {
    let scenario = text(record, "scenario").unwrap();
    let (leader, other) = match text(record, "follow").unwrap() {
        "both" => ("offreg", Some("discutils")),
        "windows" => ("offreg", None),
        "discutils" => ("discutils", None),
        other => panic!("{what}: unknown rule {other}"),
    };
    let expected = &record[leader];

    match (&run.failed, flag(expected, "ok")) {
        (None, true) => {}
        (Some((index, error)), false) => {
            assert_eq!(
                *index as u64,
                number(expected, "failed_op"),
                "{what}: {error}"
            );
            // The original fails here too, with a null reference; the port
            // says what is missing.
            if scenario.ends_with("not-a-store") {
                assert!(matches!(error, Error::NotBcd("Objects")), "{what}: {error}");
            } else if scenario.ends_with("without-loader") {
                assert!(
                    matches!(error, Error::BcdObjectNotFound(object) if *object == bcd::WINDOWS_LOADER),
                    "{what}: {error}"
                );
            } else {
                assert!(
                    matches!(error, Error::BcdObjectNotFound(object) if *object == bcd::MOBILE_STARTUP),
                    "{what}: {error}"
                );
            }
            assert!(!flag(&record["discutils"], "ok"), "{what}");
        }
        (None, false) => panic!("{what}: edit {} has to fail", expected["failed_op"]),
        (Some((index, error)), true) => panic!("{what}: edit {index} failed: {error}"),
    }

    let checks = list(expected, "checks");
    assert_eq!(run.checks.len(), checks.len(), "{what}");
    if leader == "offreg" {
        // Windows and the port list values in the order they were made.
        assert_tree(
            &run.tree,
            &recorded_tree(&expected["tree"]),
            &format!("{what} against Windows"),
        );
        for (index, (found, expected)) in run.checks.iter().zip(checks).enumerate() {
            assert_tree(
                found,
                &recorded_tree(expected),
                &format!("{what}: checkpoint {index} against Windows"),
            );
        }
    }
    for library in [Some(leader), other].into_iter().flatten() {
        let expected = &record[library];
        assert_same_content(
            &run.tree,
            &recorded_tree(&expected["tree"]),
            &format!("{what} against {library}"),
        );
        for (index, (found, expected)) in
            run.checks.iter().zip(list(expected, "checks")).enumerate()
        {
            assert_same_content(
                found,
                &recorded_tree(expected),
                &format!("{what}: checkpoint {index} against {library}"),
            );
        }
    }
}

/// The lengths of the longest names and data that each key records, against
/// what the keys hold and against what Windows kept while it made the same
/// edits.
///
/// Windows reports the lengths of names in characters. It raises a length
/// when something longer comes and never lowers it while a hive is open;
/// read from a file, it counts anew. The port keeps the lengths in the file
/// as the kernel does: raised in the same way, forgotten when the last
/// sub-key or value of a key goes. So a recorded length is never below what
/// the key holds, and, in a hive that started empty, never above what
/// Windows kept.
fn check_lengths(hive: &Hive, windows: Option<&Value>, what: &str) {
    let keys = common::walk(hive).unwrap();
    if let Some(windows) = windows {
        assert_eq!(keys.len(), windows.as_array().unwrap().len(), "{what}");
    }
    for (index, (path, key)) in keys.iter().enumerate() {
        let what = format!("{what}: key {path:?}");
        let info = hive.key_info(*key).unwrap();
        let units = |name: &str| name.encode_utf16().count() as u32 * 2;
        let longest_subkey = hive
            .subkeys(*key)
            .unwrap()
            .into_iter()
            .map(|child| units(&hive.key_name(child).unwrap()))
            .max();
        let values = hive.values(*key).unwrap();
        let longest_name = values.iter().map(|value| units(&value.name)).max();
        let longest_data = values.iter().map(|value| value.data.len() as u32).max();

        let recorded = [
            info.max_subkey_name_len,
            info.max_value_name_len,
            info.max_value_data_len,
        ];
        let held = [longest_subkey, longest_name, longest_data];
        for (recorded, held) in recorded.into_iter().zip(held) {
            match held {
                Some(held) => assert!(recorded >= held, "{what}: {recorded} < {held}"),
                None => assert_eq!(recorded, 0, "{what}"),
            }
        }
        if let Some(windows) = windows {
            let windows = &windows[index];
            assert_eq!(text(windows, "path"), Some(path.as_str()));
            let kept = [
                number(windows, "max_subkey_len") * 2,
                number(windows, "max_value_name_len") * 2,
                number(windows, "max_value_len"),
            ];
            for (recorded, kept) in recorded.into_iter().zip(kept) {
                assert!(u64::from(recorded) <= kept, "{what}: {recorded} > {kept}");
            }
        }
    }
}

fn check_edit(oracle: &Oracle, record: &Value, counts: &mut Counts, output: &mut Output) {
    let name = text(record, "name").unwrap();
    let scenario = text(record, "scenario").unwrap();
    let base = &record["base"];
    let base_name = text(base, "name").unwrap();
    let ops = list(record, "ops");
    let base_bytes = blob(oracle, &base["hive"]);
    let start = Hive::from_bytes(base_bytes).unwrap();
    assert_eq!(u64::from(start.version().1), number(base, "minor"));
    let in_order_before = start.verify();

    let result = run(start, ops, name);
    check_run(&result, record, name);
    let follows_windows = text(record, "follow").unwrap() != "discutils";
    // Windows counts anew when it reads a hive, so what it kept is a limit
    // only for edits without a reload in between.
    let reloads = ops.iter().any(|op| text(op, "op") == Some("reload"));
    let kept_by_windows = (follows_windows && !reloads).then(|| &record["offreg"]["info"]);
    check_lengths(&result.hive, kept_by_windows, name);
    counts.edits += 1;
    counts.edits_refused += usize::from(result.failed.is_some());
    counts.checkpoints += result.checks.len();

    // What was in order stays in order, and no cell is left behind. The one
    // hive that DiscUtils made is not in order to begin with.
    match in_order_before {
        Ok(before) => {
            let after = result
                .hive
                .verify()
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(
                after.unreferenced_cells <= before.unreferenced_cells,
                "{name}"
            );
            assert_eq!(
                (after.keys, after.values),
                counts_of(&result.tree),
                "{name}"
            );
        }
        Err(_) => assert_eq!(base_name, "discutils-empty", "{name}"),
    }

    // The port reads what the two libraries wrote as they read it
    // themselves.
    let windows = &record["offreg"];
    let written = Hive::from_bytes(blob(oracle, &windows["hive"])).unwrap();
    assert_tree(
        &tree_of(&written),
        &recorded_tree(&windows["tree"]),
        &format!("{name}: the hive of Windows"),
    );
    let summary = written
        .verify()
        .unwrap_or_else(|error| panic!("{name}: the hive of Windows: {error}"));
    assert_eq!(summary.unreferenced_cells, 0, "{name}: the hive of Windows");
    counts.read_from_windows += 1;

    let discutils = &record["discutils"];
    let written = Hive::from_bytes(blob(oracle, &discutils["hive"])).unwrap();
    assert_same_content(
        &tree_of(&written),
        &recorded_tree(&discutils["tree"]),
        &format!("{name}: the hive of DiscUtils"),
    );
    counts.read_from_discutils += 1;
    match written.verify() {
        Ok(_) => counts.discutils_hives_in_order += 1,
        // Sorted by another rule than the one of Windows, or with a count
        // of references that leaves out the root key.
        Err(_) => assert!(
            base_name == "discutils-empty" || scenario.starts_with("names-"),
            "{name}: the hive of DiscUtils is not in order"
        ),
    }
    if !flag(&discutils["read_by_windows"], "opens") {
        // What Windows does not open is not passed by the check either.
        assert!(written.verify().is_err(), "{name}");
    }

    // For the original to read back.
    let mut publish = |result: &Run, label: &str, from_nothing: bool| {
        let bytes = result.hive.as_bytes();
        let file = output.write(&format!("{label}.hiv"), bytes);
        output.manifest.push(json!({
            "kind": "hive",
            "name": label,
            "record": format!("edit-{name}"),
            "scenario": scenario,
            "base": base_name,
            "from_nothing": from_nothing,
            "file": file,
            "sha256": sha256(bytes),
            "tree": tree_json(&result.tree),
            // DiscUtils reads the result of the port as well as it reads
            // the result of Windows: not at all where a value lies in
            // pieces or a name needs two bytes per character.
            "discutils_reads_the_same": !follows_windows || flag(&windows["read_by_discutils"], "same"),
            // Where the port ends with the keys and values of Windows and
            // Windows did not save and reopen the hive on the way, the
            // lengths of the longest names are those that Windows ends with;
            // verify-reghive.ps1 says which of them it counts anew.
            "lengths_as_windows": kept_by_windows.is_some(),
        }));
    };
    publish(&result, name, false);

    // The same edits on a hive that the port made itself.
    if base_name.contains("-empty") {
        let fresh = Hive::create(number(base, "minor") as u32).unwrap();
        let what = format!("{name} from nothing");
        let result = run(fresh, ops, &what);
        check_run(&result, record, &what);
        check_lengths(&result.hive, kept_by_windows, &what);
        let summary = result
            .hive
            .verify()
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        assert_eq!(summary.unreferenced_cells, 0, "{what}");
        publish(&result, &format!("{name}-from-nothing"), true);
        counts.edits_from_nothing += 1;
    }
}

fn check_damaged(oracle: &Oracle, record: &Value, counts: &mut Counts) {
    let name = text(record, "name").unwrap();
    let bytes = blob(oracle, &record["hive"]);
    let opened = Hive::from_bytes(bytes);
    if name == "intact" {
        let hive = opened.unwrap();
        hive.verify().unwrap();
        let windows = &record["offreg"];
        assert_eq!(
            counts_of(&tree_of(&hive)),
            (number(windows, "keys"), number(windows, "values"))
        );
        return;
    }
    // Windows repairs some of these when it loads them and DiscUtils reads
    // on through others, never returns from one and takes all memory for
    // another. The port refuses every one: on opening where the header, a
    // hive bin or a cell is damaged, in its check otherwise.
    match opened {
        Err(_) => counts.damaged_refused_on_opening += 1,
        Ok(hive) => {
            let error = hive.verify().err();
            assert!(
                error.is_some(),
                "{name}: {} is not noticed",
                text(record, "change").unwrap()
            );
            counts.damaged_refused_by_verify += 1;
            // Reading on is safe all the same.
            for key in hive.subkeys(hive.root()).unwrap_or_default() {
                let _ = hive.key_info(key);
                let _ = hive.values(key);
                let _ = hive.subkeys(key);
            }
        }
    }
}

/// Key names are compared with the upper case of Windows. The table itself
/// is compared unit for unit by a test inside the crate; here the same is
/// seen from outside, through the keys that a lookup finds.
fn check_upper_case(oracle: &Oracle, record: &Value, counts: &mut Counts) {
    let table = blob(oracle, &record["table"]);
    assert_eq!(table.len(), 0x2_0000);
    let upper = |unit: u32| {
        u32::from(u16::from_le_bytes([
            table[unit as usize * 2],
            table[unit as usize * 2 + 1],
        ]))
    };

    let mut hive = Hive::create(5).unwrap();
    let parent = hive.create_key(hive.root(), "Letters").unwrap();
    let mut uppers = BTreeSet::new();
    for unit in 0..=0xFFFFu32 {
        let mapped = upper(unit);
        let (Some(lower), Some(mapped)) = (char::from_u32(unit), char::from_u32(mapped)) else {
            // Half of a pair: not a character on its own.
            assert_eq!(mapped, unit);
            continue;
        };
        if mapped == lower {
            continue;
        }
        // One key for both spellings.
        let key = hive.create_key(parent, &mapped.to_string()).unwrap();
        assert_eq!(
            hive.create_key(parent, &lower.to_string()).unwrap(),
            key,
            "{unit:#06X}"
        );
        assert_eq!(
            hive.open_key(parent, &format!("{lower}")).unwrap(),
            Some(key),
            "{unit:#06X}"
        );
        assert_eq!(hive.key_name(key).unwrap(), mapped.to_string());
        uppers.insert(mapped);
        counts.upper_case_pairs += 1;
    }
    assert_eq!(counts.upper_case_pairs as u64, number(record, "mapped"));
    assert_eq!(hive.subkeys(parent).unwrap().len(), uppers.len());
    hive.verify().unwrap();

    // Letters that have an upper case elsewhere and none in the registry
    // find no key but their own.
    let mut strangers = 0;
    for unit in 0..=0xFFFFu32 {
        let Some(letter) = char::from_u32(unit) else {
            continue;
        };
        let mut elsewhere = letter.to_uppercase();
        let elsewhere = (elsewhere.next(), elsewhere.next());
        if upper(unit) != unit || elsewhere == (Some(letter), None) {
            continue;
        }
        let found = hive.open_key(parent, &letter.to_string()).unwrap();
        assert_eq!(found.is_some(), uppers.contains(&letter), "{unit:#06X}");
        strangers += 1;
    }
    assert!(strangers > 100, "{strangers}");
}

/// Every file of a FAT image with the hash of its content, by its path of
/// short names, which is how the records list them.
fn fat_files(image: &[u8]) -> BTreeMap<String, String> {
    fn walk<T: fatfs::ReadWriteSeek>(
        dir: fatfs::Dir<'_, T>,
        prefix: &str,
        found: &mut BTreeMap<String, String>,
    ) {
        for entry in dir.iter() {
            let entry = entry.unwrap();
            let name = entry.short_file_name();
            if name == "." || name == ".." {
                continue;
            }
            let path = format!("{prefix}{name}");
            if entry.is_dir() {
                walk(entry.to_dir(), &format!("{path}\\"), found);
            } else {
                let mut content = Vec::new();
                entry.to_file().read_to_end(&mut content).unwrap();
                found.insert(path.to_uppercase(), sha256(&content));
            }
        }
    }
    // The file system is only read, but the FAT code wants storage that can be written.
    let mut copy = image.to_vec();
    let fs = fatfs::FileSystem::new(Cursor::new(&mut copy), fatfs::FsOptions::new()).unwrap();
    let mut found = BTreeMap::new();
    walk(fs.root_dir(), "", &mut found);
    found
}

/// Runs an edit on the store inside an image of the partition EFIESP, the
/// way a caller does on a phone in mass storage mode: the hive is read from
/// the file and the blocks that changed are written back into it.
fn edit_store_in_image(
    image: &mut Vec<u8>,
    edit: impl FnOnce(&mut Hive) -> wpi_reghive::Result<bool>,
) -> Hive {
    let fs = fatfs::FileSystem::new(Cursor::new(image), fatfs::FsOptions::new()).unwrap();
    let hive = {
        let mut file = fs.root_dir().open_file(BCD_FILE).unwrap();
        let mut hive = Hive::read_from(&mut file).unwrap();
        assert!(edit(&mut hive).unwrap());
        hive.write_changes_to(&mut file).unwrap();
        hive
    };
    fs.unmount().unwrap();
    hive
}

fn check_image(
    oracle: &Oracle,
    record: &Value,
    edits: &[Value],
    counts: &mut Counts,
    output: &mut Output,
) {
    let hash = text(record, "sha256").unwrap();
    let original = oracle.blob(text(record, "blob").unwrap());
    assert_eq!(sha256(&original), hash);
    let recorded: BTreeMap<String, String> = record["files"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, hash)| (path.to_uppercase(), hash.as_str().unwrap().to_owned()))
        .collect();
    let files = fat_files(&original);
    assert_eq!(files, recorded, "{hash}");
    let store_hash = &recorded[BCD_FILE_RECORDED];

    // The records of the suite for this store.
    let edit = |scenario: &str| {
        edits
            .iter()
            .find(|edit| {
                text(edit, "scenario") == Some(scenario)
                    && text(&edit["base"]["hive"], "sha256") == Some(store_hash)
            })
            .unwrap_or_else(|| panic!("no record of {scenario} for the store of image {hash}"))
    };
    let unlocked_tree = recorded_tree(&edit("unlock")["discutils"]["tree"]);
    let locked_tree = recorded_tree(&edit("relock")["discutils"]["tree"]);

    let mut image = original.clone();
    let hive = edit_store_in_image(&mut image, bcd::disable_integrity_checks);
    let mut expected = recorded.clone();
    expected.insert(BCD_FILE_RECORDED.to_owned(), sha256(hive.as_bytes()));
    // The store in the image is the edited hive, and no other file changed.
    assert_eq!(fat_files(&image), expected, "{hash}");
    assert_same_content(
        &tree_of(&hive),
        &unlocked_tree,
        &format!("image {hash} unlocked"),
    );
    hive.verify().unwrap();

    let name = format!("{}-unlocked.img", &hash[..16]);
    let file = output.write(&name, &image);
    output.manifest.push(json!({
        "kind": "image",
        "name": name,
        "file": file,
        "sha256": sha256(&image),
        "source_sha256": hash,
        "store": BCD_FILE_RECORDED,
        "store_sha256": sha256(hive.as_bytes()),
        "base": text(&edit("unlock")["base"], "name").unwrap(),
        "tree": tree_json(&tree_of(&hive)),
    }));

    // And back: the store holds what it held before, in a hive two states on.
    let relocked = edit_store_in_image(&mut image, bcd::restore_integrity_checks);
    assert_same_content(
        &tree_of(&relocked),
        &locked_tree,
        &format!("image {hash} relocked"),
    );
    expected.insert(BCD_FILE_RECORDED.to_owned(), sha256(relocked.as_bytes()));
    assert_eq!(fat_files(&image), expected, "{hash}");
    let before = Hive::from_bytes(blob(oracle, &edit("unlock")["base"]["hive"])).unwrap();
    assert_eq!(relocked.sequence(), before.sequence() + 2, "{hash}");
    assert_eq!(relocked.as_bytes().len(), before.as_bytes().len(), "{hash}");
    counts.images += 1;
}

#[test]
fn hives_and_edits_match_discutils_and_windows() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let records = oracle.suite(SUITE);
    let mut output = Output::new();
    let mut counts = Counts::default();

    for record in &records {
        match text(record, "kind") {
            Some("tree") => check_tree(&oracle, record, &mut counts),
            Some("bcd") => check_bcd(&oracle, record, &mut counts),
            Some("edit") => check_edit(&oracle, record, &mut counts, &mut output),
            Some("damaged") => check_damaged(&oracle, record, &mut counts),
            Some("upcase") => check_upper_case(&oracle, record, &mut counts),
            other => panic!("unknown kind of record: {other:?}"),
        }
    }

    // The stores where they live: in the images of the partition EFIESP.
    let edits: Vec<Value> = records
        .iter()
        .filter(|record| text(record, "kind") == Some("edit"))
        .cloned()
        .collect();
    for record in oracle.records("fat") {
        check_image(&oracle, record, &edits, &mut counts, &mut output);
    }
    output.finish();

    // A run that compared nothing must not look like a pass.
    assert!(
        counts.trees >= 9 && counts.stores >= 1 && counts.edits >= 100,
        "{counts:?}"
    );
    assert!(
        counts.images >= 1 && counts.upper_case_pairs > 900,
        "{counts:?}"
    );
    assert!(
        counts.damaged_refused_on_opening + counts.damaged_refused_by_verify >= 40,
        "{counts:?}"
    );
    eprintln!("compared with DiscUtils and Windows: {counts:#?}");
}
