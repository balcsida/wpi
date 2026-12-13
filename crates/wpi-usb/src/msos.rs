//! Microsoft OS 1.0 descriptors: what a device says about its interfaces
//! for the sake of Windows.
//!
//! A device that wants WinUSB without a driver package answers three extra
//! requests: the string descriptor 0xEE gives a vendor request code, the
//! extended compat ID descriptor names the function of each interface
//! (`WINUSB`, `MTP`, ...), and the extended properties descriptor of an
//! interface gives the device interface GUID that Windows registers for it.
//! Newer Lumias answer them, which is the surest way to find the interface
//! of the care connectivity protocol among the vendor-specific ones.
//!
//! The parsers here never fail loudly: data that is cut off or does not add
//! up means that nothing is known.

use std::collections::BTreeMap;

/// Index of the string descriptor that announces the OS descriptors.
pub const OS_STRING_INDEX: u8 = 0xEE;

/// `wIndex` of the request for the extended compat ID descriptor.
pub const COMPAT_ID_INDEX: u16 = 4;

/// `wIndex` of the request for the extended properties descriptor.
pub const PROPERTIES_INDEX: u16 = 5;

/// Most bytes asked for in one descriptor. A Lumia sends a few hundred.
pub const MAX_DESCRIPTOR_SIZE: usize = 4096;

/// Size of the header of the extended compat ID descriptor.
pub const COMPAT_ID_HEADER_SIZE: usize = 16;

/// Size of the header of the extended properties descriptor.
pub const PROPERTIES_HEADER_SIZE: usize = 10;

const SIGNATURE: &str = "MSFT100";
const COMPAT_SECTION_SIZE: usize = 24;

const REG_SZ: u32 = 1;
const REG_MULTI_SZ: u32 = 7;

/// The function that the extended compat ID descriptor names for one
/// interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatId {
    /// The first interface of the function.
    pub first_interface: u8,
    /// The compatible ID, such as `WINUSB` or `MTP`.
    pub compatible_id: String,
    /// The sub-compatible ID, often empty.
    pub sub_compatible_id: String,
}

/// What the OS descriptors of a device told. Empty when the device has none
/// or they could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsDescriptors {
    /// The functions of the extended compat ID descriptor.
    pub compat_ids: Vec<CompatId>,
    /// The device interface GUIDs per interface number.
    pub guids: BTreeMap<u8, Vec<String>>,
}

impl OsDescriptors {
    /// The compatible ID of an interface, if one is known and not empty.
    pub fn compat_id(&self, interface: u8) -> Option<&str> {
        self.compat_ids
            .iter()
            .find(|section| section.first_interface == interface)
            .map(|section| section.compatible_id.as_str())
            .filter(|id| !id.is_empty())
    }

    /// The device interface GUIDs of an interface; empty when none are known.
    pub fn guids(&self, interface: u8) -> &[String] {
        self.guids.get(&interface).map_or(&[], Vec::as_slice)
    }
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The vendor request code from the string descriptor 0xEE, or `None` when
/// the data is not that descriptor.
pub fn parse_os_string(data: &[u8]) -> Option<u8> {
    let length = usize::from(*data.first()?);
    if length < 18 || length > data.len() || data.get(1) != Some(&3) {
        return None;
    }
    let signature: Vec<u8> = SIGNATURE
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    if data.get(2..16)? != signature.as_slice() {
        return None;
    }
    data.get(16).copied()
}

/// The length a descriptor gives itself in its first four bytes, capped at
/// [`MAX_DESCRIPTOR_SIZE`]. `None` when the header is too short to tell.
pub fn declared_length(header: &[u8]) -> Option<usize> {
    let length = usize::try_from(u32_at(header, 0)?).ok()?;
    Some(length.min(MAX_DESCRIPTOR_SIZE))
}

/// An ASCII field padded with zeros, up to the first zero.
fn padded_ascii(field: &[u8]) -> Option<String> {
    let end = field
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(field.len());
    let text = &field[..end];
    text.is_ascii()
        .then(|| String::from_utf8_lossy(text).into_owned())
}

/// The functions of an extended compat ID descriptor. Empty when the data is
/// cut off or does not add up.
pub fn parse_compat_ids(data: &[u8]) -> Vec<CompatId> {
    parse_compat_ids_strict(data).unwrap_or_default()
}

fn parse_compat_ids_strict(data: &[u8]) -> Option<Vec<CompatId>> {
    let length = usize::try_from(u32_at(data, 0)?).ok()?;
    if u16_at(data, 6)? != COMPAT_ID_INDEX || length > data.len() {
        return None;
    }
    let count = usize::from(*data.get(8)?);
    if COMPAT_ID_HEADER_SIZE + count * COMPAT_SECTION_SIZE > length {
        return None;
    }
    (0..count)
        .map(|index| {
            let start = COMPAT_ID_HEADER_SIZE + index * COMPAT_SECTION_SIZE;
            let section = data.get(start..start + COMPAT_SECTION_SIZE)?;
            Some(CompatId {
                first_interface: section[0],
                compatible_id: padded_ascii(&section[2..10])?,
                sub_compatible_id: padded_ascii(&section[10..18])?,
            })
        })
        .collect()
}

/// UTF-16LE text without the zeros at its end.
fn utf16(data: &[u8]) -> Option<String> {
    let (pairs, rest) = data.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let text = String::from_utf16(&units).ok()?;
    Some(text.trim_end_matches('\0').to_owned())
}

/// The device interface GUIDs of an extended properties descriptor: the
/// values of `DeviceInterfaceGUID` and `DeviceInterfaceGUIDs`. Empty when
/// there are none, or when the data is cut off or does not add up.
pub fn parse_interface_guids(data: &[u8]) -> Vec<String> {
    parse_interface_guids_strict(data).unwrap_or_default()
}

fn parse_interface_guids_strict(data: &[u8]) -> Option<Vec<String>> {
    let length = usize::try_from(u32_at(data, 0)?).ok()?;
    if u16_at(data, 6)? != PROPERTIES_INDEX || length > data.len() {
        return None;
    }
    let data = &data[..length];
    let count = u16_at(data, 8)?;
    let mut offset = PROPERTIES_HEADER_SIZE;
    let mut guids = Vec::new();
    for _ in 0..count {
        let size = usize::try_from(u32_at(data, offset)?).ok()?;
        let property = data.get(offset..offset.checked_add(size)?)?;
        let data_type = u32_at(property, 4)?;
        let name_length = usize::from(u16_at(property, 8)?);
        let name = utf16(property.get(10..10 + name_length)?)?;
        let value_length = usize::try_from(u32_at(property, 10 + name_length)?).ok()?;
        let value_start = 14 + name_length;
        if value_start.checked_add(value_length)? != size {
            return None;
        }
        let wanted = name.eq_ignore_ascii_case("DeviceInterfaceGUID")
            || name.eq_ignore_ascii_case("DeviceInterfaceGUIDs");
        if wanted && (data_type == REG_SZ || data_type == REG_MULTI_SZ) {
            let value = utf16(&property[value_start..])?;
            guids.extend(
                value
                    .split('\0')
                    .map(str::trim)
                    .filter(|guid| !guid.is_empty())
                    .map(str::to_owned),
            );
        }
        offset += size;
    }
    Some(guids)
}

/// Whether two GUIDs are the same, in any case and with or without braces.
pub fn same_guid(a: &str, b: &str) -> bool {
    let bare = |guid: &str| {
        guid.trim()
            .trim_start_matches('{')
            .trim_end_matches('}')
            .to_owned()
    };
    bare(a).eq_ignore_ascii_case(&bare(b))
}

/// Asks a device for its OS descriptors without claiming an interface.
/// `interfaces` are the interfaces whose extended properties are asked for.
///
/// Every failure means only that less is known: a device without OS
/// descriptors stalls the requests, which is normal.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
pub(crate) fn read(device: &nusb::Device, interfaces: &[u8]) -> OsDescriptors {
    use std::time::Duration;

    use nusb::MaybeFuture;
    use nusb::transfer::{ControlIn, ControlType, Recipient, TransferError};

    const LIMIT: Duration = Duration::from_millis(500);
    const GET_DESCRIPTOR: u8 = 0x06;
    const STRING_DESCRIPTOR: u16 = 0x03;

    let ask = |control_type, recipient, request, value, index, length: usize| {
        device
            .control_in(
                ControlIn {
                    control_type,
                    recipient,
                    request,
                    value,
                    index,
                    length: u16::try_from(length).unwrap_or(u16::MAX),
                },
                LIMIT,
            )
            .wait()
    };
    // A descriptor that gives its length first: the header, then the whole.
    let whole = |recipient, code, value, index, header_size| {
        let header = ask(
            ControlType::Vendor,
            recipient,
            code,
            value,
            index,
            header_size,
        )?;
        match declared_length(&header) {
            Some(length) if length > header.len() => {
                ask(ControlType::Vendor, recipient, code, value, index, length)
            }
            _ => Ok(header),
        }
    };

    let mut found = OsDescriptors::default();
    let Some(code) = ask(
        ControlType::Standard,
        Recipient::Device,
        GET_DESCRIPTOR,
        (STRING_DESCRIPTOR << 8) | u16::from(OS_STRING_INDEX),
        0,
        18,
    )
    .ok()
    .and_then(|data| parse_os_string(&data)) else {
        return found;
    };
    if let Ok(data) = whole(
        Recipient::Device,
        code,
        0,
        COMPAT_ID_INDEX,
        COMPAT_ID_HEADER_SIZE,
    ) {
        found.compat_ids = parse_compat_ids(&data);
    }
    for &number in interfaces {
        match whole(
            Recipient::Interface,
            code,
            u16::from(number),
            PROPERTIES_INDEX,
            PROPERTIES_HEADER_SIZE,
        ) {
            Ok(data) => {
                let guids = parse_interface_guids(&data);
                if !guids.is_empty() {
                    found.guids.insert(number, guids);
                }
            }
            // A device that does not answer in time will not answer the
            // next interface either.
            Err(TransferError::Cancelled | TransferError::Disconnected) => break,
            Err(_) => {}
        }
    }
    found
}

/// On Windows nothing is asked: nusb sends control requests there only
/// through a claimed interface, and claiming one to learn which one to claim
/// would defeat the purpose. The order of
/// [`care_candidates`](crate::care::care_candidates) finds the interface
/// without the descriptors on the known phones.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "android")))]
pub(crate) fn read(_device: &nusb::Device, _interfaces: &[u8]) -> OsDescriptors {
    OsDescriptors::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16z(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn property(data_type: u32, name: &str, value: &[u8]) -> Vec<u8> {
        let name = utf16z(name);
        let size = 14 + name.len() + value.len();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(size as u32).to_le_bytes());
        bytes.extend_from_slice(&data_type.to_le_bytes());
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
        bytes.extend_from_slice(value);
        bytes
    }

    fn properties(list: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = list.concat();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&((10 + body.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(&0x0100u16.to_le_bytes());
        bytes.extend_from_slice(&5u16.to_le_bytes());
        bytes.extend_from_slice(&(list.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&body);
        bytes
    }

    fn compat(sections: &[(u8, &str)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&((16 + 24 * sections.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(&0x0100u16.to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.push(sections.len() as u8);
        bytes.extend_from_slice(&[0; 7]);
        for (interface, id) in sections {
            bytes.push(*interface);
            bytes.push(1);
            let mut field = [0u8; 8];
            field[..id.len()].copy_from_slice(id.as_bytes());
            bytes.extend_from_slice(&field);
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(&[0; 6]);
        }
        bytes
    }

    #[test]
    fn the_os_string_gives_the_vendor_code() {
        let mut data = vec![0x12, 0x03];
        data.extend("MSFT100".encode_utf16().flat_map(u16::to_le_bytes));
        data.extend([0x2A, 0x00]);
        assert_eq!(parse_os_string(&data), Some(0x2A));

        assert_eq!(parse_os_string(&data[..17]), None);
        let mut other = data.clone();
        other[2] = b'N';
        assert_eq!(parse_os_string(&other), None);
        let mut not_a_string = data;
        not_a_string[1] = 0x02;
        assert_eq!(parse_os_string(&not_a_string), None);
        assert_eq!(parse_os_string(&[]), None);
    }

    #[test]
    fn compat_ids_name_the_functions() {
        let data = compat(&[(0, "MTP"), (1, "WINUSB"), (3, "WINUSB")]);
        let ids = parse_compat_ids(&data);
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0].compatible_id, "MTP");
        assert_eq!(ids[2].first_interface, 3);
        assert_eq!(ids[2].compatible_id, "WINUSB");
        assert_eq!(ids[2].sub_compatible_id, "");

        let found = OsDescriptors {
            compat_ids: ids,
            ..OsDescriptors::default()
        };
        assert_eq!(found.compat_id(0), Some("MTP"));
        assert_eq!(found.compat_id(2), None);
    }

    #[test]
    fn cut_off_compat_ids_tell_nothing() {
        let data = compat(&[(0, "MTP"), (1, "WINUSB")]);
        for length in 0..data.len() {
            assert!(parse_compat_ids(&data[..length]).is_empty(), "{length}");
        }
        // A count that does not fit into the length it declares.
        let mut lying = data.clone();
        lying[8] = 5;
        assert!(parse_compat_ids(&lying).is_empty());
        let mut wrong_index = data;
        wrong_index[6] = 5;
        assert!(parse_compat_ids(&wrong_index).is_empty());
    }

    #[test]
    fn interface_guids_are_found_in_both_forms() {
        let single = properties(&[
            property(1, "Label", &utf16z("Care")),
            property(
                1,
                "DeviceInterfaceGUID",
                &utf16z("{08324F9C-B621-435C-859B-AE4652481B7C}"),
            ),
        ]);
        assert_eq!(
            parse_interface_guids(&single),
            ["{08324F9C-B621-435C-859B-AE4652481B7C}"]
        );

        let mut multi = utf16z("{7EAFF726-34CC-4204-B09D-F95471B873CF}");
        multi.extend(utf16z("{0FD3B15C-D457-45D8-A779-C2B2C9F9D0FD}"));
        multi.extend([0, 0]);
        let data = properties(&[property(7, "DeviceInterfaceGUIDs", &multi)]);
        assert_eq!(
            parse_interface_guids(&data),
            [
                "{7EAFF726-34CC-4204-B09D-F95471B873CF}",
                "{0FD3B15C-D457-45D8-A779-C2B2C9F9D0FD}"
            ]
        );

        // Another type than a string is not a GUID.
        let binary = properties(&[property(3, "DeviceInterfaceGUID", &[1, 2, 3, 4])]);
        assert!(parse_interface_guids(&binary).is_empty());
    }

    #[test]
    fn cut_off_or_inconsistent_properties_tell_nothing() {
        let data = properties(&[property(
            1,
            "DeviceInterfaceGUID",
            &utf16z("{08324F9C-B621-435C-859B-AE4652481B7C}"),
        )]);
        for length in 0..data.len() {
            assert!(
                parse_interface_guids(&data[..length]).is_empty(),
                "{length}"
            );
        }
        // A property whose size does not match its parts.
        let mut wrong_size = data.clone();
        wrong_size[10] += 2;
        wrong_size[0] += 2;
        wrong_size.extend([0, 0]);
        assert!(parse_interface_guids(&wrong_size).is_empty());
        // More properties counted than there are.
        let mut too_many = data;
        too_many[8] = 2;
        assert!(parse_interface_guids(&too_many).is_empty());
        // A huge declared size does not panic.
        let mut huge = properties(&[]);
        huge[8] = 1;
        huge.extend(u32::MAX.to_le_bytes());
        huge[0] = huge.len() as u8;
        assert!(parse_interface_guids(&huge).is_empty());
    }

    #[test]
    fn declared_lengths_are_capped() {
        assert_eq!(declared_length(&[0x40, 0, 0, 0, 0, 1]), Some(0x40));
        assert_eq!(
            declared_length(&[0xFF, 0xFF, 0xFF, 0x7F]),
            Some(MAX_DESCRIPTOR_SIZE)
        );
        assert_eq!(declared_length(&[1, 2, 3]), None);
    }

    #[test]
    fn guids_compare_in_any_case_with_or_without_braces() {
        assert!(same_guid(
            "{08324F9C-B621-435C-859B-AE4652481B7C}",
            "08324f9c-b621-435c-859b-ae4652481b7c"
        ));
        assert!(!same_guid(
            "{08324F9C-B621-435C-859B-AE4652481B7C}",
            "{0FD3B15C-D457-45D8-A779-C2B2C9F9D0FD}"
        ));
    }
}
