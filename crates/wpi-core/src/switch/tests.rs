//! Every transition on a simulated Lumia: the commands that reach the phone,
//! the mode it ends in and the time it took on the simulated clock.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use wpi_transport::Transport;

use super::*;
use crate::bus::{Bus, BusDevice};
use crate::phone::DEFAULT_TRANSFER_TIMEOUT;
use crate::sim::{Presence, Reaction, SimBus, SimLink, Stage, StagedPhone};
use crate::sim_lumia::{LumiaJournal, LumiaProfile, OnEject, SimLumia, commands};

/// A bus with one simulated Lumia, and a session connected to it.
struct Rig {
    bus: SimBus,
    session: Session<SimBus>,
    journal: LumiaJournal,
    phone: Option<Phone<SimLink>>,
    /// Where the journal stood when the switch began.
    mark: usize,
    start: Duration,
}

impl Rig {
    fn new(profile: LumiaProfile, mode: Mode) -> Rig {
        let bus = SimBus::new();
        let lumia = SimLumia::new(profile, mode);
        let journal = lumia.journal();
        bus.plug("port-1", lumia);
        let mut session = Session::new(bus.clone());
        let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
        assert_eq!(phone.mode(), mode);
        let mark = journal.lock().unwrap().len();
        let start = bus.now();
        Rig {
            bus,
            session,
            journal,
            phone: Some(phone),
            mark,
            start,
        }
    }

    fn modern(mode: Mode) -> Rig {
        Rig::new(LumiaProfile::default(), mode)
    }

    fn legacy(mode: Mode) -> Rig {
        Rig::new(LumiaProfile::legacy(), mode)
    }

    fn switch(&mut self, target: Mode, options: &mut SwitchOptions<'_>) -> Result<Mode, Error> {
        let phone = self.phone.take().unwrap();
        let phone = switch_to(&mut self.session, phone, target, options)?;
        let mode = phone.mode();
        self.phone = Some(phone);
        Ok(mode)
    }

    fn off(&mut self, options: &mut SwitchOptions<'_>) -> Result<(), Error> {
        let phone = self.phone.take().unwrap();
        switch_off(&mut self.session, phone, options)
    }

    /// The commands sent since the switch began.
    fn sent(&self) -> Vec<String> {
        commands(&self.journal)[self.mark..].to_vec()
    }

    /// The time the switch took.
    fn took(&self) -> Duration {
        self.bus.now() - self.start
    }

    /// Sends the packets of the diagnostic channel to the phone on the bus.
    fn diagnostic(&self) -> impl FnMut(&BusDevice, &[u8]) -> Result<(), HookError> + 'static {
        let mut bus = self.bus.clone();
        move |device, packet| {
            let mut link = bus.open(device)?;
            link.write(packet)?;
            Ok(())
        }
    }
}

fn secs(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds)
}

/// What the switch said to the user.
fn messages() -> (Rc<RefCell<Vec<String>>>, impl FnMut(&str)) {
    let said = Rc::new(RefCell::new(Vec::new()));
    let keep = Rc::clone(&said);
    (said, move |line: &str| {
        keep.borrow_mut().push(line.to_owned())
    })
}

/// How a staged phone reacts: the reaction to the first command that starts
/// like one in the table, silence otherwise.
fn table(entries: Vec<(Vec<u8>, Reaction)>) -> impl FnMut(&[u8]) -> Reaction + Send + 'static {
    move |data| {
        entries
            .iter()
            .find(|(command, _)| data.starts_with(command))
            .map_or_else(Reaction::silence, |(_, reaction)| reaction.clone())
    }
}

// ----------------------------------------------------------------------
// The table
// ----------------------------------------------------------------------

#[test]
fn the_routes_are_those_of_the_original_with_its_gaps_filled() {
    use Mode::*;
    assert!(route_exists(Flash, Flash));
    assert!(route_exists(MassStorage, BootManager));
    assert!(route_exists(BootManager, Label));
    assert!(!route_exists(Normal, PhoneInfo));
    assert!(route_exists(Ufp, MassStorage));
    assert!(!route_exists(Ufp, Flash));
    assert!(!route_exists(SimpleIo, Flash));
    assert!(!route_exists(BootManager, PhoneInfo));
    assert!(!route_exists(MassStorage, QualcommDownload));
    assert!(!route_exists(QualcommDownload, Normal));
    assert!(!route_exists(QualcommFlash, Flash));
    assert!(can_switch_off(MassStorage));
    assert!(!can_switch_off(Normal));
}

#[test]
fn a_switch_without_a_route_sends_nothing() {
    let mut rig = Rig::modern(Mode::Normal);
    let error = rig.switch(Mode::PhoneInfo, &mut SwitchOptions::default());
    assert!(matches!(
        error,
        Err(Error::NoRoute {
            from: Mode::Normal,
            to: Mode::PhoneInfo
        })
    ));
    assert!(rig.sent().is_empty());
    assert_eq!(rig.took(), Duration::ZERO);
}

#[test]
fn one_phone_at_a_time_goes_to_mass_storage_mode() {
    for (other, refused) in [(Mode::MassStorage, true), (Mode::Normal, false)] {
        let mut rig = Rig::legacy(Mode::Flash);
        let next_to_it = SimLumia::new(LumiaProfile::legacy(), other);
        rig.bus.plug("port-2", next_to_it);
        let result = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
        if refused {
            assert!(matches!(result, Err(Error::OtherPhoneDisk)), "{result:?}");
            assert!(rig.sent().is_empty());
        } else {
            assert_eq!(result.unwrap(), Mode::MassStorage);
        }
    }
}

#[test]
fn a_phone_in_the_target_mode_is_given_back_as_it_is() {
    let mut rig = Rig::modern(Mode::Flash);
    assert_eq!(
        rig.switch(Mode::Flash, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Flash
    );
    assert!(rig.sent().is_empty());
}

#[test]
fn the_image_for_mass_storage_mode_is_the_nv_partition_of_the_original() {
    let image = mass_storage_nv_image().unwrap();
    assert_eq!(image.len(), 0x40000);
    assert_ne!(image.iter().filter(|byte| **byte != 0).count(), 0);
}

// ----------------------------------------------------------------------
// From the operating system and the flashing platforms
// ----------------------------------------------------------------------

#[test]
fn normal_to_flash() {
    let mut rig = Rig::modern(Mode::Normal);
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    assert_eq!(rig.switch(Mode::Flash, &mut options).unwrap(), Mode::Flash);
    assert_eq!(
        rig.sent(),
        [
            "N:ReadProductCode",
            "N:SetDeviceMode Flash",
            "F:NOKV",
            "F:NOKD"
        ]
    );
    assert_eq!(*said.borrow(), ["Rebooting phone to Flash mode..."]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn normal_to_boot_manager() {
    let mut rig = Rig::modern(Mode::Normal);
    assert_eq!(
        rig.switch(Mode::BootManager, &mut SwitchOptions::default())
            .unwrap(),
        Mode::BootManager
    );
    assert_eq!(
        rig.sent(),
        [
            "N:ReadProductCode",
            "N:SetDeviceMode Normal",
            "BM:NOKV",
            "BM:NOKD"
        ]
    );
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn normal_to_qualcomm_download_goes_through_flash_mode() {
    let mut rig = Rig::modern(Mode::Normal);
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::QualcommDownload, &mut options).unwrap(),
        Mode::QualcommDownload
    );
    assert_eq!(
        rig.sent(),
        [
            "N:ReadProductCode",
            "N:SetDeviceMode Flash",
            "F:NOKV",
            "F:NOKD",
            "F:NOKXCBE"
        ]
    );
    assert_eq!(
        *said.borrow(),
        [
            "First rebooting phone to Flash mode...",
            "And now rebooting phone to Qualcomm Download mode..."
        ]
    );
    assert_eq!(rig.took(), secs(16.0));
}

#[test]
fn label_to_normal() {
    let mut rig = Rig::modern(Mode::Label);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    // The phone passes the boot manager, which goes on by itself.
    assert_eq!(
        rig.sent(),
        ["L:SetDeviceMode Normal", "BM:NOKV", "N:ReadProductCode"]
    );
    assert_eq!(rig.took(), secs(42.0));
}

#[test]
fn ufp_to_normal_and_to_the_boot_manager() {
    let mut rig = Rig::modern(Mode::Ufp);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    assert_eq!(rig.sent(), ["UFP:NOKR", "BM:NOKV", "N:ReadProductCode"]);
    assert_eq!(rig.took(), secs(42.0));

    let mut rig = Rig::modern(Mode::Ufp);
    assert_eq!(
        rig.switch(Mode::BootManager, &mut SwitchOptions::default())
            .unwrap(),
        Mode::BootManager
    );
    assert_eq!(rig.sent(), ["UFP:NOKR", "BM:NOKV", "BM:NOKD"]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn ufp_to_mass_storage() {
    let mut rig = Rig::modern(Mode::Ufp);
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut options).unwrap(),
        Mode::MassStorage
    );
    assert_eq!(rig.sent(), ["UFP:NOKM"]);
    assert_eq!(*said.borrow(), ["Rebooting phone to Mass Storage mode..."]);
    assert_eq!(rig.took(), secs(8.0));
}

/// Switches a phone in UFP mode to mass storage mode. After the command it
/// goes through `stages`, the first of which it is in after 5 seconds.
fn staged_ufp_to_mass_storage(stages: Vec<Stage>) -> (Result<Mode, Error>, Duration) {
    let mass_storage = Reaction::silence().and_go(secs(5.0), 1);
    let mut all = vec![Stage::new(
        Presence::new(0x045E, 0x0658),
        table(vec![(b"NOKM\0\0\0".to_vec(), mass_storage)]),
    )];
    all.extend(stages);
    let bus = SimBus::new();
    bus.plug("port-1", StagedPhone::new(all));
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let result = switch_to(
        &mut session,
        phone,
        Mode::MassStorage,
        &mut SwitchOptions::default(),
    );
    (result.map(|phone| phone.mode()), bus.now() - start)
}

#[test]
fn ufp_to_mass_storage_with_the_boot_manager_on_the_way() {
    // It is gone again before it can answer.
    let goes_on = Reaction::silence().and_go(secs(3.0), 2);
    let boot_manager = Stage::new(
        Presence::new(0x0421, 0x066E),
        table(vec![(b"NOKV".to_vec(), goes_on)]),
    );
    let mass_storage = Stage::silent(Presence::new(0x05C6, 0x9006));
    let (result, took) = staged_ufp_to_mass_storage(vec![boot_manager, mass_storage]);
    assert_eq!(result.unwrap(), Mode::MassStorage);
    assert_eq!(took, secs(8.0));
}

#[test]
fn ufp_to_mass_storage_on_a_phone_that_starts_windows_instead() {
    let in_windows = |result: &Result<Mode, Error>| {
        matches!(
            result,
            Err(Error::WrongMode {
                wanted: Mode::MassStorage,
                found: Mode::Normal
            })
        )
    };
    let profile = LumiaProfile {
        mass_storage_command: false,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile, Mode::Ufp);
    let result = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
    assert!(in_windows(&result), "{result:?}");
    assert_eq!(rig.sent(), ["UFP:NOKM", "BM:NOKV"]);
    assert_eq!(rig.took(), secs(42.0));

    // Without the boot manager on the way nothing is waited for either.
    let windows = Stage::silent(Presence::new(0x0421, 0x0661));
    let (result, took) = staged_ufp_to_mass_storage(vec![windows]);
    assert!(in_windows(&result), "{result:?}");
    assert_eq!(took, secs(5.0));
}

#[test]
fn ufp_that_does_not_know_mass_storage_mode() {
    let bus = SimBus::new();
    let respond = |_: &[u8]| Reaction::answer(*b"NOKU");
    let phone = StagedPhone::new(vec![Stage::new(Presence::new(0x045E, 0x0658), respond)]);
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let result = switch_to(
        &mut session,
        phone,
        Mode::MassStorage,
        &mut SwitchOptions::default(),
    );
    assert!(
        matches!(result, Err(Error::Ufp(ms_ufp::Error::NotSupported))),
        "{result:?}"
    );
}

#[test]
fn simple_io_to_normal_and_to_mass_storage() {
    let mut rig = Rig::modern(Mode::SimpleIo);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    assert_eq!(rig.sent(), ["SIO:07", "N:ReadProductCode"]);
    assert_eq!(rig.took(), secs(30.0));

    let mut rig = Rig::modern(Mode::SimpleIo);
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut SwitchOptions::default())
            .unwrap(),
        Mode::MassStorage
    );
    assert_eq!(rig.sent(), ["SIO:0B"]);
    assert_eq!(rig.took(), secs(8.0));
}

// ----------------------------------------------------------------------
// From the flash application
// ----------------------------------------------------------------------

#[test]
fn flash_to_normal() {
    let mut rig = Rig::modern(Mode::Flash);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    assert_eq!(rig.sent(), ["F:NOKR", "BM:NOKV", "N:ReadProductCode"]);
    assert_eq!(rig.took(), secs(42.0));
}

#[test]
fn flash_to_boot_manager() {
    let mut rig = Rig::modern(Mode::Flash);
    assert_eq!(
        rig.switch(Mode::BootManager, &mut SwitchOptions::default())
            .unwrap(),
        Mode::BootManager
    );
    assert_eq!(rig.sent(), ["F:NOKR", "BM:NOKV", "BM:NOKD"]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn flash_to_phone_info_on_the_open_connection() {
    let mut rig = Rig::modern(Mode::Flash);
    let opened = rig.bus.connections_opened();
    assert_eq!(
        rig.switch(Mode::PhoneInfo, &mut SwitchOptions::default())
            .unwrap(),
        Mode::PhoneInfo
    );
    assert_eq!(
        rig.sent(),
        [
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            // The protocol crate asks for the version again before it
            // switches.
            "F:NOKV",
            "F:NOKXCBP",
            "PI:NOKD",
            "PI:NOKD"
        ]
    );
    assert_eq!(rig.bus.connections_opened(), opened);
    assert_eq!(rig.session.last_mode(), Some(Mode::PhoneInfo));
    assert_eq!(rig.took(), Duration::ZERO);
}

#[test]
fn flash_to_phone_info_with_a_restart_on_an_old_phone() {
    let mut rig = Rig::legacy(Mode::Flash);
    assert_eq!(
        rig.switch(Mode::PhoneInfo, &mut SwitchOptions::default())
            .unwrap(),
        Mode::PhoneInfo
    );
    assert_eq!(
        rig.sent(),
        [
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKP",
            "PI:NOKV",
            "PI:NOKD"
        ]
    );
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn flash_to_qualcomm_download() {
    let mut rig = Rig::modern(Mode::Flash);
    assert_eq!(
        rig.switch(Mode::QualcommDownload, &mut SwitchOptions::default())
            .unwrap(),
        Mode::QualcommDownload
    );
    assert_eq!(rig.sent(), ["F:NOKXCBE"]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn flash_to_label_through_the_phone_info_application() {
    let mut rig = Rig::legacy(Mode::Flash);
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    assert_eq!(rig.switch(Mode::Label, &mut options).unwrap(), Mode::Label);
    assert_eq!(
        rig.sent(),
        [
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKP",
            "PI:NOKV",
            "PI:NOKD",
            "PI:NOKV",
            "PI:NOKH",
            "PI:NOKA",
            "F:NOKV",
            "F:NOKD",
            "F:NOKXFW UBF=Y",
            "F:NOKR",
        ]
    );
    assert_eq!(*said.borrow(), ["Rebooting phone to Label mode"]);
    assert_eq!(rig.took(), secs(46.0));
}

#[test]
fn flash_to_label_loads_the_test_mode_package_where_the_phone_can() {
    // Any file serves as the package; this one is small and always there.
    let package = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/switch/sbmsm.bin");
    let profile = LumiaProfile {
        mmos_over_usb: true,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile, Mode::Flash);
    let (said, mut say) = messages();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let keep = Rc::clone(&asked);
    let path = package.clone();
    let mut find = move |phone_type: &str, firmware: &str| {
        keep.borrow_mut()
            .push((phone_type.to_owned(), firmware.to_owned()));
        Some(path.clone())
    };
    let parts = Rc::new(RefCell::new(Vec::new()));
    let keep_parts = Rc::clone(&parts);
    let mut count = move |done: u64, of: u64| keep_parts.borrow_mut().push((done, of));
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        test_mode_package: Some(&mut find),
        flash_progress: Some(&mut count),
        ..SwitchOptions::default()
    };
    assert_eq!(rig.switch(Mode::Label, &mut options).unwrap(), Mode::Label);
    assert_eq!(
        *asked.borrow(),
        [("RM-1085".to_owned(), "01078.00053.16236.35020".to_owned())]
    );
    assert_eq!(
        rig.sent(),
        [
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKV",
            "F:NOKXCBP",
            "PI:NOKD",
            "PI:NOKD",
            "PI:NOKV",
            "PI:NOKXPH TYPE",
            "PI:NOKXPH CTR",
            "PI:NOKXPH IMEI",
            "PI:NOKV",
            "PI:NOKXCBF",
            "F:NOKD",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKXFL",
            // The phone restarts after its answer, so the restart command
            // that follows does not reach it.
            "F:NOKXCBA",
        ]
    );
    assert_eq!(
        *said.borrow(),
        [
            "Preparing to boot the phone to Label mode...",
            "Initializing Flash...",
            "Flashing Test Mode package...",
            "And now booting phone to MMOS...",
        ]
    );
    // The package fits in one part; the original counts the parts that fill
    // the write buffer, none here, and one more.
    assert_eq!(*parts.borrow(), [(1, 1)]);
    assert_eq!(rig.took(), secs(30.0));
}

#[test]
fn label_mode_over_usb_needs_the_test_mode_package() {
    let profile = LumiaProfile {
        mmos_over_usb: true,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile.clone(), Mode::Flash);
    let error = rig.switch(Mode::Label, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NotSupplied { .. })), "{error:?}");

    let mut rig = Rig::new(profile, Mode::Flash);
    let mut find = |_: &str, _: &str| None;
    let mut options = SwitchOptions {
        test_mode_package: Some(&mut find),
        ..SwitchOptions::default()
    };
    let error = rig.switch(Mode::Label, &mut options);
    assert!(matches!(error, Err(Error::NoTestModePackage)), "{error:?}");
    // The phone was brought back to flash mode before.
    assert_eq!(rig.session.last_mode(), Some(Mode::Flash));
}

#[test]
fn flash_to_mass_storage_on_an_engineering_phone() {
    let mut rig = Rig::legacy(Mode::Flash);
    let (said, mut say) = messages();
    let details = Rc::new(RefCell::new(Vec::new()));
    let keep = Rc::clone(&details);
    let mut detail = move |message: &str, warning: &str| {
        keep.borrow_mut()
            .push((message.to_owned(), warning.to_owned()));
    };
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        progress_detail: Some(&mut detail),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut options).unwrap(),
        Mode::MassStorage
    );
    // The partition table tells whether the phone has mass storage mode.
    assert_eq!(rig.sent(), ["F:NOKV", "F:NOKT", "F:NOKM"]);
    assert_eq!(*said.borrow(), ["Rebooting phone to Mass Storage mode..."]);
    assert_eq!(details.borrow()[0].1, WARNING_OLD);
    assert_eq!(rig.took(), secs(8.0));
}

fn asks_for_mass_storage(sent: &[String]) -> bool {
    sent.iter()
        .any(|command| command == "F:NOKM" || command.contains("UBF=M"))
}

#[test]
fn an_older_phone_unlocked_without_an_engineering_sbl3_is_not_sent_to_mass_storage() {
    // The Lumia 820 of 2026-12-15: unlocked with its own SBL3. Asked for
    // mass storage mode it fell to emergency download mode. Whatever its
    // flash application says about its security, it is not asked.
    for secure in [false, true] {
        let profile = LumiaProfile {
            secure_boot_loader: secure,
            unlocked_spec_a: true,
            ..LumiaProfile::legacy()
        };
        let mut rig = Rig::new(profile, Mode::Flash);
        let error = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
        assert!(matches!(error, Err(Error::NoMassStorageMode)), "{error:?}");
        let sent = rig.sent();
        assert!(!asks_for_mass_storage(&sent), "{sent:?}");
        // A secure one gives its partition table in the boot manager only.
        let table = if secure { "BM:NOKT" } else { "F:NOKT" };
        assert!(sent.iter().any(|command| command == table), "{sent:?}");
    }

    // From the boot manager the same.
    let profile = LumiaProfile {
        unlocked_spec_a: true,
        ..LumiaProfile::legacy()
    };
    let mut rig = Rig::new(profile, Mode::BootManager);
    let error = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NoMassStorageMode)), "{error:?}");
    assert!(!asks_for_mass_storage(&rig.sent()), "{:?}", rig.sent());
}

#[test]
fn an_older_phone_unlocked_with_an_engineering_sbl3_goes_to_mass_storage() {
    for secure in [false, true] {
        let profile = LumiaProfile {
            secure_boot_loader: secure,
            unlocked_spec_a: true,
            engineering_sbl3: true,
            ..LumiaProfile::legacy()
        };
        let mut rig = Rig::new(profile, Mode::Flash);
        assert_eq!(
            rig.switch(Mode::MassStorage, &mut SwitchOptions::default())
                .unwrap(),
            Mode::MassStorage
        );
        let sent = rig.sent();
        assert_eq!(sent.last().map(String::as_str), Some("F:NOKM"), "{sent:?}");
    }
}

#[test]
fn a_locked_older_phone_is_not_sent_to_mass_storage() {
    let profile = LumiaProfile {
        secure_boot_loader: true,
        ..LumiaProfile::legacy()
    };
    let mut rig = Rig::new(profile, Mode::Flash);
    let error = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NotUnlocked)), "{error:?}");
    assert!(!asks_for_mass_storage(&rig.sent()), "{:?}", rig.sent());
}

#[test]
fn flash_to_mass_storage_with_the_boot_parameter_when_the_command_is_unknown() {
    let profile = LumiaProfile {
        mass_storage_command: false,
        ..LumiaProfile::legacy()
    };
    let mut rig = Rig::new(profile, Mode::Flash);
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut SwitchOptions::default())
            .unwrap(),
        Mode::MassStorage
    );
    assert_eq!(
        rig.sent(),
        ["F:NOKV", "F:NOKT", "F:NOKM", "F:NOKXFW UBF=M", "F:NOKR"]
    );
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn flash_to_mass_storage_on_a_modern_engineering_phone_reads_the_partition_table() {
    let profile = LumiaProfile {
        secure_boot_loader: false,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile, Mode::Flash);
    let (_, mut detail) = (0, |_: &str, warning: &str| assert_eq!(warning, WARNING_NEW));
    let mut options = SwitchOptions {
        progress_detail: Some(&mut detail),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut options).unwrap(),
        Mode::MassStorage
    );
    assert_eq!(rig.sent(), ["F:NOKV", "F:NOKT", "F:NOKM"]);
}

#[test]
fn flash_to_mass_storage_on_a_locked_phone_is_refused() {
    let mut rig = Rig::modern(Mode::Flash);
    let error = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NotUnlocked)), "{error:?}");
    // The partition table comes from the boot manager on a locked phone.
    assert_eq!(
        rig.sent(),
        [
            "F:NOKV",
            "F:NOKV",
            "F:NOKXCBB",
            "BM:NOKD",
            "BM:NOKT",
            "BM:NOKV",
            "BM:NOKXCBF",
            "F:NOKD",
            "F:NOKD",
            "F:NOKV"
        ]
    );
    assert_eq!(rig.session.last_mode(), Some(Mode::Flash));
}

/// A custom flash that notes what it was asked and makes the phone restart
/// into mass storage mode, as the written image does.
#[derive(Default)]
struct FakeCustomFlash {
    jobs: Vec<(u32, usize, bool, String)>,
}

impl CustomFlash for FakeCustomFlash {
    fn custom_flash<'b>(
        &mut self,
        session: &mut Session<DynBus<'b>>,
        phone: Phone<DynLink<'b>>,
        job: &CustomFlashJob<'_>,
    ) -> Result<(), Error> {
        assert_eq!(session.last_mode(), Some(Mode::Flash));
        let Phone::Flash(mut app) = phone else {
            panic!("not in flash mode");
        };
        self.jobs.push((
            job.start_sector,
            job.data.len(),
            job.do_reset_first,
            job.progress_text.to_owned(),
        ));
        app.switch_to_mass_storage_mode()?;
        Ok(())
    }
}

#[test]
fn flash_to_mass_storage_on_an_unlocked_phone_uses_the_custom_flash() {
    let profile = LumiaProfile {
        unlocked: true,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile, Mode::Flash);
    let mut flash = FakeCustomFlash::default();
    let mut options = SwitchOptions {
        custom_flash: Some(&mut flash),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut options).unwrap(),
        Mode::MassStorage
    );
    assert_eq!(
        flash.jobs,
        [(
            0x1000,
            0x40000,
            true,
            "Rebooting phone to Mass Storage mode...".to_owned()
        )]
    );
    assert_eq!(
        rig.sent(),
        [
            "F:NOKV",
            "F:NOKV",
            "F:NOKXCBB",
            "BM:NOKD",
            "BM:NOKT",
            "BM:NOKV",
            "BM:NOKXCBF",
            "F:NOKD",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXCBM",
        ]
    );
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn an_unlocked_phone_needs_the_custom_flash() {
    let profile = LumiaProfile {
        unlocked: true,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile, Mode::Flash);
    let error = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NotSupplied { .. })), "{error:?}");
}

// ----------------------------------------------------------------------
// From the phone info application
// ----------------------------------------------------------------------

#[test]
fn phone_info_to_normal() {
    let mut rig = Rig::modern(Mode::PhoneInfo);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    assert_eq!(rig.sent(), ["PI:NOKA", "N:ReadProductCode"]);
    assert_eq!(rig.took(), secs(30.0));
}

#[test]
fn phone_info_to_the_boot_manager() {
    let mut rig = Rig::modern(Mode::PhoneInfo);
    assert_eq!(
        rig.switch(Mode::BootManager, &mut SwitchOptions::default())
            .unwrap(),
        Mode::BootManager
    );
    assert_eq!(
        rig.sent(),
        [
            "PI:NOKV",
            "PI:NOKXPH TYPE",
            "PI:NOKXPH CTR",
            "PI:NOKXPH IMEI",
            "PI:NOKV",
            "PI:NOKXCBB",
            "BM:NOKD",
            "BM:NOKD"
        ]
    );
    assert_eq!(rig.took(), Duration::ZERO);
}

#[test]
fn an_old_phone_info_application_has_no_way_to_the_boot_manager() {
    let mut rig = Rig::legacy(Mode::PhoneInfo);
    let error = rig.switch(Mode::BootManager, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NoRoute { .. })), "{error:?}");
    assert_eq!(rig.sent(), ["PI:NOKV", "PI:NOKH"]);
}

#[test]
fn phone_info_to_flash() {
    let mut rig = Rig::modern(Mode::PhoneInfo);
    assert_eq!(
        rig.switch(Mode::Flash, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Flash
    );
    assert_eq!(
        rig.sent(),
        [
            "PI:NOKV",
            "PI:NOKXPH TYPE",
            "PI:NOKXPH CTR",
            "PI:NOKXPH IMEI",
            "PI:NOKV",
            "PI:NOKXCBF",
            "F:NOKD",
            "F:NOKD"
        ]
    );
    assert_eq!(rig.took(), Duration::ZERO);
}

#[test]
fn phone_info_to_label() {
    let mut rig = Rig::modern(Mode::PhoneInfo);
    assert_eq!(
        rig.switch(Mode::Label, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Label
    );
    assert_eq!(
        rig.sent(),
        [
            "PI:NOKV",
            "PI:NOKXPH TYPE",
            "PI:NOKXPH CTR",
            "PI:NOKXPH IMEI",
            "PI:NOKV",
            "PI:NOKXCBF",
            "F:NOKD",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKXFW UBF=Y",
            "F:NOKR",
        ]
    );
    assert_eq!(rig.took(), secs(30.0));
}

#[test]
fn phone_info_to_mass_storage_goes_on_from_flash_mode() {
    let profile = LumiaProfile {
        secure_boot_loader: false,
        ..LumiaProfile::default()
    };
    let mut rig = Rig::new(profile, Mode::PhoneInfo);
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut SwitchOptions::default())
            .unwrap(),
        Mode::MassStorage
    );
    assert_eq!(
        rig.sent(),
        [
            "PI:NOKV",
            "PI:NOKXPH TYPE",
            "PI:NOKXPH CTR",
            "PI:NOKXPH IMEI",
            "PI:NOKV",
            "PI:NOKXCBF",
            "F:NOKD",
            "F:NOKD",
            "F:NOKV",
            "F:NOKT",
            "F:NOKM"
        ]
    );
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn an_old_phone_info_application_goes_on_to_windows_on_the_way_to_mass_storage() {
    // Started by the boot manager, the old application goes on to Windows
    // instead of flash mode, as the original notes.
    let mut rig = Rig::legacy(Mode::PhoneInfo);
    let error = rig.switch(Mode::MassStorage, &mut SwitchOptions::default());
    assert!(
        matches!(
            error,
            Err(Error::WrongMode {
                wanted: Mode::Flash,
                found: Mode::Normal
            })
        ),
        "{error:?}"
    );
    assert_eq!(rig.sent(), ["PI:NOKV", "PI:NOKH", "PI:NOKA"]);
}

#[test]
fn phone_info_to_qualcomm_download() {
    let mut rig = Rig::modern(Mode::PhoneInfo);
    assert_eq!(
        rig.switch(Mode::QualcommDownload, &mut SwitchOptions::default())
            .unwrap(),
        Mode::QualcommDownload
    );
    assert_eq!(rig.sent(), ["PI:NOKXCBE"]);
    assert_eq!(rig.took(), secs(8.0));
}

// ----------------------------------------------------------------------
// From the boot manager
// ----------------------------------------------------------------------

#[test]
fn boot_manager_to_normal() {
    let mut rig = Rig::modern(Mode::BootManager);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    assert_eq!(rig.sent(), ["BM:NOKR", "BM:NOKV", "N:ReadProductCode"]);
    assert_eq!(rig.took(), secs(42.0));
}

#[test]
fn boot_manager_to_flash_on_the_open_connection() {
    let mut rig = Rig::modern(Mode::BootManager);
    assert_eq!(
        rig.switch(Mode::Flash, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Flash
    );
    assert_eq!(rig.sent(), ["BM:NOKV", "BM:NOKS", "F:NOKD"]);
    assert_eq!(rig.took(), Duration::ZERO);
}

#[test]
fn boot_manager_to_flash_waits_for_an_old_phone() {
    let mut rig = Rig::legacy(Mode::BootManager);
    assert_eq!(
        rig.switch(Mode::Flash, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Flash
    );
    assert_eq!(rig.sent(), ["BM:NOKV", "BM:NOKS", "F:NOKV", "F:NOKD"]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn boot_manager_to_label_starts_the_flash_application_first() {
    let mut rig = Rig::modern(Mode::BootManager);
    assert_eq!(
        rig.switch(Mode::Label, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Label
    );
    assert_eq!(
        rig.sent(),
        [
            "BM:NOKV",
            "BM:NOKS",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKV",
            "F:NOKXCBP",
            "PI:NOKD",
            "PI:NOKD",
            "PI:NOKV",
            "PI:NOKXPH TYPE",
            "PI:NOKXPH CTR",
            "PI:NOKXPH IMEI",
            "PI:NOKV",
            "PI:NOKXCBF",
            "F:NOKD",
            "F:NOKD",
            "F:NOKXFW UBF=Y",
            "F:NOKR",
        ]
    );
    assert_eq!(rig.took(), secs(30.0));
}

#[test]
fn boot_manager_to_mass_storage() {
    let mut rig = Rig::legacy(Mode::BootManager);
    assert_eq!(
        rig.switch(Mode::MassStorage, &mut SwitchOptions::default())
            .unwrap(),
        Mode::MassStorage
    );
    assert_eq!(
        rig.sent(),
        [
            "BM:NOKV", "BM:NOKT", "BM:NOKS", "F:NOKV", "F:NOKD", "F:NOKV", "F:NOKM"
        ]
    );
    assert_eq!(rig.took(), secs(16.0));
}

#[test]
fn boot_manager_to_qualcomm_download() {
    let mut rig = Rig::modern(Mode::BootManager);
    assert_eq!(
        rig.switch(Mode::QualcommDownload, &mut SwitchOptions::default())
            .unwrap(),
        Mode::QualcommDownload
    );
    assert_eq!(rig.sent(), ["BM:NOKXCBE"]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn a_refused_switch_to_emergency_mode_says_so() {
    let bus = SimBus::new();
    let flash = Presence::new(0x0421, 0x066E);
    let info = b"NOKV\0\x02\x02\x00\x02\x1B\x00".to_vec();
    let phone = StagedPhone::new(vec![Stage::new(
        flash,
        table(vec![
            (b"NOKV".to_vec(), Reaction::answer(info)),
            (b"NOKD".to_vec(), Reaction::answer(*b"NOKD")),
            (b"NOKXCBE".to_vec(), Reaction::answer(*b"NOKXCB\0\x05")),
        ]),
    )]);
    bus.plug("port-1", phone);
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    let error = switch_to(
        &mut session,
        phone,
        Mode::QualcommDownload,
        &mut SwitchOptions::default(),
    );
    assert!(
        matches!(
            error,
            Err(Error::SwitchRefused {
                message: "Failed to switch to Qualcomm Download mode",
                ..
            })
        ),
        "{error:?}"
    );
}

// ----------------------------------------------------------------------
// From mass storage mode
// ----------------------------------------------------------------------

#[test]
fn mass_storage_to_normal() {
    let mut rig = Rig::modern(Mode::MassStorage);
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::Normal, &mut options).unwrap(),
        Mode::Normal
    );
    assert_eq!(
        rig.sent(),
        ["MS:0700000008000000", "BM:NOKV", "N:ReadProductCode"]
    );
    assert_eq!(rig.took(), secs(42.0));
}

#[test]
fn mass_storage_to_the_boot_manager_on_an_old_phone() {
    let mut rig = Rig::legacy(Mode::MassStorage);
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::BootManager, &mut options).unwrap(),
        Mode::BootManager
    );
    // Both packets go out; the old phone takes the second.
    assert_eq!(
        rig.sent(),
        [
            "MS:0700000008000000",
            "MS:7E0A0000B6B57E",
            "BM:NOKV",
            "BM:NOKD"
        ]
    );
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn mass_storage_to_flash_and_to_label() {
    let mut rig = Rig::modern(Mode::MassStorage);
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(rig.switch(Mode::Flash, &mut options).unwrap(), Mode::Flash);
    assert_eq!(
        rig.sent(),
        [
            "MS:0700000008000000",
            "BM:NOKV",
            "BM:NOKV",
            "BM:NOKS",
            "F:NOKD"
        ]
    );
    assert_eq!(rig.took(), secs(8.0));

    let mut rig = Rig::legacy(Mode::MassStorage);
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(rig.switch(Mode::Label, &mut options).unwrap(), Mode::Label);
    assert_eq!(
        rig.sent()[..4],
        [
            "MS:0700000008000000",
            "MS:7E0A0000B6B57E",
            "BM:NOKV",
            "BM:NOKV"
        ]
    );
    assert_eq!(rig.sent().last().unwrap(), "F:NOKR");
}

#[test]
fn leaving_mass_storage_mode_needs_the_diagnostic_channel() {
    let mut rig = Rig::modern(Mode::MassStorage);
    let error = rig.switch(Mode::Normal, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::NotSupplied { .. })), "{error:?}");
    assert_eq!(rig.took(), Duration::ZERO);
}

/// A phone in the mass storage mode of its own, with only a disk.
fn ejected(on_eject: OnEject) -> Rig {
    Rig::new(
        LumiaProfile {
            on_eject: Some(on_eject),
            ..LumiaProfile::default()
        },
        Mode::MassStorage,
    )
}

#[test]
fn a_phone_with_only_a_disk_restarts_when_that_is_ejected() {
    // No diagnostic channel is asked for.
    let mut rig = ejected(OnEject::Restart);
    assert_eq!(
        rig.switch(Mode::Normal, &mut SwitchOptions::default())
            .unwrap(),
        Mode::Normal
    );
    assert_eq!(
        rig.sent(),
        ["MS:1B0000000200", "BM:NOKV", "N:ReadProductCode"]
    );
    assert_eq!(rig.took(), secs(42.0));

    let mut rig = ejected(OnEject::Restart);
    rig.off(&mut SwitchOptions::default()).unwrap();
    assert_eq!(rig.sent(), ["MS:1B0000000200", "BM:NOKV", "BM:NOKZ"]);
}

#[test]
fn a_phone_that_reconnected_before_the_eject_is_asked_once_more() {
    // The eject goes to the connection from before, where nobody listens.
    let reconnected = |on_eject| {
        let mut rig = ejected(on_eject);
        rig.bus.rename_on_reconnect();
        rig.phone = Some(rig.session.connect(Duration::ZERO).unwrap().phone);
        let profile = LumiaProfile {
            on_eject: Some(on_eject),
            ..LumiaProfile::default()
        };
        let phone = SimLumia::new(profile, Mode::MassStorage);
        rig.journal = phone.journal();
        rig.bus.plug("port-1", phone);
        rig
    };
    for to in [Mode::BootManager, Mode::Normal] {
        let mut rig = reconnected(OnEject::Restart);
        assert_eq!(rig.switch(to, &mut SwitchOptions::default()).unwrap(), to);
        assert_eq!(rig.sent()[0], "MS:1B0000000200");
    }
    let mut rig = reconnected(OnEject::Restart);
    rig.off(&mut SwitchOptions::default()).unwrap();

    // One without the patch is not asked for ever.
    let mut rig = reconnected(OnEject::Refuse);
    let error = rig.switch(Mode::BootManager, &mut SwitchOptions::default());
    assert!(matches!(error, Err(Error::Supplied(_))), "{error:?}");
    assert_eq!(rig.sent(), ["MS:1B0000000200"]);
}

#[test]
fn a_phone_that_stays_after_the_eject_needs_the_power_button() {
    // One that answers is hardly waited for; one that does not may restart.
    for (on_eject, took) in [(OnEject::Refuse, secs(3.0)), (OnEject::Hang, LEAVE_TIMEOUT)] {
        let mut rig = ejected(on_eject);
        match rig.switch(Mode::Normal, &mut SwitchOptions::default()) {
            Err(Error::Supplied(cause)) => {
                assert!(cause.to_string().contains("power button"), "{cause}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(rig.sent(), ["MS:1B0000000200"]);
        assert_eq!(rig.took(), took);
    }
}

#[test]
fn the_disk_is_released_before_the_first_packet() {
    let mut rig = Rig::legacy(Mode::MassStorage);
    let (bus, mut diagnostic) = (rig.bus.clone(), rig.diagnostic());
    let released = RefCell::new(Vec::new());
    let mut send = |device: &BusDevice, packet: &[u8]| {
        released.borrow_mut().push(bus.disks_released());
        diagnostic(device, packet)
    };
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::BootManager, &mut options).unwrap(),
        Mode::BootManager
    );
    // Once, for both packets.
    assert_eq!(*released.borrow(), [1, 1]);
}

#[test]
fn a_phone_whose_disk_is_held_is_not_asked_to_restart() {
    let mut rig = Rig::legacy(Mode::MassStorage);
    rig.bus.refuse_to_release_disks("a file is open");
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    match rig.switch(Mode::Normal, &mut options) {
        Err(Error::Supplied(cause)) => assert_eq!(cause.to_string(), "a file is open"),
        other => panic!("{other:?}"),
    }
    assert!(rig.sent().is_empty());
    // Nothing was asked, so nothing is waited for.
    assert_eq!(rig.took(), Duration::ZERO);
}

#[test]
fn a_phone_that_reconnected_before_the_packets_is_asked_once_more() {
    // The session holds the connection from before, where nobody listens.
    let connected = || {
        let mut rig = Rig::legacy(Mode::MassStorage);
        rig.bus.rename_on_reconnect();
        rig.phone = Some(rig.session.connect(Duration::ZERO).unwrap().phone);
        rig
    };
    let phone = SimLumia::new(LumiaProfile::legacy(), Mode::MassStorage);
    let mut rig = connected();
    rig.journal = phone.journal();
    rig.bus.plug("port-1", phone);
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::BootManager, &mut options).unwrap(),
        Mode::BootManager
    );
    assert_eq!(rig.bus.disks_released(), 1);
    assert_eq!(
        rig.sent()[..2],
        ["MS:0700000008000000", "MS:7E0A0000B6B57E"]
    );

    // One that ignores the packets is waited for once.
    let silent = Stage::silent(Presence::new(0x05C6, 0x9006));
    let mut rig = connected();
    rig.bus.plug("port-1", StagedPhone::new(vec![silent]));
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    let error = rig.switch(Mode::BootManager, &mut options);
    assert!(matches!(error, Err(Error::StillThere { .. })), "{error:?}");
    assert_eq!(rig.took(), LEAVE_TIMEOUT);
}

#[test]
fn a_phone_that_took_the_packets_and_reconnects_is_not_asked_again() {
    let disk = || Presence::new(0x05C6, 0x9006);
    let phone = StagedPhone::new(vec![
        Stage::new(
            disk(),
            table(vec![(
                MASS_STORAGE_REBOOT_PACKETS[1].to_vec(),
                Reaction::silence().and_go(secs(1.0), 1),
            )]),
        ),
        Stage::silent(disk()),
    ]);
    let journal = phone.journal();
    let bus = SimBus::new();
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let mut diagnostic = MassStorageDiagnostic::new(bus.clone());
    let mut send = |device: &BusDevice, packet: &[u8]| diagnostic.send(device, packet);
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    let error = switch_to(&mut session, phone, Mode::BootManager, &mut options).map(drop);
    assert!(matches!(error, Err(Error::WrongMode { .. })), "{error:?}");
    assert_eq!(journal.lock().unwrap().len(), 2);
}

#[test]
fn a_failed_packet_is_reported_when_the_phone_stays() {
    let mut rig = Rig::legacy(Mode::MassStorage);
    let mut send = |_: &BusDevice, _: &[u8]| -> Result<(), HookError> { Err("no port".into()) };
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    let error = rig.switch(Mode::Normal, &mut options);
    match error {
        Err(Error::Supplied(cause)) => assert_eq!(cause.to_string(), "no port"),
        other => panic!("{other:?}"),
    }
    assert_eq!(rig.took(), LEAVE_TIMEOUT);
}

#[test]
fn the_diagnostic_sender_over_the_bus_leaves_mass_storage_mode() {
    // An old phone takes the second packet; both go over one connection,
    // which is closed after the last.
    let mut rig = Rig::legacy(Mode::MassStorage);
    let mut diagnostic = MassStorageDiagnostic::new(rig.bus.clone());
    let mut send = |device: &BusDevice, packet: &[u8]| diagnostic.send(device, packet);
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::BootManager, &mut options).unwrap(),
        Mode::BootManager
    );
    assert_eq!(
        rig.sent(),
        [
            "MS:0700000008000000",
            "MS:7E0A0000B6B57E",
            "BM:NOKV",
            "BM:NOKD"
        ]
    );
    assert!(!diagnostic.is_open());

    // A newer phone leaves after the first packet: the second cannot be
    // written any more, which is no failure as the phone has gone.
    let mut rig = Rig::modern(Mode::MassStorage);
    let mut diagnostic = MassStorageDiagnostic::new(rig.bus.clone());
    let mut send = |device: &BusDevice, packet: &[u8]| diagnostic.send(device, packet);
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    assert_eq!(
        rig.switch(Mode::Normal, &mut options).unwrap(),
        Mode::Normal
    );
    assert_eq!(
        rig.sent(),
        ["MS:0700000008000000", "BM:NOKV", "N:ReadProductCode"]
    );
    assert!(!diagnostic.is_open());
}

#[test]
fn the_diagnostic_sender_writes_each_packet_as_it_is() {
    let bus = SimBus::new();
    let phone = StagedPhone::new(vec![Stage::silent(Presence::new(0x05C6, 0x9006))]);
    let journal = phone.journal();
    bus.plug("port-1", phone);
    let mut lookout = bus.clone();
    let device = lookout.devices().unwrap().remove(0);
    let mut diagnostic = MassStorageDiagnostic::new(bus.clone());
    for packet in MASS_STORAGE_REBOOT_PACKETS {
        diagnostic.send(&device, packet).unwrap();
    }
    assert!(!diagnostic.is_open());
    assert_eq!(
        *journal.lock().unwrap(),
        MASS_STORAGE_REBOOT_PACKETS
            .iter()
            .map(|packet| (0, packet.to_vec()))
            .collect::<Vec<_>>()
    );
    // An empty packet is refused, as `QualcommSerial.SendData` would fail
    // on it, and leaves nothing open.
    assert!(diagnostic.send(&device, &[]).is_err());
    assert!(!diagnostic.is_open());
}

/// The records of `QualcommSerial.SendData` without encoding (suite
/// `usb/qcom-edl`, `serial-send-raw-*`): the port it opens gets each packet
/// in one write, as it is, and is closed after. Skipped without
/// `WPI_ORACLE_DIR`.
#[test]
fn the_diagnostic_sender_writes_as_the_original_serial_port_does() {
    let Some(oracle) = wpi_test_oracle::Oracle::from_env() else {
        return;
    };
    let mut compared = 0;
    for record in oracle.suite("usb/qcom-edl") {
        let name = wpi_test_oracle::text(&record, "name").unwrap_or_default();
        if !name.starts_with("serial-send-raw-") {
            continue;
        }
        let args = &record["args"];
        assert!(!wpi_test_oracle::flag(args, "encode"), "{name}");
        let packet = unhex(wpi_test_oracle::text(args, "data").unwrap());
        let writes: Vec<Vec<u8>> = wpi_test_oracle::list(&record, "transcript")
            .iter()
            .filter(|event| event["op"] == "write")
            .map(|event| unhex(wpi_test_oracle::text(event, "hex").unwrap()))
            .collect();
        let ops: Vec<&str> = wpi_test_oracle::list(&record, "transcript")
            .iter()
            .filter_map(|event| event["op"].as_str())
            .collect();
        assert_eq!(ops, ["open", "write", "close"], "{name}");

        let bus = SimBus::new();
        let phone = StagedPhone::new(vec![Stage::silent(Presence::new(0x05C6, 0x9006))]);
        let journal = phone.journal();
        bus.plug("port-1", phone);
        let device = bus.clone().devices().unwrap().remove(0);
        let mut diagnostic = MassStorageDiagnostic::new(bus);
        diagnostic.send(&device, &packet).unwrap();
        // One packet of the two that leave mass storage mode: the port stays
        // open for the second; the original closes it after both.
        diagnostic.close();
        let got: Vec<Vec<u8>> = journal
            .lock()
            .unwrap()
            .iter()
            .map(|(_, data)| data.clone())
            .collect();
        assert_eq!(got, writes, "{name}");
        compared += 1;
    }
    assert_eq!(compared, 2);
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

// ----------------------------------------------------------------------
// Switching off
// ----------------------------------------------------------------------

#[test]
fn switching_off_from_the_uefi_applications_and_the_flashing_platform() {
    for (mode, command) in [
        (Mode::Flash, "F:NOKZ"),
        (Mode::BootManager, "BM:NOKZ"),
        (Mode::Ufp, "UFP:NOKZ"),
    ] {
        let mut rig = Rig::modern(mode);
        let (said, mut say) = messages();
        let mut options = SwitchOptions {
            progress: Some(&mut say),
            ..SwitchOptions::default()
        };
        rig.off(&mut options).unwrap();
        assert_eq!(rig.sent(), [command]);
        assert_eq!(
            *said.borrow(),
            ["Please disconnect your device. Waiting..."]
        );
        assert!(rig.session.candidates().unwrap().is_empty());
    }
}

#[test]
fn switching_off_from_mass_storage_goes_through_the_boot_manager() {
    let mut rig = Rig::modern(Mode::MassStorage);
    let mut send = rig.diagnostic();
    let mut options = SwitchOptions {
        diagnostic: Some(&mut send),
        ..SwitchOptions::default()
    };
    rig.off(&mut options).unwrap();
    assert_eq!(rig.sent(), ["MS:0700000008000000", "BM:NOKV", "BM:NOKZ"]);
    assert_eq!(rig.took(), secs(8.0));
}

#[test]
fn the_operating_system_cannot_be_switched_off() {
    let mut rig = Rig::modern(Mode::Normal);
    let error = rig.off(&mut SwitchOptions::default());
    assert!(
        matches!(error, Err(Error::CannotSwitchOff { from: Mode::Normal })),
        "{error:?}"
    );
    assert!(rig.sent().is_empty());
}

// ----------------------------------------------------------------------
// Phones that do not do what they are told
// ----------------------------------------------------------------------

/// A phone in the flash application that answers its type and then the
/// commands of `reactions`.
fn staged_flash_phone(reactions: Vec<(Vec<u8>, Reaction)>, more: Vec<Stage>) -> StagedPhone {
    let info = b"NOKV\0\x02\x02\x00\x02\x1B\x00".to_vec();
    let mut first = vec![
        (b"NOKV".to_vec(), Reaction::answer(info)),
        (b"NOKD".to_vec(), Reaction::answer(*b"NOKD")),
    ];
    first.extend(reactions);
    let mut stages = vec![Stage::new(Presence::new(0x0421, 0x066E), table(first))];
    stages.extend(more);
    StagedPhone::new(stages)
}

fn connect(bus: &SimBus) -> (Session<SimBus>, Phone<SimLink>) {
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    (session, phone)
}

#[test]
fn a_phone_that_never_leaves() {
    let bus = SimBus::new();
    bus.plug(
        "port-1",
        staged_flash_phone(vec![(b"NOKR".to_vec(), Reaction::silence())], vec![]),
    );
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let error = switch_to(
        &mut session,
        phone,
        Mode::Normal,
        &mut SwitchOptions::default(),
    );
    assert!(matches!(error, Err(Error::StillThere { .. })), "{error:?}");
    assert_eq!(bus.now() - start, LEAVE_TIMEOUT);
}

#[test]
fn a_phone_that_never_comes_back() {
    let bus = SimBus::new();
    bus.plug(
        "port-1",
        staged_flash_phone(
            vec![(b"NOKR".to_vec(), Reaction::silence().and_switch_off())],
            vec![],
        ),
    );
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let mut options = SwitchOptions {
        boot_loader_within: secs(20.0),
        ..SwitchOptions::default()
    };
    let error = switch_to(&mut session, phone, Mode::BootManager, &mut options);
    assert!(matches!(error, Err(Error::NoPhone { .. })), "{error:?}");
    assert_eq!(bus.now() - start, secs(20.0));
}

#[test]
fn a_phone_that_comes_back_in_the_wrong_mode() {
    let bus = SimBus::new();
    // Told to restart into the boot manager, it shows up as UFP.
    let ufp = Stage::silent(Presence::new(0x045E, 0x0658));
    bus.plug(
        "port-1",
        staged_flash_phone(
            vec![(b"NOKR".to_vec(), Reaction::silence().and_go(secs(5.0), 1))],
            vec![ufp],
        ),
    );
    let (mut session, phone) = connect(&bus);
    let error = switch_to(
        &mut session,
        phone,
        Mode::BootManager,
        &mut SwitchOptions::default(),
    );
    assert!(
        matches!(
            error,
            Err(Error::WrongMode {
                wanted: Mode::BootManager,
                found: Mode::Ufp
            })
        ),
        "{error:?}"
    );
}

#[test]
fn a_phone_that_answers_nothing() {
    let bus = SimBus::new();
    bus.plug(
        "port-1",
        StagedPhone::new(vec![Stage::silent(Presence::new(0x0421, 0x066E))]),
    );
    let (mut session, phone) = connect(&bus);
    // A silent UEFI phone is taken for the flash application, as the
    // original does.
    assert_eq!(phone.mode(), Mode::Flash);
    let start = bus.now();
    let error = switch_to(
        &mut session,
        phone,
        Mode::PhoneInfo,
        &mut SwitchOptions::default(),
    );
    assert!(
        matches!(
            error,
            Err(Error::Uefi(lumia_flashapp::Error::BadConnection(_)))
        ),
        "{error:?}"
    );
    assert_eq!(bus.now() - start, DEFAULT_TRANSFER_TIMEOUT);
}

#[test]
fn a_second_phone_on_the_bus_is_left_alone() {
    let bus = SimBus::new();
    let first = SimLumia::new(LumiaProfile::default(), Mode::Normal);
    let journal = first.journal();
    let second = SimLumia::new(LumiaProfile::default(), Mode::Flash);
    let other = second.journal();
    bus.plug("port-1", first);
    let mut session = Session::new(bus.clone());
    let phone = session.connect(Duration::from_secs(1)).unwrap().phone;
    bus.plug("port-2", second);
    let phone = switch_to(
        &mut session,
        phone,
        Mode::Flash,
        &mut SwitchOptions::default(),
    )
    .unwrap();
    assert_eq!(phone.mode(), Mode::Flash);
    assert_eq!(session.device().unwrap().socket, "port-1");
    assert_eq!(
        commands(&journal),
        [
            "N:ReadProductCode",
            "N:SetDeviceMode Flash",
            "F:NOKV",
            "F:NOKD"
        ]
    );
    assert!(commands(&other).is_empty());
}

#[test]
fn a_step_on_the_way_that_fails_ends_the_switch() {
    // From the operating system to Qualcomm download mode through flash
    // mode, where the phone refuses the last step.
    let bus = SimBus::new();
    let info = b"NOKV\0\x02\x02\x00\x02\x1B\x00".to_vec();
    let flash = Stage::new(
        Presence::new(0x0421, 0x066E),
        table(vec![
            (b"NOKV".to_vec(), Reaction::answer(info)),
            (b"NOKD".to_vec(), Reaction::answer(*b"NOKD")),
            (b"NOKXCBE".to_vec(), Reaction::answer(*b"NOKU")),
        ]),
    );
    let set_mode = br#"{"jsonrpc":"2.0","id":1,"method":"SetDeviceMode","params":{"DeviceMode":"Flash","ResetMethod":"HwReset","MessageVersion":0}}"#;
    let phone = StagedPhone::new(vec![
        Stage::new(normal(), move |data: &[u8]| {
            if asks_product_code(data) {
                return product_code("059X2P1");
            }
            assert_eq!(data, set_mode, "the request of the original");
            Reaction::silence().and_go(secs(8.0), 1)
        }),
        flash,
    ]);
    let journal = phone.journal();
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let error = switch_to(
        &mut session,
        phone,
        Mode::QualcommDownload,
        &mut SwitchOptions::default(),
    );
    assert!(
        matches!(
            &error,
            Err(Error::SwitchRefused { message: "Failed to switch to Qualcomm Download mode", source })
                if matches!(**source, Error::Uefi(lumia_flashapp::Error::NotSupported))
        ),
        "{error:?}"
    );
    let sent: Vec<_> = journal
        .lock()
        .unwrap()
        .iter()
        .map(|(stage, data)| (*stage, data.clone()))
        .collect();
    assert_eq!(sent.last().unwrap(), &(1, b"NOKXCBE".to_vec()));
    assert_eq!(bus.now() - start, secs(8.0));
    assert_eq!(session.last_mode(), Some(Mode::Flash));
}

// ----------------------------------------------------------------------
// Windows that has just started
// ----------------------------------------------------------------------

fn normal() -> Presence {
    Presence::new(0x0421, 0x0661)
}

fn asks_product_code(data: &[u8]) -> bool {
    String::from_utf8_lossy(data).contains("\"ReadProductCode\"")
}

fn product_code(code: &str) -> Reaction {
    let answer = format!(r#"{{"jsonrpc":"2.0","id":0,"result":{{"ProductCode":"{code}"}}}}"#);
    Reaction::answer(answer.into_bytes())
}

/// The flash application, as far as a switch to it asks.
fn flash_stage() -> Stage {
    let info = b"NOKV\0\x02\x02\x00\x02\x1B\x00".to_vec();
    Stage::new(
        Presence::new(0x0421, 0x066E),
        table(vec![
            (b"NOKV".to_vec(), Reaction::answer(info)),
            (b"NOKD".to_vec(), Reaction::answer(*b"NOKD")),
        ]),
    )
}

/// Windows on a Lumia 730 that has just started: it answers at once, but
/// has no product code the first `without` times it is asked for it. A
/// restart command that comes before that makes it silent for good; a later
/// one sends the phone to stage 1.
fn starting_windows(without: usize) -> Stage {
    let mut asked = 0;
    let mut deaf = false;
    Stage::new(normal(), move |data| {
        if deaf {
            return Reaction::silence();
        }
        if asks_product_code(data) {
            asked += 1;
            return product_code(if asked > without { "059X2P1" } else { "" });
        }
        if asked > without {
            return Reaction::silence().and_go(secs(8.0), 1);
        }
        deaf = true;
        Reaction::silence()
    })
}

/// The methods of the requests that reached stage 0 in normal mode.
fn methods(journal: &crate::sim::Journal) -> Vec<String> {
    let journal = journal.lock().unwrap();
    let requests = journal.iter().filter(|(stage, _)| *stage == 0);
    requests
        .map(|(_, data)| {
            let text = String::from_utf8_lossy(data);
            let name = text.split("\"method\":\"").nth(1).unwrap();
            name.split('"').next().unwrap().to_owned()
        })
        .collect()
}

const WAITING: &str = "Waiting for Windows on the phone to finish starting...";

#[test]
fn the_restart_command_waits_until_windows_has_started() {
    let bus = SimBus::new();
    let phone = StagedPhone::new(vec![starting_windows(3), flash_stage()]);
    let journal = phone.journal();
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    let phone = switch_to(&mut session, phone, Mode::Flash, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Flash);
    assert_eq!(
        methods(&journal),
        [
            "ReadProductCode",
            "ReadProductCode",
            "ReadProductCode",
            "ReadProductCode",
            "SetDeviceMode"
        ]
    );
    assert_eq!(
        *said.borrow(),
        [WAITING, "Rebooting phone to Flash mode..."]
    );
    // Three pauses of 2 seconds, then the restart.
    assert_eq!(bus.now() - start, secs(6.0 + 8.0));
}

#[test]
fn a_phone_without_a_product_code_is_restarted_after_a_while() {
    let bus = SimBus::new();
    let error = br#"{"jsonrpc":"2.0","id":0,"error":{"code":-32601,"message":"Method not found"}}"#;
    let phone = StagedPhone::new(vec![
        Stage::new(normal(), move |data| {
            if asks_product_code(data) {
                return Reaction::answer(*error);
            }
            Reaction::silence().and_go(secs(8.0), 1)
        }),
        flash_stage(),
    ]);
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let mut options = SwitchOptions::default();
    let phone = switch_to(&mut session, phone, Mode::Flash, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Flash);
    assert_eq!(bus.now() - start, WINDOWS_TIMEOUT + secs(8.0));
}

#[test]
fn a_silent_phone_in_normal_mode_gets_no_restart_command() {
    let bus = SimBus::new();
    let phone = StagedPhone::new(vec![Stage::silent(normal())]);
    let journal = phone.journal();
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let mut options = SwitchOptions::default();
    let error = switch_to(&mut session, phone, Mode::Flash, &mut options)
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "no answer from the phone: the phone did not answer in time"
    );
    assert_eq!(methods(&journal), ["ReadProductCode"]);
    assert_eq!(bus.now() - start, secs(30.0));
}

/// A phone in flash mode that comes back as `windows` 30 seconds after it
/// was told to restart.
fn restarting_into(windows: Stage) -> StagedPhone {
    let restart = Reaction::silence().and_go(secs(30.0), 1);
    staged_flash_phone(vec![(b"NOKR".to_vec(), restart)], vec![windows])
}

#[test]
fn normal_mode_is_reported_when_windows_has_started() {
    let bus = SimBus::new();
    bus.plug("port-1", restarting_into(starting_windows(2)));
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    let phone = switch_to(&mut session, phone, Mode::Normal, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Normal);
    assert_eq!(
        *said.borrow(),
        ["Rebooting phone to Normal mode...", WAITING]
    );
    assert_eq!(bus.now() - start, secs(30.0 + 4.0));
}

#[test]
fn a_phone_that_is_in_normal_mode_already_is_waited_for_too() {
    let bus = SimBus::new();
    bus.plug("port-1", StagedPhone::new(vec![starting_windows(1)]));
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let mut options = SwitchOptions::default();
    let phone = switch_to(&mut session, phone, Mode::Normal, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Normal);
    assert_eq!(bus.now() - start, secs(2.0));
}

#[test]
fn a_silent_phone_that_arrives_in_normal_mode_is_a_warning() {
    let bus = SimBus::new();
    bus.plug("port-1", restarting_into(Stage::silent(normal())));
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let (said, mut say) = messages();
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    let phone = switch_to(&mut session, phone, Mode::Normal, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Normal);
    assert_eq!(
        *said.borrow(),
        [
            "Rebooting phone to Normal mode...",
            "WARNING: Windows on the phone may not be ready: no answer from the phone: the phone \
             did not answer in time"
        ]
    );
    assert_eq!(bus.now() - start, secs(30.0 + 30.0));
}

#[test]
fn the_wait_for_windows_ends_with_the_time_to_come_back() {
    let bus = SimBus::new();
    bus.plug("port-1", restarting_into(starting_windows(usize::MAX)));
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let mut options = SwitchOptions {
        operating_system_within: secs(40.0),
        ..SwitchOptions::default()
    };
    let phone = switch_to(&mut session, phone, Mode::Normal, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Normal);
    assert_eq!(bus.now() - start, secs(40.0));
}

#[test]
fn a_phone_in_normal_mode_may_leave_late() {
    let bus = SimBus::new();
    let phone = StagedPhone::new(vec![
        Stage::new(normal(), |data| {
            if asks_product_code(data) {
                return product_code("059X2P1");
            }
            Reaction::silence().and_become(1)
        }),
        // Still the same device, until Windows has shut down.
        Stage::silent(normal()).moving_on(secs(100.0), 2),
        flash_stage(),
    ]);
    bus.plug("port-1", phone);
    let (mut session, phone) = connect(&bus);
    let start = bus.now();
    let mut options = SwitchOptions::default();
    let phone = switch_to(&mut session, phone, Mode::Flash, &mut options).unwrap();
    assert_eq!(phone.mode(), Mode::Flash);
    assert_eq!(bus.now() - start, secs(100.0));
}
