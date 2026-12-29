//! The phones that are plugged in, for the tests that take one after the
//! other, and the names that tell them apart.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use crate::Phone;

/// A phone that is plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluggedIn {
    /// What `--socket` takes.
    pub socket: String,
    /// Such as `RM-1040`. Only Windows on the phone tells it.
    pub product_type: Option<String>,
    /// The USB port, when the type alone does not tell this phone from the
    /// others.
    pub(crate) port: Option<String>,
    /// Whether it is the only phone.
    pub(crate) alone: bool,
}

impl PluggedIn {
    /// The phones with these sockets and types, in the order of the sockets.
    pub fn all(mut found: Vec<(String, Option<String>)>) -> Vec<Self> {
        found.sort();
        let alone = found.len() == 1;
        let phone = |(socket, product_type): &(String, Option<String>)| {
            let same_type = || {
                found
                    .iter()
                    .filter(|(other, its_type)| other != socket && its_type == product_type)
            };
            let (bus, port) = socket.rsplit_once(':').unwrap_or(("", socket));
            let port = if same_type().any(|(other, _)| other.ends_with(&format!(":{port}"))) {
                // The same port of two buses. On Windows a bus has brackets.
                let bus: String = bus.chars().filter(char::is_ascii_alphanumeric).collect();
                format!("{bus}-{port}")
            } else {
                port.to_owned()
            };
            let needs_port = !alone && product_type.is_none() || same_type().next().is_some();
            PluggedIn {
                socket: socket.clone(),
                product_type: product_type.clone(),
                port: needs_port.then_some(port),
                alone,
            }
        };
        found.iter().map(phone).collect()
    }

    /// The phones on USB. Waits for the first one: it can still be restarting
    /// after the test before.
    fn on_usb() -> Vec<Self> {
        for second in 0..120 {
            let phones = wpi_usb::list_phones().expect("the USB devices can be listed");
            if !phones.is_empty() {
                let found = phones.iter().map(|device| {
                    let mut phone = Phone::default();
                    phone.learn_name(device.product().unwrap_or_default());
                    (device.socket(), phone.product_type)
                });
                return Self::all(found.collect());
            }
            if second == 0 {
                println!("Waiting for a phone on USB...");
            }
            sleep(Duration::from_secs(1));
        }
        Vec::new()
    }

    /// The folder for the logs of this phone: `folder` itself for the only
    /// phone, else one in it.
    pub fn folder(&self, folder: &Path) -> PathBuf {
        if self.alone {
            return folder.to_owned();
        }
        let port = self.port.as_ref().map(|port| format!("-port-{port}"));
        folder.join(format!(
            "{}{}",
            self.product_type.as_deref().unwrap_or("unknown"),
            port.unwrap_or_default()
        ))
    }
}

impl fmt::Display for PluggedIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let product_type = self.product_type.as_deref();
        write!(
            f,
            "{} in socket {}",
            product_type.unwrap_or("phone of unknown type"),
            self.socket
        )
    }
}

/// Runs `tour` on every phone that is plugged in, one after the other. One
/// that fails does not stop the others: this panics at the end and names all
/// that failed. No phone is a failure too.
pub fn each_phone(tour: impl Fn(&PluggedIn)) {
    one_after_the_other(&PluggedIn::on_usb(), tour);
}

fn one_after_the_other(phones: &[PluggedIn], tour: impl Fn(&PluggedIn)) {
    assert!(!phones.is_empty(), "no phone is plugged in");
    let mut failed = Vec::new();
    for (index, phone) in phones.iter().enumerate() {
        println!("Phone {} of {}: {phone}", index + 1, phones.len());
        if catch_unwind(AssertUnwindSafe(|| tour(phone))).is_err() {
            failed.push(phone.to_string());
        }
    }
    assert!(
        failed.is_empty(),
        "the tour failed on {} of {} phones: {}",
        failed.len(),
        phones.len(),
        failed.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn all(found: &[(&str, &str)]) -> Vec<PluggedIn> {
        let found = found.iter().map(|(socket, product_type)| {
            let known = !product_type.is_empty();
            (
                (*socket).to_owned(),
                known.then(|| (*product_type).to_owned()),
            )
        });
        PluggedIn::all(found.collect())
    }

    /// The folders of these phones, in the order of the tours.
    fn folders(found: &[(&str, &str)]) -> Vec<String> {
        let folder = |phone: &PluggedIn| phone.folder(Path::new("logs")).display().to_string();
        all(found).iter().map(folder).collect()
    }

    #[test]
    fn the_only_phone_has_no_folder_of_its_own() {
        assert_eq!(folders(&[("02:1", "RM-1040")]), ["logs"]);
        assert_eq!(folders(&[("02:1", "")]), ["logs"]);
        assert_eq!(all(&[("02:1", "")])[0].port, None);
    }

    #[test]
    fn the_port_is_named_only_when_the_type_is_not_enough() {
        let in_logs = |names: &[&str]| -> Vec<String> {
            let path = |name: &&str| Path::new("logs").join(name).display().to_string();
            names.iter().map(path).collect()
        };
        assert_eq!(
            folders(&[("02:1.3", "RM-1077"), ("02:1.2", "RM-1040")]),
            in_logs(&["RM-1040", "RM-1077"])
        );
        assert_eq!(
            folders(&[
                ("02:1.2", "RM-1040"),
                ("02:1.3", "RM-1077"),
                ("02:1.4", "RM-1040")
            ]),
            in_logs(&["RM-1040-port-1.2", "RM-1077", "RM-1040-port-1.4"])
        );
        // One that does not say its type can be of any.
        assert_eq!(
            folders(&[("02:1.2", "RM-1040"), ("02:1.3", "")]),
            in_logs(&["RM-1040", "unknown-port-1.3"])
        );
        // Two sockets of a Mac are the same port of two buses.
        assert_eq!(
            folders(&[("01:1", "RM-1040"), ("02:1", "RM-1040")]),
            in_logs(&["RM-1040-port-01-1", "RM-1040-port-02-1"])
        );
        assert_eq!(
            folders(&[
                ("PCIROOT(0)#USBROOT(0):1", "RM-1040"),
                ("PCIROOT(0)#USBROOT(1):1", "RM-1040"),
            ]),
            in_logs(&[
                "RM-1040-port-PCIROOT0USBROOT0-1",
                "RM-1040-port-PCIROOT0USBROOT1-1"
            ])
        );
    }

    #[test]
    fn every_phone_has_its_turn_and_all_that_failed_are_named() {
        let phones = all(&[("02:3", "RM-976"), ("02:1", "RM-1040"), ("02:2", "")]);
        let turns = RefCell::new(Vec::new());
        let tour = |phone: &PluggedIn| {
            turns.borrow_mut().push(phone.socket.clone());
            assert_eq!(phone.socket, "02:3", "a tour that fails");
        };
        let panic =
            catch_unwind(AssertUnwindSafe(|| one_after_the_other(&phones, tour))).unwrap_err();
        assert_eq!(turns.into_inner(), ["02:1", "02:2", "02:3"]);
        assert_eq!(
            panic.downcast_ref::<String>().unwrap(),
            "the tour failed on 2 of 3 phones: RM-1040 in socket 02:1, \
             phone of unknown type in socket 02:2"
        );
        one_after_the_other(&phones, |_| {});
    }

    #[test]
    #[should_panic(expected = "no phone is plugged in")]
    fn no_phone_is_a_failure() {
        one_after_the_other(&[], |_| {});
    }
}
