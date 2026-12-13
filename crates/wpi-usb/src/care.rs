//! Which interface of a running phone carries the care connectivity
//! protocol (the JSON-RPC interface of normal and label mode).
//!
//! A running Lumia is a composite device: MTP, IP over USB, and one or two
//! vendor-specific interfaces of its own. The original tool tells them apart
//! by the device interface GUID that Windows registers for each: a WP8.0
//! phone has only the "old combi" interface, a WP8.1 or Windows 10 Mobile
//! phone has an old one that does not answer and a new one that must be used
//! (`PhoneNotifierViewModel.cs`). Newer phones give that GUID themselves in
//! their Microsoft OS descriptors (see [`crate::msos`]); where it cannot be
//! read, the last vendor-specific interface is the right one on every known
//! phone (2 on WP8.0 phones, 3 on newer ones).
//!
//! Nothing here talks to a device.

use crate::msos::same_guid;

/// The interface of a Lumia in normal mode, as the Lumia drivers register it.
pub const LUMIA_NORMAL_GUID: &str = "{08324F9C-B621-435C-859B-AE4652481B7C}";
/// The "new combi" interface of WP8.1 and Windows 10 Mobile phones.
pub const NEW_COMBI_GUID: &str = "{7EAFF726-34CC-4204-B09D-F95471B873CF}";
/// The "old combi" interface. The only one on WP8.0 phones; newer phones
/// have it as well, but it does not answer there.
pub const OLD_COMBI_GUID: &str = "{0FD3B15C-D457-45D8-A779-C2B2C9F9D0FD}";
/// IP over USB, which is not the care connectivity protocol.
pub const IP_OVER_USB_GUID: &str = "{26FEDC4E-6AC3-4241-9E4D-E3D4B2C5C534}";

/// What is known about one interface of the active configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InterfaceFacts {
    /// Number of the interface.
    pub number: u8,
    /// Class code of its first alternate setting.
    pub class: u8,
    /// Whether it has a bulk pipe towards the host.
    pub bulk_in: bool,
    /// Whether it has a bulk pipe towards the device.
    pub bulk_out: bool,
    /// Its compatible ID from the Microsoft OS descriptors, if known.
    pub compat_id: Option<String>,
    /// Its device interface GUIDs from the Microsoft OS descriptors; empty
    /// when none are known.
    pub guids: Vec<String>,
}

/// Why an interface was taken for the care connectivity protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CareReason {
    /// Its interface GUID is one of the current Lumia interface.
    InterfaceGuid,
    /// Its interface GUID is the one of WP8.0 phones.
    OldInterfaceGuid,
    /// Nothing identifies it; it is the vendor-specific interface with the
    /// highest number that is left.
    LastVendorSpecific,
}

impl CareReason {
    /// The reason in a few words, for messages.
    pub fn text(self) -> &'static str {
        match self {
            Self::InterfaceGuid => "identified by its interface GUID",
            Self::OldInterfaceGuid => "identified by the interface GUID of older phones",
            Self::LastVendorSpecific => "the last vendor-specific interface",
        }
    }
}

fn has_guid(interface: &InterfaceFacts, wanted: &[&str]) -> bool {
    interface
        .guids
        .iter()
        .any(|guid| wanted.iter().any(|known| same_guid(guid, known)))
}

/// Whether the interface is known to be something else than the protocol.
fn is_something_else(interface: &InterfaceFacts) -> bool {
    interface
        .compat_id
        .as_deref()
        .is_some_and(|id| id.eq_ignore_ascii_case("MTP"))
        || has_guid(interface, &[IP_OVER_USB_GUID])
}

/// The interfaces to try for the care connectivity protocol, in order, each
/// with the reason it is tried.
///
/// Only vendor-specific interfaces (class 0xFF) with a bulk pipe in each
/// direction count. Those with the GUID of the current Lumia interface come
/// first, then those with the GUID of WP8.0 phones, then the rest from the
/// highest number down. Interfaces known to be something else (MTP, IP over
/// USB) are left out, unless nothing else is left.
pub fn care_candidates(interfaces: &[InterfaceFacts]) -> Vec<(u8, CareReason)> {
    let mut usable: Vec<&InterfaceFacts> = interfaces
        .iter()
        .filter(|interface| interface.class == 0xFF && interface.bulk_in && interface.bulk_out)
        .collect();
    usable.sort_by_key(|interface| std::cmp::Reverse(interface.number));
    usable.dedup_by_key(|interface| interface.number);

    let mut chosen: Vec<(u8, CareReason)> = Vec::new();
    let take = |chosen: &mut Vec<(u8, CareReason)>,
                pick: &dyn Fn(&InterfaceFacts) -> bool,
                reason| {
        for interface in &usable {
            if pick(interface) && !chosen.iter().any(|(number, _)| *number == interface.number) {
                chosen.push((interface.number, reason));
            }
        }
    };
    take(
        &mut chosen,
        &|interface| has_guid(interface, &[LUMIA_NORMAL_GUID, NEW_COMBI_GUID]),
        CareReason::InterfaceGuid,
    );
    take(
        &mut chosen,
        &|interface| has_guid(interface, &[OLD_COMBI_GUID]),
        CareReason::OldInterfaceGuid,
    );
    take(
        &mut chosen,
        &|interface| !is_something_else(interface),
        CareReason::LastVendorSpecific,
    );
    if chosen.is_empty() {
        take(&mut chosen, &|_| true, CareReason::LastVendorSpecific);
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vendor(number: u8, guid: Option<&str>) -> InterfaceFacts {
        InterfaceFacts {
            number,
            class: 0xFF,
            bulk_in: true,
            bulk_out: true,
            compat_id: guid.map(|_| "WINUSB".to_owned()),
            guids: guid.map(str::to_owned).into_iter().collect(),
        }
    }

    fn mtp(known: bool) -> InterfaceFacts {
        InterfaceFacts {
            number: 0,
            class: 0x06,
            bulk_in: true,
            bulk_out: true,
            compat_id: known.then(|| "MTP".to_owned()),
            guids: Vec::new(),
        }
    }

    fn numbers(candidates: &[(u8, CareReason)]) -> Vec<u8> {
        candidates.iter().map(|(number, _)| *number).collect()
    }

    #[test]
    fn the_lumia_930_is_found_by_its_guid() {
        let interfaces = [
            mtp(true),
            vendor(1, Some(IP_OVER_USB_GUID)),
            vendor(2, Some("{31648E59-6FCB-4D81-9C97-D00999B0459A}")),
            vendor(3, Some("{08324f9c-b621-435c-859b-ae4652481b7c}")),
        ];
        let candidates = care_candidates(&interfaces);
        assert_eq!(candidates[0], (3, CareReason::InterfaceGuid));
        // IP over USB is left out, the unknown one stays as a fallback.
        assert_eq!(numbers(&candidates), [3, 2]);
    }

    #[test]
    fn without_descriptors_the_last_vendor_specific_interface_comes_first() {
        let interfaces = [
            mtp(false),
            vendor(1, None),
            vendor(2, None),
            vendor(3, None),
        ];
        let candidates = care_candidates(&interfaces);
        assert_eq!(candidates[0], (3, CareReason::LastVendorSpecific));
        assert_eq!(numbers(&candidates), [3, 2, 1]);
    }

    #[test]
    fn a_wp80_phone_with_three_interfaces_uses_the_third() {
        let interfaces = [mtp(false), vendor(1, None), vendor(2, None)];
        let candidates = care_candidates(&interfaces);
        assert_eq!(candidates[0], (2, CareReason::LastVendorSpecific));
        assert_eq!(numbers(&candidates), [2, 1]);
    }

    #[test]
    fn the_old_guid_comes_before_unknown_interfaces() {
        let interfaces = [
            mtp(true),
            vendor(1, None),
            vendor(2, Some(OLD_COMBI_GUID)),
            vendor(3, None),
        ];
        let candidates = care_candidates(&interfaces);
        assert_eq!(candidates[0], (2, CareReason::OldInterfaceGuid));
        assert_eq!(numbers(&candidates), [2, 3, 1]);
    }

    #[test]
    fn the_new_guid_wins_over_the_old_one() {
        let interfaces = [
            vendor(2, Some("0FD3B15C-D457-45D8-A779-C2B2C9F9D0FD")),
            vendor(3, Some(NEW_COMBI_GUID)),
        ];
        assert_eq!(
            care_candidates(&interfaces),
            [
                (3, CareReason::InterfaceGuid),
                (2, CareReason::OldInterfaceGuid)
            ]
        );
    }

    #[test]
    fn interfaces_without_both_bulk_pipes_or_of_another_class_do_not_count() {
        let mut no_out = vendor(3, Some(LUMIA_NORMAL_GUID));
        no_out.bulk_out = false;
        let mut other_class = vendor(4, None);
        other_class.class = 0x0A;
        let interfaces = [mtp(false), vendor(2, None), no_out, other_class];
        assert_eq!(
            care_candidates(&interfaces),
            [(2, CareReason::LastVendorSpecific)]
        );
        assert!(care_candidates(&[mtp(true)]).is_empty());
    }

    #[test]
    fn known_other_interfaces_are_kept_when_nothing_else_is_left() {
        let mut vendor_mtp = vendor(0, None);
        vendor_mtp.compat_id = Some("MTP".to_owned());
        let interfaces = [vendor_mtp, vendor(1, Some(IP_OVER_USB_GUID))];
        assert_eq!(numbers(&care_candidates(&interfaces)), [1, 0]);
    }
}
