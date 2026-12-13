//! Registry values and the encodings of their data.

use std::fmt;

/// The type of a registry value.
///
/// A hive stores the type as a plain number and does not restrict it to the
/// well-known ones, so this is a number with names for the usual values and
/// not an enumeration.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ValueType(pub u32);

impl ValueType {
    /// `REG_NONE`: no defined type.
    pub const NONE: ValueType = ValueType(0);
    /// `REG_SZ`: text as UTF-16LE with a terminating NUL.
    pub const SZ: ValueType = ValueType(1);
    /// `REG_EXPAND_SZ`: text with references to environment variables.
    pub const EXPAND_SZ: ValueType = ValueType(2);
    /// `REG_BINARY`: bytes.
    pub const BINARY: ValueType = ValueType(3);
    /// `REG_DWORD`: a 32-bit number, little-endian.
    pub const DWORD: ValueType = ValueType(4);
    /// `REG_DWORD_BIG_ENDIAN`: a 32-bit number, big-endian.
    pub const DWORD_BIG_ENDIAN: ValueType = ValueType(5);
    /// `REG_LINK`: the target of a symbolic link, as UTF-16LE.
    pub const LINK: ValueType = ValueType(6);
    /// `REG_MULTI_SZ`: a list of texts, each with a terminating NUL, and one
    /// more NUL after the last.
    pub const MULTI_SZ: ValueType = ValueType(7);
    /// `REG_RESOURCE_LIST`.
    pub const RESOURCE_LIST: ValueType = ValueType(8);
    /// `REG_FULL_RESOURCE_DESCRIPTOR`.
    pub const FULL_RESOURCE_DESCRIPTOR: ValueType = ValueType(9);
    /// `REG_RESOURCE_REQUIREMENTS_LIST`.
    pub const RESOURCE_REQUIREMENTS_LIST: ValueType = ValueType(10);
    /// `REG_QWORD`: a 64-bit number, little-endian.
    pub const QWORD: ValueType = ValueType(11);

    fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            0 => "REG_NONE",
            1 => "REG_SZ",
            2 => "REG_EXPAND_SZ",
            3 => "REG_BINARY",
            4 => "REG_DWORD",
            5 => "REG_DWORD_BIG_ENDIAN",
            6 => "REG_LINK",
            7 => "REG_MULTI_SZ",
            8 => "REG_RESOURCE_LIST",
            9 => "REG_FULL_RESOURCE_DESCRIPTOR",
            10 => "REG_RESOURCE_REQUIREMENTS_LIST",
            11 => "REG_QWORD",
            _ => return None,
        })
    }
}

impl fmt::Display for ValueType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "type {:#X}", self.0),
        }
    }
}

impl fmt::Debug for ValueType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A value of a key: a name, a type and the data as it is stored.
///
/// The value without a name is the default value of the key.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Value {
    /// The name. Empty for the default value of the key.
    pub name: String,
    /// The type.
    pub value_type: ValueType,
    /// The data, not interpreted.
    pub data: Vec<u8>,
}

impl Value {
    /// The text of a `REG_SZ`, `REG_EXPAND_SZ` or `REG_LINK` value, without
    /// the NULs at its end. `None` for another type.
    ///
    /// An unpaired surrogate and an odd last byte become U+FFFD.
    pub fn as_string(&self) -> Option<String> {
        match self.value_type {
            ValueType::SZ | ValueType::EXPAND_SZ | ValueType::LINK => {
                let text = decode_utf16(&self.data);
                Some(text.trim_end_matches('\0').to_owned())
            }
            _ => None,
        }
    }

    /// The texts of a `REG_MULTI_SZ` value. `None` for another type.
    ///
    /// The list ends at the first empty text, which is how the end is marked,
    /// or at the end of the data.
    pub fn as_multi_string(&self) -> Option<Vec<String>> {
        if self.value_type != ValueType::MULTI_SZ {
            return None;
        }
        let text = decode_utf16(&self.data);
        Some(
            text.split('\0')
                .take_while(|part| !part.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    }

    /// The number of a `REG_DWORD` or `REG_DWORD_BIG_ENDIAN` value of four
    /// bytes. `None` for another type or size.
    pub fn as_u32(&self) -> Option<u32> {
        let bytes: [u8; 4] = self.data.as_slice().try_into().ok()?;
        match self.value_type {
            ValueType::DWORD => Some(u32::from_le_bytes(bytes)),
            ValueType::DWORD_BIG_ENDIAN => Some(u32::from_be_bytes(bytes)),
            _ => None,
        }
    }

    /// The number of a `REG_QWORD` value of eight bytes. `None` for another
    /// type or size.
    pub fn as_u64(&self) -> Option<u64> {
        let bytes: [u8; 8] = self.data.as_slice().try_into().ok()?;
        (self.value_type == ValueType::QWORD).then(|| u64::from_le_bytes(bytes))
    }
}

fn decode_utf16(data: &[u8]) -> String {
    // The bounds are those of `data`, so this cannot fail.
    wpi_bytes::text::read_utf16le(data, 0, data.len()).unwrap_or_default()
}

/// Encodes text as the data of a `REG_SZ` value: UTF-16LE with a terminating
/// NUL.
pub fn string_data(text: &str) -> Vec<u8> {
    let mut data = wpi_bytes::text::utf16le_bytes(text);
    data.extend_from_slice(&[0, 0]);
    data
}

/// Encodes texts as the data of a `REG_MULTI_SZ` value: each text with a
/// terminating NUL, and one more NUL after the last.
///
/// An empty list becomes two NULs, as DiscUtils writes it, so that the data
/// is never shorter than one terminator.
pub fn multi_string_data<S: AsRef<str>>(texts: &[S]) -> Vec<u8> {
    let mut data = Vec::new();
    for text in texts {
        data.extend(wpi_bytes::text::utf16le_bytes(text.as_ref()));
        data.extend_from_slice(&[0, 0]);
    }
    if texts.is_empty() {
        data.extend_from_slice(&[0, 0]);
    }
    data.extend_from_slice(&[0, 0]);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(value_type: ValueType, data: &[u8]) -> Value {
        Value {
            name: "v".to_owned(),
            value_type,
            data: data.to_vec(),
        }
    }

    #[test]
    fn types_have_their_windows_names() {
        assert_eq!(ValueType::SZ.to_string(), "REG_SZ");
        assert_eq!(ValueType::QWORD.to_string(), "REG_QWORD");
        assert_eq!(ValueType(0x1234).to_string(), "type 0x1234");
        assert_eq!(format!("{:?}", ValueType::BINARY), "REG_BINARY");
    }

    #[test]
    fn text_round_trips() {
        let data = string_data("BCD00000000");
        assert_eq!(data.len(), 24);
        assert_eq!(
            value(ValueType::SZ, &data).as_string().as_deref(),
            Some("BCD00000000")
        );
        assert_eq!(
            value(ValueType::EXPAND_SZ, &data).as_string().as_deref(),
            Some("BCD00000000")
        );
        assert_eq!(value(ValueType::BINARY, &data).as_string(), None);
        // No terminator, an odd byte, nothing at all.
        assert_eq!(
            value(ValueType::SZ, &[b'a', 0]).as_string().as_deref(),
            Some("a")
        );
        assert_eq!(
            value(ValueType::SZ, &[b'a', 0, 7]).as_string().as_deref(),
            Some("a\u{FFFD}")
        );
        assert_eq!(value(ValueType::SZ, &[]).as_string().as_deref(), Some(""));
    }

    #[test]
    fn lists_of_text_round_trip() {
        let data = multi_string_data(&["one", "two"]);
        assert_eq!(data.len(), (3 + 1 + 3 + 1 + 1) * 2);
        assert_eq!(
            value(ValueType::MULTI_SZ, &data).as_multi_string(),
            Some(vec!["one".to_owned(), "two".to_owned()])
        );
        let empty = multi_string_data::<&str>(&[]);
        assert_eq!(empty, [0, 0, 0, 0]);
        assert_eq!(
            value(ValueType::MULTI_SZ, &empty).as_multi_string(),
            Some(Vec::new())
        );
        assert_eq!(
            value(ValueType::MULTI_SZ, &[]).as_multi_string(),
            Some(Vec::new())
        );
        assert_eq!(value(ValueType::SZ, &data).as_multi_string(), None);
    }

    #[test]
    fn numbers_need_their_type_and_size() {
        assert_eq!(
            value(ValueType::DWORD, &[1, 2, 3, 4]).as_u32(),
            Some(0x0403_0201)
        );
        assert_eq!(
            value(ValueType::DWORD_BIG_ENDIAN, &[1, 2, 3, 4]).as_u32(),
            Some(0x0102_0304)
        );
        assert_eq!(value(ValueType::DWORD, &[1, 2, 3]).as_u32(), None);
        assert_eq!(value(ValueType::BINARY, &[1, 2, 3, 4]).as_u32(), None);
        assert_eq!(
            value(ValueType::QWORD, &[1, 0, 0, 0, 0, 0, 0, 0x80]).as_u64(),
            Some(0x8000_0000_0000_0001)
        );
        assert_eq!(value(ValueType::QWORD, &[1, 2, 3, 4]).as_u64(), None);
    }
}
