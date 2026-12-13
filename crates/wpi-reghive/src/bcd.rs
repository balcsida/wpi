//! Boot configuration data (BCD): the store that the Windows boot manager
//! and its boot applications read their settings from.
//!
//! A BCD store is a registry hive. Each object of the store (a boot
//! application or a group of settings) is a key `Objects\{identifier}` with
//! two sub-keys: `Description`, whose value `Type` says what the object is,
//! and `Elements`, with one sub-key per setting. The name of that sub-key is
//! the identifier of the element as eight hex digits and its value `Element`
//! holds the setting. The second hex digit of an element identifier says how
//! the value is encoded, see [`ElementFormat`].
//!
//! On a Lumia the store is the file `EFI\Microsoft\Boot\BCD` on the FAT
//! partition EFIESP. Unlocking the boot loader sets the element
//! [`NO_INTEGRITY_CHECKS`] on two objects, relocking removes it again:
//! [`disable_integrity_checks`] and [`restore_integrity_checks`] do what
//! `LumiaPatchEFIESP`, `LumiaRelockUEFI` and the image commands of the
//! original do through DiscUtils.
//!
//! ```
//! # fn unlock(bcd: Vec<u8>) -> wpi_reghive::Result<Vec<u8>> {
//! use wpi_reghive::{Hive, bcd};
//!
//! let mut hive = Hive::from_bytes(bcd)?;
//! bcd::disable_integrity_checks(&mut hive)?;
//! # Ok(hive.into_bytes())
//! # }
//! ```

use wpi_bytes::Guid;

use crate::hive::{Hive, Key};
use crate::value::{Value, ValueType, multi_string_data, string_data};
use crate::{Error, Result};

/// The object of `mobilestartup.efi`, the boot application of Windows Phone
/// that shows the boot screen and starts the flash and reset applications:
/// `{01de5a27-8705-40db-bad6-96fa5187d4a6}`.
pub const MOBILE_STARTUP: Guid = Guid::from_bytes([
    0x27, 0x5A, 0xDE, 0x01, 0x05, 0x87, 0xDB, 0x40, 0xBA, 0xD6, 0x96, 0xFA, 0x51, 0x87, 0xD4, 0xA6,
]);

/// The object of the Windows loader (`winload.efi`):
/// `{7619dcc9-fafe-11d9-b411-000476eba25f}`.
pub const WINDOWS_LOADER: Guid = Guid::from_bytes([
    0xC9, 0xDC, 0x19, 0x76, 0xFE, 0xFA, 0xD9, 0x11, 0xB4, 0x11, 0x00, 0x04, 0x76, 0xEB, 0xA2, 0x5F,
]);

/// The element `nointegritychecks` (`BcdLibraryBoolean_DisableIntegrityChecks`):
/// when it is true, the boot application does not check the signatures of
/// what it loads.
pub const NO_INTEGRITY_CHECKS: u32 = 0x1600_0048;

const OBJECTS: &str = "Objects";
const DESCRIPTION: &str = "Description";
const ELEMENTS: &str = "Elements";
const ELEMENT_VALUE: &str = "Element";
const TYPE_VALUE: &str = "Type";

/// How the value of an element is encoded. The identifier of the element
/// carries it in bits 24 to 27.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ElementFormat {
    /// A device, such as a partition: binary data.
    Device = 1,
    /// A text.
    String = 2,
    /// The identifier of another object, as text.
    Object = 3,
    /// A list of identifiers of objects, as a list of texts.
    ObjectList = 4,
    /// A number: eight bytes of binary data.
    Integer = 5,
    /// A boolean: one byte of binary data.
    Boolean = 6,
    /// A list of numbers: binary data, eight bytes each.
    IntegerList = 7,
}

impl ElementFormat {
    /// The format that the identifier of an element asks for, or `None` for
    /// an identifier with an unknown format.
    pub fn of(element: u32) -> Option<ElementFormat> {
        Some(match (element >> 24) & 0xF {
            1 => ElementFormat::Device,
            2 => ElementFormat::String,
            3 => ElementFormat::Object,
            4 => ElementFormat::ObjectList,
            5 => ElementFormat::Integer,
            6 => ElementFormat::Boolean,
            7 => ElementFormat::IntegerList,
            _ => return None,
        })
    }
}

/// The value of an element.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ElementValue {
    /// A device, as the bytes of its description. They start with the
    /// identifier of an object with further options, which is all zero in
    /// most stores.
    Device(Vec<u8>),
    /// A text.
    String(String),
    /// The identifier of another object.
    Object(Guid),
    /// A list of identifiers of objects.
    ObjectList(Vec<Guid>),
    /// A number.
    Integer(u64),
    /// A boolean.
    Boolean(bool),
    /// A list of numbers.
    IntegerList(Vec<u64>),
}

impl ElementValue {
    /// How this value is encoded.
    pub fn format(&self) -> ElementFormat {
        match self {
            ElementValue::Device(_) => ElementFormat::Device,
            ElementValue::String(_) => ElementFormat::String,
            ElementValue::Object(_) => ElementFormat::Object,
            ElementValue::ObjectList(_) => ElementFormat::ObjectList,
            ElementValue::Integer(_) => ElementFormat::Integer,
            ElementValue::Boolean(_) => ElementFormat::Boolean,
            ElementValue::IntegerList(_) => ElementFormat::IntegerList,
        }
    }

    /// The registry value that holds this element value: the same types and
    /// bytes that DiscUtils writes.
    fn encode(&self) -> (ValueType, Vec<u8>) {
        match self {
            ElementValue::Device(bytes) => (ValueType::BINARY, bytes.clone()),
            ElementValue::String(text) => (ValueType::SZ, string_data(text)),
            ElementValue::Object(object) => (ValueType::SZ, string_data(&object_name(*object))),
            ElementValue::ObjectList(objects) => {
                let names: Vec<String> =
                    objects.iter().map(|&object| object_name(object)).collect();
                (ValueType::MULTI_SZ, multi_string_data(&names))
            }
            ElementValue::Integer(number) => (ValueType::BINARY, number.to_le_bytes().to_vec()),
            ElementValue::Boolean(flag) => (ValueType::BINARY, vec![u8::from(*flag)]),
            ElementValue::IntegerList(numbers) => (
                ValueType::BINARY,
                numbers
                    .iter()
                    .flat_map(|number| number.to_le_bytes())
                    .collect(),
            ),
        }
    }

    /// Reads an element value from its registry value. The formats that are
    /// binary data take the data of a value of any type.
    fn decode(format: ElementFormat, value: &Value) -> std::result::Result<Self, &'static str> {
        let data = value.data.as_slice();
        match format {
            ElementFormat::Device => Ok(ElementValue::Device(data.to_vec())),
            ElementFormat::String => value
                .as_string()
                .map(ElementValue::String)
                .ok_or("the value is not a text"),
            ElementFormat::Object => value
                .as_string()
                .ok_or("the value is not a text")?
                .parse()
                .map(ElementValue::Object)
                .map_err(|_| "the value is not the identifier of an object"),
            ElementFormat::ObjectList => value
                .as_multi_string()
                .ok_or("the value is not a list of texts")?
                .iter()
                .map(|name| name.parse())
                .collect::<std::result::Result<Vec<Guid>, _>>()
                .map(ElementValue::ObjectList)
                .map_err(|_| "the value holds a text that is not the identifier of an object"),
            ElementFormat::Integer => {
                // Windows writes eight bytes. DiscUtils takes fewer as well.
                let mut bytes = [0u8; 8];
                bytes
                    .get_mut(..data.len())
                    .ok_or("the value is longer than a number of 64 bits")?
                    .copy_from_slice(data);
                Ok(ElementValue::Integer(u64::from_le_bytes(bytes)))
            }
            ElementFormat::Boolean => data
                .first()
                .map(|&byte| ElementValue::Boolean(byte != 0))
                .ok_or("the value is empty"),
            ElementFormat::IntegerList => Ok(ElementValue::IntegerList(
                data.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|chunk| u64::from_le_bytes(*chunk))
                    .collect(),
            )),
        }
    }
}

/// The name of the key of an object: its identifier in braces.
fn object_name(object: Guid) -> String {
    format!("{{{object}}}")
}

/// The key `Objects` of the store.
fn objects_key(hive: &Hive) -> Result<Key> {
    hive.open_key(hive.root(), OBJECTS)?
        .ok_or(Error::NotBcd(OBJECTS))
}

/// The key of an object.
///
/// An object exists when it has a description, which is how DiscUtils sees
/// it (`Store.GetObject`).
fn object_key(hive: &Hive, object: Guid) -> Result<Key> {
    let key = hive
        .open_key(objects_key(hive)?, &object_name(object))?
        .ok_or(Error::BcdObjectNotFound(object))?;
    hive.open_key(key, DESCRIPTION)?
        .ok_or(Error::BcdObjectNotFound(object))?;
    Ok(key)
}

/// The key of an element of an object, if the object has the element.
fn element_key(hive: &Hive, object: Guid, element: u32) -> Result<Option<Key>> {
    let object = object_key(hive, object)?;
    hive.open_key(object, &format!("{ELEMENTS}\\{element:08X}"))
}

/// The identifiers of all objects of the store, in the order of the hive.
pub fn objects(hive: &Hive) -> Result<Vec<Guid>> {
    hive.subkeys(objects_key(hive)?)?
        .into_iter()
        .map(|key| {
            let name = hive.key_name(key)?;
            name.parse().map_err(|_| Error::BcdName(name, "object"))
        })
        .collect()
}

/// Whether the store has an object with this identifier.
pub fn has_object(hive: &Hive, object: Guid) -> Result<bool> {
    match object_key(hive, object) {
        Ok(_) => Ok(true),
        Err(Error::BcdObjectNotFound(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

/// The type of an object: `0x1...` for a boot application (`0x10200003` is a
/// Windows loader), `0x2...` for settings that other objects inherit,
/// `0x3...` for a device.
pub fn object_type(hive: &Hive, object: Guid) -> Result<u32> {
    let key = object_key(hive, object)?;
    hive.open_key(key, DESCRIPTION)?
        .map(|description| hive.value(description, TYPE_VALUE))
        .transpose()?
        .flatten()
        .and_then(|value| value.as_u32())
        .ok_or(Error::BcdObjectType(object))
}

/// The identifiers of the elements of an object, in the order of the hive.
pub fn elements(hive: &Hive, object: Guid) -> Result<Vec<u32>> {
    let object = object_key(hive, object)?;
    let Some(elements) = hive.open_key(object, ELEMENTS)? else {
        return Ok(Vec::new());
    };
    hive.subkeys(elements)?
        .into_iter()
        .map(|key| {
            let name = hive.key_name(key)?;
            u32::from_str_radix(&name, 16).map_err(|_| Error::BcdName(name, "element"))
        })
        .collect()
}

/// The value of an element of an object, or `None` when the object does not
/// have the element.
pub fn element(hive: &Hive, object: Guid, element: u32) -> Result<Option<ElementValue>> {
    let Some(key) = element_key(hive, object, element)? else {
        return Ok(None);
    };
    let problem = |problem| Error::BcdElement {
        object,
        element,
        problem,
    };
    let format = ElementFormat::of(element)
        .ok_or_else(|| problem("the identifier names no known kind of value"))?;
    let value = hive
        .value(key, ELEMENT_VALUE)?
        .ok_or_else(|| problem("the element has no value"))?;
    ElementValue::decode(format, &value)
        .map(Some)
        .map_err(problem)
}

/// Sets an element of an object, and creates it when the object does not
/// have it yet.
///
/// Fails with [`Error::BcdObjectNotFound`] when the store has no such object
/// and with [`Error::BcdFormatMismatch`] when the value is not of the kind
/// that the identifier of the element asks for.
pub fn set_element(
    hive: &mut Hive,
    object: Guid,
    element: u32,
    value: &ElementValue,
) -> Result<()> {
    if ElementFormat::of(element) != Some(value.format()) {
        return Err(Error::BcdFormatMismatch { element });
    }
    let (value_type, data) = value.encode();
    hive.transact(|hive| {
        let object = object_key(hive, object)?;
        let key = hive.create_key(object, &format!("{ELEMENTS}\\{element:08X}"))?;
        hive.set_value(key, ELEMENT_VALUE, value_type, &data)
    })
}

/// Removes an element from an object. Returns whether the object had it.
///
/// Fails with [`Error::BcdObjectNotFound`] when the store has no such object.
pub fn remove_element(hive: &mut Hive, object: Guid, element: u32) -> Result<bool> {
    match element_key(hive, object, element)? {
        Some(key) => hive.delete_key(key).map(|()| true),
        None => Ok(false),
    }
}

/// The change to the store that unlocking the boot loader of a Lumia makes:
/// sets [`NO_INTEGRITY_CHECKS`] to true on [`MOBILE_STARTUP`] and on
/// [`WINDOWS_LOADER`], so that both start the patched boot files.
///
/// Returns whether the store changed; it does not when both elements were
/// set already. Fails with [`Error::BcdObjectNotFound`], and changes nothing,
/// when one of the two objects is missing. (The original crashes with a null
/// reference in that case, after it has changed the first object.)
pub fn disable_integrity_checks(hive: &mut Hive) -> Result<bool> {
    let before = hive.generation();
    hive.transact(|hive| {
        for object in [MOBILE_STARTUP, WINDOWS_LOADER] {
            set_element(
                hive,
                object,
                NO_INTEGRITY_CHECKS,
                &ElementValue::Boolean(true),
            )?;
        }
        Ok(())
    })?;
    Ok(hive.generation() != before)
}

/// The change to the store that relocking the boot loader of a Lumia makes:
/// removes [`NO_INTEGRITY_CHECKS`] from [`MOBILE_STARTUP`] and from
/// [`WINDOWS_LOADER`].
///
/// Returns whether the store changed; it does not when neither object had
/// the element. Fails with [`Error::BcdObjectNotFound`], and changes nothing,
/// when one of the two objects is missing.
pub fn restore_integrity_checks(hive: &mut Hive) -> Result<bool> {
    let before = hive.generation();
    hive.transact(|hive| {
        for object in [MOBILE_STARTUP, WINDOWS_LOADER] {
            remove_element(hive, object, NO_INTEGRITY_CHECKS)?;
        }
        Ok(())
    })?;
    Ok(hive.generation() != before)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with the two objects that the boot loader unlock changes.
    fn store() -> Hive {
        let mut hive = Hive::create(5).unwrap();
        hive.set_time(Some(0x01D0_30AF_3578_5AA1));
        let root = hive.root();
        let description = hive.create_key(root, DESCRIPTION).unwrap();
        hive.set_value(
            description,
            "KeyName",
            ValueType::SZ,
            &string_data("BCD00000000"),
        )
        .unwrap();
        for (object, kind) in [
            (MOBILE_STARTUP, 0x1020_000Au32),
            (WINDOWS_LOADER, 0x1020_0003),
        ] {
            let key = hive
                .create_key(root, &format!("Objects\\{}", object_name(object)))
                .unwrap();
            let description = hive.create_key(key, DESCRIPTION).unwrap();
            hive.set_value(
                description,
                TYPE_VALUE,
                ValueType::DWORD,
                &kind.to_le_bytes(),
            )
            .unwrap();
            hive.create_key(key, ELEMENTS).unwrap();
        }
        // Read like a store from a file: the first edit starts a new state.
        let mut hive = Hive::from_bytes(hive.into_bytes()).unwrap();
        hive.set_time(Some(0x01D0_30AF_3578_5AA2));
        hive
    }

    #[test]
    fn the_well_known_identifiers_are_spelled_right() {
        assert_eq!(
            object_name(MOBILE_STARTUP),
            "{01de5a27-8705-40db-bad6-96fa5187d4a6}"
        );
        assert_eq!(
            object_name(WINDOWS_LOADER),
            "{7619dcc9-fafe-11d9-b411-000476eba25f}"
        );
        assert_eq!(
            ElementFormat::of(NO_INTEGRITY_CHECKS),
            Some(ElementFormat::Boolean)
        );
        assert_eq!(ElementFormat::of(0x1100_0001), Some(ElementFormat::Device));
        assert_eq!(
            ElementFormat::of(0x2700_0030),
            Some(ElementFormat::IntegerList)
        );
        assert_eq!(ElementFormat::of(0x1000_0001), None);
        assert_eq!(ElementFormat::of(0x1800_0001), None);
    }

    #[test]
    fn unlocking_sets_the_element_on_both_objects_and_relocking_removes_it() {
        let mut hive = store();
        let locked = hive.as_bytes().to_vec();
        assert_eq!(objects(&hive).unwrap(), [MOBILE_STARTUP, WINDOWS_LOADER]);
        assert_eq!(object_type(&hive, WINDOWS_LOADER).unwrap(), 0x1020_0003);
        assert_eq!(
            element(&hive, MOBILE_STARTUP, NO_INTEGRITY_CHECKS).unwrap(),
            None
        );

        assert!(disable_integrity_checks(&mut hive).unwrap());
        for object in [MOBILE_STARTUP, WINDOWS_LOADER] {
            assert_eq!(elements(&hive, object).unwrap(), [NO_INTEGRITY_CHECKS]);
            assert_eq!(
                element(&hive, object, NO_INTEGRITY_CHECKS).unwrap(),
                Some(ElementValue::Boolean(true))
            );
            // Stored as DiscUtils stores it: one byte of binary data in the
            // value `Element` of a key named with eight upper-case hex digits.
            let key = hive
                .open_key(
                    hive.root(),
                    &format!("Objects\\{}\\Elements\\16000048", object_name(object)),
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                hive.values(key).unwrap(),
                [Value {
                    name: "Element".to_owned(),
                    value_type: ValueType::BINARY,
                    data: vec![1],
                }]
            );
        }
        hive.verify().unwrap();

        // A second unlock finds nothing to do and leaves every byte alone.
        let unlocked = hive.as_bytes().to_vec();
        assert!(!disable_integrity_checks(&mut hive).unwrap());
        assert_eq!(hive.as_bytes(), unlocked);

        assert!(restore_integrity_checks(&mut hive).unwrap());
        for object in [MOBILE_STARTUP, WINDOWS_LOADER] {
            assert!(elements(&hive, object).unwrap().is_empty());
            assert_eq!(element(&hive, object, NO_INTEGRITY_CHECKS).unwrap(), None);
        }
        let summary = hive.verify().unwrap();
        assert_eq!(summary.unreferenced_cells, 0);
        let relocked = hive.as_bytes().to_vec();
        assert!(!restore_integrity_checks(&mut hive).unwrap());
        assert_eq!(hive.as_bytes(), relocked);

        // The same keys and values as before the unlock, in a hive that is
        // one state further.
        let before = Hive::from_bytes(locked).unwrap();
        assert_eq!(hive.sequence(), before.sequence() + 1);
        assert_eq!(hive.verify().unwrap(), before.verify().unwrap());
    }

    #[test]
    fn an_element_that_is_false_or_of_another_type_is_set_to_true() {
        let mut hive = store();
        set_element(
            &mut hive,
            MOBILE_STARTUP,
            NO_INTEGRITY_CHECKS,
            &ElementValue::Boolean(false),
        )
        .unwrap();
        let key = element_key(&hive, WINDOWS_LOADER, NO_INTEGRITY_CHECKS).unwrap();
        assert_eq!(key, None);
        let object = object_key(&hive, WINDOWS_LOADER).unwrap();
        let key = hive.create_key(object, "Elements\\16000048").unwrap();
        hive.set_value(key, "element", ValueType::DWORD, &[1, 0, 0, 0])
            .unwrap();

        assert!(disable_integrity_checks(&mut hive).unwrap());
        for object in [MOBILE_STARTUP, WINDOWS_LOADER] {
            let key = element_key(&hive, object, NO_INTEGRITY_CHECKS)
                .unwrap()
                .unwrap();
            let value = hive.value(key, "Element").unwrap().unwrap();
            assert_eq!((value.value_type, value.data), (ValueType::BINARY, vec![1]));
        }
    }

    #[test]
    fn a_missing_object_is_an_error_and_nothing_changes() {
        let mut hive = store();
        let loader = hive
            .open_key(
                hive.root(),
                &format!("Objects\\{}", object_name(WINDOWS_LOADER)),
            )
            .unwrap()
            .unwrap();
        hive.delete_key(loader).unwrap();
        let before = hive.as_bytes().to_vec();

        assert!(!has_object(&hive, WINDOWS_LOADER).unwrap());
        assert!(matches!(
            disable_integrity_checks(&mut hive),
            Err(Error::BcdObjectNotFound(object)) if object == WINDOWS_LOADER
        ));
        // The first object was changed before the second was missed. That is undone.
        assert_eq!(hive.as_bytes(), before);
        assert!(matches!(
            restore_integrity_checks(&mut hive),
            Err(Error::BcdObjectNotFound(_))
        ));
        assert!(matches!(
            elements(&hive, WINDOWS_LOADER),
            Err(Error::BcdObjectNotFound(_))
        ));
        assert_eq!(hive.as_bytes(), before);

        // An object without a description does not count, as in DiscUtils.
        let mut hive = store();
        let description = hive
            .open_key(
                hive.root(),
                &format!("Objects\\{}\\Description", object_name(MOBILE_STARTUP)),
            )
            .unwrap()
            .unwrap();
        hive.delete_key(description).unwrap();
        assert!(!has_object(&hive, MOBILE_STARTUP).unwrap());
        assert!(matches!(
            disable_integrity_checks(&mut hive),
            Err(Error::BcdObjectNotFound(object)) if object == MOBILE_STARTUP
        ));

        // A hive that is no store at all.
        let mut hive = Hive::create(5).unwrap();
        assert!(matches!(objects(&hive), Err(Error::NotBcd("Objects"))));
        assert!(matches!(
            disable_integrity_checks(&mut hive),
            Err(Error::NotBcd("Objects"))
        ));
    }

    #[test]
    fn every_format_round_trips() {
        let mut hive = store();
        let other: Guid = "{9dea862c-5cdd-4e70-acc1-f32b344d4795}".parse().unwrap();
        let device: Vec<u8> = (0..0x58).collect();
        let cases = [
            (0x1100_0001, ElementValue::Device(device)),
            (
                0x1200_0002,
                ElementValue::String(r"\Windows\System32\boot\winload.efi".to_owned()),
            ),
            (0x1200_0004, ElementValue::String(String::new())),
            (0x2300_0003, ElementValue::Object(other)),
            (
                0x1400_0006,
                ElementValue::ObjectList(vec![other, MOBILE_STARTUP]),
            ),
            (0x1400_0008, ElementValue::ObjectList(Vec::new())),
            (0x2500_0004, ElementValue::Integer(0x0123_4567_89AB_CDEF)),
            (0x1600_0010, ElementValue::Boolean(false)),
            (0x1600_0049, ElementValue::Boolean(true)),
            (0x1700_000A, ElementValue::IntegerList(vec![1, u64::MAX, 0])),
            (0x2700_0030, ElementValue::IntegerList(Vec::new())),
        ];
        for (id, value) in &cases {
            set_element(&mut hive, WINDOWS_LOADER, *id, value).unwrap();
        }
        hive.verify().unwrap();
        let hive = Hive::from_bytes(hive.into_bytes()).unwrap();
        for (id, value) in &cases {
            assert_eq!(
                element(&hive, WINDOWS_LOADER, *id).unwrap().as_ref(),
                Some(value),
                "{id:#010X}"
            );
        }
        let mut ids: Vec<u32> = cases.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        assert_eq!(elements(&hive, WINDOWS_LOADER).unwrap(), ids);

        // The registry values are the ones DiscUtils writes.
        let raw = |id: u32| {
            let key = element_key(&hive, WINDOWS_LOADER, id).unwrap().unwrap();
            let value = hive.value(key, "Element").unwrap().unwrap();
            (value.value_type, value.data)
        };
        assert_eq!(raw(0x1600_0049), (ValueType::BINARY, vec![1]));
        assert_eq!(
            raw(0x2500_0004),
            (
                ValueType::BINARY,
                vec![0xEF, 0xCD, 0xAB, 0x89, 0x67, 0x45, 0x23, 0x01]
            )
        );
        assert_eq!(
            raw(0x2300_0003),
            (
                ValueType::SZ,
                string_data("{9dea862c-5cdd-4e70-acc1-f32b344d4795}")
            )
        );
        assert_eq!(raw(0x1400_0006).0, ValueType::MULTI_SZ);
        assert_eq!(raw(0x1400_0006).1.len(), (38 + 1 + 38 + 1 + 1) * 2);
        assert_eq!(raw(0x1400_0008), (ValueType::MULTI_SZ, vec![0; 4]));
        assert_eq!(raw(0x1200_0004), (ValueType::SZ, vec![0, 0]));
    }

    #[test]
    fn a_value_of_the_wrong_kind_is_refused() {
        let mut hive = store();
        let before = hive.as_bytes().to_vec();
        assert!(matches!(
            set_element(
                &mut hive,
                MOBILE_STARTUP,
                NO_INTEGRITY_CHECKS,
                &ElementValue::Integer(1)
            ),
            Err(Error::BcdFormatMismatch {
                element: NO_INTEGRITY_CHECKS
            })
        ));
        assert!(matches!(
            set_element(
                &mut hive,
                MOBILE_STARTUP,
                0x1000_0001,
                &ElementValue::Boolean(true)
            ),
            Err(Error::BcdFormatMismatch { .. })
        ));
        assert_eq!(hive.as_bytes(), before);
    }

    #[test]
    fn elements_that_cannot_be_decoded_are_errors() {
        let mut hive = store();
        let object = object_key(&hive, MOBILE_STARTUP).unwrap();
        let mut put = |id: u32, value: Option<(ValueType, &[u8])>| {
            let key = hive
                .create_key(object, &format!("Elements\\{id:08X}"))
                .unwrap();
            if let Some((value_type, data)) = value {
                hive.set_value(key, "Element", value_type, data).unwrap();
            }
        };
        put(0x1600_0048, None);
        put(0x1600_0049, Some((ValueType::BINARY, &[])));
        put(0x1500_0007, Some((ValueType::BINARY, &[0; 9])));
        put(0x1500_000C, Some((ValueType::BINARY, &[7, 1])));
        put(0x1200_0002, Some((ValueType::BINARY, &[b'a', 0])));
        put(
            0x2300_0003,
            Some((ValueType::SZ, &string_data("not an object"))),
        );
        put(
            0x1400_0006,
            Some((
                ValueType::SZ,
                &string_data("{9dea862c-5cdd-4e70-acc1-f32b344d4795}"),
            )),
        );
        put(
            0x1400_0008,
            Some((ValueType::MULTI_SZ, &multi_string_data(&["nothing"]))),
        );
        put(
            0x1700_000A,
            Some((ValueType::BINARY, &[1, 0, 0, 0, 0, 0, 0, 0, 9, 9])),
        );
        put(0x1900_0001, Some((ValueType::BINARY, &[1])));

        let read = |id: u32| element(&hive, MOBILE_STARTUP, id);
        for id in [
            0x1600_0048u32,
            0x1600_0049,
            0x1500_0007,
            0x1200_0002,
            0x2300_0003,
            0x1400_0006,
            0x1400_0008,
            0x1900_0001,
        ] {
            assert!(
                matches!(read(id), Err(Error::BcdElement { element, .. }) if element == id),
                "{id:#010X}"
            );
        }
        // Fewer than eight bytes are a number, and bytes that do not make a
        // whole number at the end of a list are left out, as in DiscUtils.
        assert_eq!(
            read(0x1500_000C).unwrap(),
            Some(ElementValue::Integer(0x0107))
        );
        assert_eq!(
            read(0x1700_000A).unwrap(),
            Some(ElementValue::IntegerList(vec![1]))
        );
        assert_eq!(read(0x1500_00FF).unwrap(), None);

        // A key below `Elements` or `Objects` with another kind of name.
        let elements_key = hive.open_key(object, ELEMENTS).unwrap().unwrap();
        hive.create_key(elements_key, "Oddity").unwrap();
        assert!(matches!(
            elements(&hive, MOBILE_STARTUP),
            Err(Error::BcdName(name, "element")) if name == "Oddity"
        ));
        let objects_key = objects_key(&hive).unwrap();
        hive.create_key(objects_key, "{not-an-object}").unwrap();
        assert!(matches!(
            objects(&hive),
            Err(Error::BcdName(name, "object")) if name == "{not-an-object}"
        ));
    }

    #[test]
    fn an_object_without_a_readable_type_has_none() {
        let mut hive = store();
        let description = hive
            .open_key(
                hive.root(),
                &format!("Objects\\{}\\Description", object_name(MOBILE_STARTUP)),
            )
            .unwrap()
            .unwrap();
        hive.set_value(description, TYPE_VALUE, ValueType::SZ, &string_data("x"))
            .unwrap();
        assert!(matches!(
            object_type(&hive, MOBILE_STARTUP),
            Err(Error::BcdObjectType(object)) if object == MOBILE_STARTUP
        ));
        hive.delete_value(description, TYPE_VALUE).unwrap();
        assert!(matches!(
            object_type(&hive, MOBILE_STARTUP),
            Err(Error::BcdObjectType(_))
        ));
        // The unlock does not need the type.
        assert!(disable_integrity_checks(&mut hive).unwrap());
    }
}
