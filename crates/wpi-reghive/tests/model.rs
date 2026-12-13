//! Random edits, checked against a plain model of keys and values.
//!
//! The model knows nothing of cells and lists: a key is a name, a list of
//! values in the order they were made, and its sub-keys. After every few
//! edits the hive has to show the same tree as the model, has to pass its own
//! check, and may not hold a cell that nothing refers to.

mod common;

use std::io::Cursor;

use common::{Random, pattern};
use wpi_reghive::{Error, Hive, Key, ValueType};

#[derive(Clone, Default, Debug, PartialEq)]
struct ModelKey {
    name: String,
    /// Name, type and data, in the order of creation.
    values: Vec<(String, u32, Vec<u8>)>,
    /// Sorted the way the registry sorts.
    children: Vec<ModelKey>,
}

/// The form in which the registry compares names. The names of this test
/// keep to characters whose upper case is the same in Rust and in Windows.
fn folded(name: &str) -> Vec<u16> {
    name.to_uppercase().encode_utf16().collect()
}

impl ModelKey {
    fn child(&self, name: &str) -> Option<usize> {
        self.children
            .iter()
            .position(|child| folded(&child.name) == folded(name))
    }

    fn at(&mut self, path: &[usize]) -> &mut ModelKey {
        path.iter()
            .fold(self, |key, &index| &mut key.children[index])
    }

    fn create(&mut self, name: &str) -> usize {
        if let Some(index) = self.child(name) {
            return index;
        }
        let index = self
            .children
            .partition_point(|child| folded(&child.name) < folded(name));
        self.children.insert(
            index,
            ModelKey {
                name: name.to_owned(),
                ..ModelKey::default()
            },
        );
        index
    }

    fn value(&self, name: &str) -> Option<usize> {
        self.values
            .iter()
            .position(|(existing, _, _)| folded(existing) == folded(name))
    }

    fn count(&self) -> (u64, u64) {
        self.children
            .iter()
            .map(ModelKey::count)
            .fold((1, self.values.len() as u64), |sum, part| {
                (sum.0 + part.0, sum.1 + part.1)
            })
    }
}

/// What the hive holds below `key`, in the form of the model.
fn read(hive: &Hive, key: Key) -> ModelKey {
    let info = hive.key_info(key).unwrap();
    let children: Vec<ModelKey> = hive
        .subkeys(key)
        .unwrap()
        .into_iter()
        .map(|child| {
            assert_eq!(hive.key_info(child).unwrap().parent, Some(key));
            read(hive, child)
        })
        .collect();
    let values = hive.values(key).unwrap();
    assert_eq!(info.subkey_count as usize, children.len());
    assert_eq!(info.value_count as usize, values.len());
    ModelKey {
        name: info.name,
        values: values
            .into_iter()
            .map(|value| (value.name, value.value_type.0, value.data))
            .collect(),
        children,
    }
}

const KEY_NAMES: &[&str] = &[
    "a",
    "A",
    "b",
    "B2",
    "key",
    "KEY",
    "Key two",
    "{01de5a27-8705-40db-bad6-96fa5187d4a6}",
    "{7619DCC9-FAFE-11D9-B411-000476EBA25F}",
    "16000048",
    "1600004A",
    "Elements",
    "éclair",
    "ÉCLAIR",
    "Über",
    "日本",
    "日本語",
    "z",
    "~",
    " space",
    "a_",
    "aZ",
    "a0",
];
const VALUE_NAMES: &[&str] = &[
    "",
    "Element",
    "ELEMENT",
    "Type",
    "v",
    "V",
    "a longer name of a value",
    "höhe",
    "名前",
    "x",
];
const SIZES: &[usize] = &[
    0, 1, 2, 3, 4, 5, 6, 8, 12, 16, 17, 100, 250, 1000, 3000, 4088, 4089, 9000,
];
const LARGE_SIZES: &[usize] = &[16_344, 16_345, 20_000, 32_688, 32_689, 50_000];

/// Walks down from the root by random choices and returns the way.
fn random_path(random: &mut Random, model: &ModelKey) -> Vec<usize> {
    let mut path = Vec::new();
    let mut key = model;
    while !key.children.is_empty() && random.below(3) != 0 {
        let index = random.below(key.children.len());
        path.push(index);
        key = &key.children[index];
    }
    path
}

fn open(hive: &Hive, model: &ModelKey, path: &[usize]) -> Key {
    let mut key = hive.root();
    let mut node = model;
    for &index in path {
        node = &node.children[index];
        // Looked up by a name in another case than the stored one.
        let name = if index % 2 == 0 {
            node.name.to_uppercase()
        } else {
            node.name.clone()
        };
        key = hive
            .open_key(key, &name)
            .unwrap()
            .expect("the model has this key");
    }
    key
}

fn check(hive: &Hive, model: &ModelKey) {
    let mut found = read(hive, hive.root());
    // The root key has whatever name the hive gave it.
    found.name.clear();
    assert_eq!(&found, model);
    let summary = hive.verify().unwrap();
    assert_eq!((summary.keys, summary.values), model.count());
    assert_eq!(summary.unreferenced_cells, 0);
}

fn run(seed: u64, minor: u32, steps: usize) {
    let mut random = Random(seed);
    let mut hive = Hive::create(minor).unwrap();
    let mut model = ModelKey::default();
    // The file that the hive is written to and read from now and then.
    let mut file = Cursor::new(Vec::new());
    hive.write_to(&mut file).unwrap();
    let empty = hive.verify().unwrap();

    for step in 0..steps {
        let path = random_path(&mut random, &model);
        let key = open(&hive, &model, &path);
        match random.below(100) {
            0..28 => {
                // A path of one to three names, some of which exist already.
                let names: Vec<&str> = (0..1 + random.below(3))
                    .map(|_| *random.pick(KEY_NAMES))
                    .collect();
                let created = hive.create_key(key, &names.join("\\")).unwrap();
                let mut node = model.at(&path);
                for name in &names {
                    let index = node.create(name);
                    node = &mut node.children[index];
                }
                assert_eq!(folded(&hive.key_name(created).unwrap()), folded(&node.name));
            }
            28..38 => {
                let Some((&last, parent)) = path.split_last() else {
                    assert!(matches!(hive.delete_key(key), Err(Error::RootKey)));
                    continue;
                };
                hive.delete_key(key).unwrap();
                model.at(parent).children.remove(last);
            }
            38..75 => {
                let name = *random.pick(VALUE_NAMES);
                let len = if random.below(12) == 0 {
                    *random.pick(LARGE_SIZES)
                } else {
                    *random.pick(SIZES)
                };
                let data = pattern(len, step);
                let value_type = *random.pick(&[0u32, 1, 3, 4, 7, 11, 0xFFFF_FFFF]);
                hive.set_value(key, name, ValueType(value_type), &data)
                    .unwrap();
                let node = model.at(&path);
                match node.value(name) {
                    // The value keeps its place and the spelling of its name.
                    Some(index) => {
                        node.values[index].1 = value_type;
                        node.values[index].2 = data;
                    }
                    None => node.values.push((name.to_owned(), value_type, data)),
                }
            }
            75..87 => {
                let name = *random.pick(VALUE_NAMES);
                let node = model.at(&path);
                let index = node.value(name);
                assert_eq!(hive.delete_value(key, name).unwrap(), index.is_some());
                if let Some(index) = index {
                    node.values.remove(index);
                }
            }
            87..91 => {
                // Written as a whole and taken from its bytes again.
                hive.write_to(&mut file).unwrap();
                hive = Hive::from_bytes(hive.into_bytes()).unwrap();
            }
            91..95 => {
                // Through the file: only the changes are written, and what
                // is read back is the same hive.
                hive.write_changes_to(&mut file).unwrap();
                assert!(file.get_ref() == hive.as_bytes());
                hive = Hive::read_from(&mut file).unwrap();
            }
            _ => {
                // Edits that are refused leave no trace.
                let before = hive.as_bytes().to_vec();
                assert!(matches!(
                    hive.create_key(key, r"fine\also fine\\not fine"),
                    Err(Error::InvalidKeyName(_))
                ));
                let too_long = "n".repeat(16_384);
                assert!(matches!(
                    hive.set_value(key, &too_long, ValueType::BINARY, &[1]),
                    Err(Error::ValueNameTooLong(16_384))
                ));
                assert!(hive.as_bytes() == before);
            }
        }
        if step % 8 == 0 || step + 1 == steps {
            check(&hive, &model);
        }
    }

    // With everything deleted, the hive holds what a new one holds.
    for index in (0..model.children.len()).rev() {
        hive.delete_key(open(&hive, &model, &[index])).unwrap();
        model.children.remove(index);
    }
    let root = hive.root();
    for (name, _, _) in std::mem::take(&mut model.values) {
        assert!(hive.delete_value(root, &name).unwrap());
    }
    check(&hive, &model);
    let summary = hive.verify().unwrap();
    assert_eq!((summary.keys, summary.cells), (empty.keys, empty.cells));
}

#[test]
fn random_edits_match_the_model_in_every_format() {
    for minor in 3..=6 {
        for seed in 1u64..=3 {
            run(
                seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + u64::from(minor),
                minor,
                600,
            );
        }
    }
}

#[test]
fn a_long_run_of_random_edits_matches_the_model() {
    run(0xC0FF_EE00_1234_5678, 5, 3000);
    run(0x0BAD_5EED_8765_4321, 3, 3000);
}

#[test]
fn many_keys_in_random_order_stay_sorted() {
    for (minor, seed) in [(3, 11u64), (5, 12)] {
        let mut random = Random(seed);
        let mut hive = Hive::create(minor).unwrap();
        let root = hive.root();
        let parent = hive.create_key(root, "Many").unwrap();
        let mut present = std::collections::BTreeSet::new();
        let name = |index: usize| format!("Key{index:04}");

        // Enough keys for several lists, with gaps torn into them again
        // and again, so that lists fill up, are cut in two and run empty.
        for round in 0..6 {
            for _ in 0..600 {
                let index = random.below(1800);
                let spelled = if random.below(2) == 0 {
                    name(index).to_uppercase()
                } else {
                    name(index)
                };
                hive.create_key(parent, &spelled).unwrap();
                present.insert(index);
            }
            let low = random.below(1500);
            for index in low..low + 150 + round * 40 {
                if present.remove(&index) {
                    let key = hive.open_key(parent, &name(index)).unwrap().unwrap();
                    hive.delete_key(key).unwrap();
                } else {
                    assert_eq!(hive.open_key(parent, &name(index)).unwrap(), None);
                }
            }

            let summary = hive.verify().unwrap();
            assert_eq!(summary.keys, present.len() as u64 + 2);
            assert_eq!(summary.unreferenced_cells, 0);
            let listed: Vec<String> = hive
                .subkeys(parent)
                .unwrap()
                .into_iter()
                .map(|key| hive.key_name(key).unwrap().to_uppercase())
                .collect();
            let expected: Vec<String> = present
                .iter()
                .map(|&index| name(index).to_uppercase())
                .collect();
            assert_eq!(listed, expected);
            hive = Hive::from_bytes(hive.into_bytes()).unwrap();
        }
        assert!(present.len() > 1014, "{}", present.len());
    }
}
