//! The custom flash and the operations on it against phones simulated in
//! memory: what is sent, how long is waited, and what happens when the phone
//! does not come back, comes back in the wrong mode, or stops answering.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{FakeLumia, PHONE_PARTITIONS, Restart, Settings};
use wpi_core::sim::SimBus;
use wpi_core::{Mode, Phone, Session};
use wpi_customflash::v2::FlashProfile;
use wpi_unlock::{
    Activity, ConfigStore, CustomFlash, Error, Event, FindProfileOutcome, FlashPart, Flasher, Host,
    Limits, ManualReset, MemoryStore, PhoneIdentity, ProfileSharing, ProfileStore, SharedLookup,
    Wait,
};

// ---------------------------------------------------------------------------
// The set-up
// ---------------------------------------------------------------------------

struct Rig {
    bus: SimBus,
    phone: FakeLumia,
    session: Session<SimBus>,
    first: Option<Phone<wpi_core::sim::SimLink>>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(settings: Settings) -> Self {
        let bus = SimBus::new();
        let phone = FakeLumia::new(settings);
        bus.plug("1", phone.clone());
        let mut session = Session::new(bus.clone());
        let found = session.connect(Duration::from_secs(1)).unwrap();
        Rig {
            bus,
            phone,
            session,
            first: Some(found.phone),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn take(&mut self) -> Phone<wpi_core::sim::SimLink> {
        self.first.take().unwrap()
    }

    /// An FFU image of the phone to borrow headers from.
    fn ffu(&self) -> PathBuf {
        let path = self.dir.path().join("reference.ffu");
        if !path.exists() {
            std::fs::write(
                &path,
                common::synthetic_ffu(&common::uefi_partition(), 4000),
            )
            .unwrap();
        }
        path
    }
}

/// Hears everything; can act on a request for a manual restart.
#[derive(Default)]
struct Recorder {
    events: Vec<String>,
    manual: Vec<ManualReset>,
    statuses: Vec<(Activity, Option<String>)>,
    on_manual_reset: Option<FakeLumia>,
}

impl Recorder {
    fn helping(phone: &FakeLumia) -> Self {
        Recorder {
            on_manual_reset: Some(phone.clone()),
            ..Recorder::default()
        }
    }
}

impl Host for Recorder {
    fn event(&mut self, event: Event<'_>) {
        self.events.push(format!("{event:?}"));
        match event {
            Event::ManualReset(reason) => {
                self.manual.push(reason);
                if let Some(phone) = &self.on_manual_reset {
                    phone.power_cycle();
                }
            }
            Event::Status {
                activity, message, ..
            } => {
                self.statuses.push((activity, message.map(str::to_owned)));
                if activity == Activity::WaitingForManualReset
                    && let Some(phone) = &self.on_manual_reset
                {
                    phone.power_cycle();
                }
            }
            _ => {}
        }
    }

    fn update_time(&mut self) -> String {
        "2026-12-13 12:00:00Z".to_owned()
    }
}

fn part_data(chunks: usize, seed: u8) -> Vec<u8> {
    (0..chunks * common::CHUNK)
        .map(|index| (index % 253) as u8 ^ seed)
        .collect()
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// The commands of the older method from its start up to the first attempt,
/// on a phone in flash mode with a modern flash application.
const OLDER_START: &[&str] = &[
    "NOKV", "NOKXFR", "NOKXFR", "NOKV", "NOKXCBP", "NOKD", "NOKD", "NOKV", "NOKXPHT", "NOKXPHC",
    "NOKXPHI", "NOKV", "NOKXCBF", "NOKD", "NOKD", "NOKV", "NOKT",
];

// ---------------------------------------------------------------------------
// The newer method
// ---------------------------------------------------------------------------

#[test]
fn the_newer_method_writes_and_waits_for_the_phone_to_leave() {
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    let data = part_data(3, 1);
    let parts = [FlashPart::new(0x400, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let job = CustomFlash {
        parts: Some(&parts),
        ..CustomFlash::default()
    };
    let start = rig.bus.now();
    let left = flasher.custom_flash(&mut rig.session, phone, &job).unwrap();
    assert!(left.is_none(), "the phone left for its restart");
    assert_eq!(
        rig.phone.commands(),
        names(&[
            "NOKD", "NOKV", "NOKT", "NOKXFR", "NOKXFR", "NOKT", "NOKXFS", "NOKXFS", "NOKR"
        ])
    );
    // The phone left at once: nothing was waited for.
    assert!(rig.bus.now() - start < Duration::from_secs(1));
}

#[test]
fn a_phone_that_does_not_leave_after_the_newer_method_ends_it_after_the_limit() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Ignore]);
    let data = part_data(1, 2);
    let parts = [FlashPart::new(0x400, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let start = rig.bus.now();
    let error = flasher
        .newer_method(&mut rig.session, phone, &parts, true)
        .unwrap_err();
    let Error::CustomFlashFailed { cause: Some(cause) } = &error else {
        panic!("{error:?}");
    };
    assert!(matches!(
        **cause,
        Error::Timeout {
            what: Wait::LeaveAfterFlash,
            ..
        }
    ));
    let waited = rig.bus.now() - start;
    assert!(
        waited >= Duration::from_secs(30) && waited < Duration::from_secs(31),
        "{waited:?}"
    );
}

#[test]
fn a_misaligned_part_is_refused_before_anything_is_sent() {
    let mut rig = Rig::new(Settings::default());
    let data = part_data(1, 3);
    let parts = [FlashPart::new(0x401, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let error = flasher
        .newer_method(&mut rig.session, phone, &parts, true)
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Plan(wpi_customflash::Error::StartSectorAlignment { .. })
        ),
        "{error:?}"
    );
    assert_eq!(rig.phone.commands(), names(&["NOKD"]));
}

// ---------------------------------------------------------------------------
// The fall back from the newer to the older method
// ---------------------------------------------------------------------------

#[test]
fn a_phone_that_does_not_answer_the_newer_method_gets_the_older_one() {
    let mut rig = Rig::new(Settings {
        fail_ffu_index: 0,
        fail_ffu_no_answer: true,
        ..Settings::default()
    });
    let ffu = rig.ffu();
    let data = part_data(2, 4);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let job = CustomFlash {
        ffu: Some(ffu),
        parts: Some(&parts),
        ..CustomFlash::default()
    };
    let start = rig.bus.now();
    flasher.custom_flash(&mut rig.session, phone, &job).unwrap();
    assert!(
        flasher
            .newer_method_failed_for()
            .contains("Nokia.TEST.P0001")
    );

    let commands = rig.phone.commands();
    let header = commands.iter().position(|name| name == "NOKXFS").unwrap();
    // The header of the newer method got no answer: the phone is restarted
    // and the older method starts on the new connection, with its restart.
    assert_eq!(&commands[header + 1..header + 3], ["NOKR", "NOKD"]);
    let older = &commands[header + 3..];
    assert_eq!(&older[..OLDER_START.len()], names(OLDER_START));
    assert_eq!(
        &older[OLDER_START.len()..OLDER_START.len() + 2],
        ["NOKR", "NOKD"]
    );
    assert_eq!(commands.last().unwrap(), "NOKR");
    // 30 s for the header that got no answer, then only short waits.
    let waited = rig.bus.now() - start;
    assert!(
        waited >= Duration::from_secs(30) && waited < Duration::from_secs(40),
        "{waited:?}"
    );
}

#[test]
fn after_the_newer_method_failed_once_the_older_one_is_used_at_once() {
    let mut rig = Rig::new(Settings {
        fail_ffu_index: 0,
        fail_ffu_no_answer: true,
        ..Settings::default()
    });
    let ffu = rig.ffu();
    let data = part_data(2, 5);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let job = CustomFlash {
        ffu: Some(ffu),
        parts: Some(&parts),
        ..CustomFlash::default()
    };
    let phone = rig.take();
    flasher.custom_flash(&mut rig.session, phone, &job).unwrap();

    // The phone restarted at the end; the run goes on with it.
    let phone = rig.session.connect(Duration::from_secs(60)).unwrap().phone;
    let before = rig.phone.commands().len();
    flasher.custom_flash(&mut rig.session, phone, &job).unwrap();
    let second: Vec<String> = rig.phone.commands()[before..].to_vec();
    // No header of the newer method: the gpt chunk and phone info, then the
    // older method.
    assert_eq!(&second[..4], names(&["NOKV", "NOKT", "NOKXFR", "NOKXFR"]));
    assert_eq!(&second[4..6], ["NOKV", "NOKXCBP"]);
}

#[test]
fn a_stalled_phone_that_does_not_restart_is_restarted_by_hand() {
    let mut rig = Rig::new(Settings {
        fail_ffu_index: 0,
        fail_ffu_no_answer: true,
        ..Settings::default()
    });
    // The reset of the stalled flash application does nothing.
    rig.phone.restarts(&[Restart::Ignore]);
    let ffu = rig.ffu();
    let data = part_data(2, 6);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::helping(&rig.phone);
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let job = CustomFlash {
        ffu: Some(ffu),
        parts: Some(&parts),
        ..CustomFlash::default()
    };
    let phone = rig.take();
    let start = rig.bus.now();
    flasher.custom_flash(&mut rig.session, phone, &job).unwrap();
    drop(flasher);
    assert!(host.statuses.iter().any(|(activity, message)| {
        *activity == Activity::WaitingForManualReset
            && message.as_deref() == Some("You need to manually reset your phone now!")
    }));
    // 30 s for the header, 20 s for the phone to restart by itself.
    let waited = rig.bus.now() - start;
    assert!(
        waited >= Duration::from_secs(50) && waited < Duration::from_secs(60),
        "{waited:?}"
    );
}

// ---------------------------------------------------------------------------
// The restart before the older method
// ---------------------------------------------------------------------------

fn older_job<'a>(ffu: PathBuf, parts: &'a [FlashPart<'a>]) -> CustomFlash<'a> {
    CustomFlash {
        ffu: Some(ffu),
        parts: Some(parts),
        clear_flashing_status_at_end: false,
        ..CustomFlash::default()
    }
}

#[test]
fn the_older_method_restarts_the_phone_first() {
    let mut rig = Rig::new(Settings::default());
    let ffu = rig.ffu();
    let data = part_data(2, 7);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    flasher
        .custom_flash(&mut rig.session, phone, &older_job(ffu, &parts))
        .unwrap();
    let commands = rig.phone.commands();
    // The dispatcher's own reading of the partition table and phone info.
    assert_eq!(
        &commands[..5],
        names(&["NOKD", "NOKV", "NOKT", "NOKXFR", "NOKXFR"])
    );
    let rest = &commands[5..];
    // The older method reads the phone info from the cache of this connection.
    assert_eq!(rest[0], "NOKV");
    assert_eq!(rest[1], "NOKXCBP");
    let reset = rest.iter().position(|name| name == "NOKR").unwrap();
    assert_eq!(rest[reset - 1], "NOKT");
    // Back from the restart the phone is only told to stay awake by the
    // notifier; the first attempt starts.
    assert_eq!(&rest[reset + 1..reset + 4], ["NOKD", "NOKXFFS", "NOKXFFE"]);
    // The flashing status is kept: the phone is made to crash at the end and
    // comes back.
    assert_eq!(&commands[commands.len() - 2..], ["NOKR", "NOKD"]);
    let saved = store.profile(
        &PhoneIdentity {
            platform_id: Some("Nokia.TEST.P0001".into()),
            phone_firmware: Some("02540.00019.14522.26003".into()),
            ..PhoneIdentity::default()
        },
        None,
    );
    assert!(saved.is_some(), "the profile that worked is saved");
}

#[test]
fn a_phone_that_never_comes_back_ends_after_the_manual_restart_limit() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Never]);
    let ffu = rig.ffu();
    let data = part_data(2, 8);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let limits = Limits {
        manual_reset: Duration::from_secs(120),
        ..Limits::default()
    };
    let mut flasher = Flasher::new(&mut host, &mut store).with_limits(limits);
    let phone = rig.take();
    let start = rig.bus.now();
    let error = flasher
        .older_method(&mut rig.session, phone, &older_job(ffu, &parts))
        .unwrap_err();
    drop(flasher);
    assert!(
        matches!(
            error,
            Error::Timeout {
                what: Wait::ManualResetReturn,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        host.manual,
        [ManualReset::NotResponding { timed_out: true }]
    );
    // 40 s for the phone to come back, then the limit for the manual restart.
    let waited = rig.bus.now() - start;
    assert!(
        waited >= Duration::from_secs(160) && waited < Duration::from_secs(162),
        "{waited:?}"
    );
}

#[test]
fn a_phone_that_comes_back_in_the_wrong_mode_is_refused() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Back {
        away: Duration::from_secs(2),
        app: 'P',
    }]);
    let ffu = rig.ffu();
    let data = part_data(2, 9);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let error = flasher
        .older_method(&mut rig.session, phone, &older_job(ffu, &parts))
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::WrongMode {
                found: Some(Mode::PhoneInfo)
            }
        ),
        "{error:?}"
    );
}

#[test]
fn a_phone_in_emergency_mode_without_programmer_is_restarted_by_hand() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Emergency {
        away: Duration::from_secs(2),
        stay: None,
    }]);
    let ffu = rig.ffu();
    let data = part_data(2, 10);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::helping(&rig.phone);
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let start = rig.bus.now();
    flasher
        .older_method(&mut rig.session, phone, &older_job(ffu, &parts))
        .unwrap();
    drop(flasher);
    assert_eq!(host.manual, [ManualReset::EmergencyWithoutProgrammer]);
    // Two seconds away, 40 s in emergency mode in vain, a second for the
    // manual restart.
    let waited = rig.bus.now() - start;
    assert!(
        waited >= Duration::from_secs(42) && waited < Duration::from_secs(50),
        "{waited:?}"
    );
    assert!(
        host.events
            .iter()
            .any(|event| event.contains("No emergency programmer file found"))
    );
}

#[test]
fn a_phone_in_emergency_mode_that_restarts_by_itself_needs_no_help() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Emergency {
        away: Duration::from_secs(2),
        stay: Some(Duration::from_secs(10)),
    }]);
    let ffu = rig.ffu();
    let data = part_data(2, 11);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    flasher
        .older_method(&mut rig.session, phone, &older_job(ffu, &parts))
        .unwrap();
    drop(flasher);
    assert!(host.manual.is_empty());
}

#[test]
fn a_programmer_that_does_not_start_leads_to_a_manual_restart() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Emergency {
        away: Duration::from_secs(2),
        stay: None,
    }]);
    let ffu = rig.ffu();
    let programmer = rig.dir.path().join("programmer.mbn");
    std::fs::write(&programmer, [0u8; 0x100]).unwrap();
    let data = part_data(2, 12);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::helping(&rig.phone);
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let job = CustomFlash {
        programmer: Some(programmer),
        ..older_job(ffu, &parts)
    };
    flasher.older_method(&mut rig.session, phone, &job).unwrap();
    drop(flasher);
    assert_eq!(host.manual, [ManualReset::EmergencyProgrammerFailed]);
    // The programmer waited for the hello of the phone, which never came.
    assert!(rig.phone.journal().iter().all(|entry| !entry.emergency));
}

// ---------------------------------------------------------------------------
// A phone that stops answering
// ---------------------------------------------------------------------------

/// Runs the older method (without the restart first) on a phone that stops
/// answering at the `nth` command that starts with `prefix`.
fn silent_run(prefix: &str, nth: usize) -> (Result<(), Error>, FakeLumia, Duration, Recorder) {
    let mut rig = Rig::new(Settings::default());
    rig.phone.silent_from(prefix, nth);
    let ffu = rig.ffu();
    let data = part_data(2, 13);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let limits = Limits {
        manual_reset: Duration::from_secs(60),
        app_switch: Duration::from_secs(60),
        ..Limits::default()
    };
    let mut flasher = Flasher::new(&mut host, &mut store).with_limits(limits);
    let phone = rig.take();
    let job = CustomFlash {
        do_reset_first: false,
        ..older_job(ffu, &parts)
    };
    let start = rig.bus.now();
    let result = flasher
        .older_method(&mut rig.session, phone, &job)
        .map(|_| ());
    drop(flasher);
    let waited = rig.bus.now() - start;
    (result, rig.phone, waited, host)
}

fn is_lost_connection(error: &Error) -> bool {
    error.is_bad_connection()
}

#[test]
fn silence_while_the_phone_is_identified_ends_the_flash() {
    // Like the original, a parameter or variable without an answer is taken
    // as missing and the next question is asked, each with the time limit
    // of 30 s, until a command that must be answered fails:
    // - FVER and RRKH, the NOKV before the switch, the switch itself;
    // - TYPE, CTR and IMEI, the NOKV before the switch, the switch itself;
    // - the NOKV of the phone info application and of the switch after it.
    for (prefix, nth, reads) in [("NOKXFR", 1, 4), ("NOKXPH", 1, 5), ("NOKV", 2, 2)] {
        let (result, _, waited, _) = silent_run(prefix, nth);
        let error = result.unwrap_err();
        assert!(is_lost_connection(&error), "{prefix}: {error:?}");
        assert_eq!(waited, Duration::from_secs(30) * reads, "{prefix}");
    }
}

#[test]
fn silence_after_a_switch_of_application_ends_the_flash() {
    // The phone info application stays silent after it took over: it is
    // asked with the short limit whether it is awake, then for its
    // information with the long one.
    let (result, phone, waited, _) = silent_run("NOKXCBP", 1);
    let error = result.unwrap_err();
    assert!(is_lost_connection(&error), "{error:?}");
    assert!(phone.commands().contains(&"NOKXCBP".to_owned()));
    assert!(waited < Duration::from_secs(100), "{waited:?}");
}

#[test]
fn silence_while_reading_the_partition_table_ends_the_flash() {
    let (result, _, _, _) = silent_run("NOKT", 1);
    assert!(is_lost_connection(&result.unwrap_err()));
}

#[test]
fn silence_while_the_buffers_are_allocated_starts_a_new_attempt() {
    let (result, phone, _, host) = silent_run("NOKXFFS", 1);
    result.unwrap();
    let commands = phone.commands();
    let first = commands.iter().position(|name| name == "NOKXFFS").unwrap();
    // No answer, the phone is reset and the attempt starts over.
    assert_eq!(
        &commands[first + 1..first + 5],
        ["NOKR", "NOKD", "NOKD", "NOKXFFS"]
    );
    assert!(host.manual.is_empty());
}

#[test]
fn silence_during_an_attempt_restarts_the_phone_and_tries_again() {
    for nth in 1..=8 {
        let (result, phone, waited, host) = silent_run("NOKXFS", nth);
        result.unwrap_or_else(|error| panic!("NOKXFS {nth}: {error:?}"));
        assert!(host.manual.is_empty(), "NOKXFS {nth}");
        let commands = phone.commands();
        let reset = commands.iter().position(|name| name == "NOKR").unwrap();
        assert_eq!(
            &commands[reset + 1..reset + 3],
            ["NOKD", "NOKD"],
            "NOKXFS {nth}"
        );
        // The read that got no answer, half a second for the phone to drop
        // the connection, and the restart.
        assert!(waited < Duration::from_secs(40), "NOKXFS {nth}: {waited:?}");
    }
}

#[test]
fn a_silent_phone_that_ignores_the_reset_needs_a_manual_restart() {
    let mut rig = Rig::new(Settings::default());
    rig.phone.silent_from("NOKXFS", 2);
    rig.phone.restarts(&[Restart::Ignore]);
    let ffu = rig.ffu();
    let data = part_data(2, 14);
    let parts = [FlashPart::new(0x800, &data)];
    let mut host = Recorder::helping(&rig.phone);
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let job = CustomFlash {
        do_reset_first: false,
        ..older_job(ffu, &parts)
    };
    let start = rig.bus.now();
    flasher.older_method(&mut rig.session, phone, &job).unwrap();
    drop(flasher);
    // The phone did not drop the connection within 20 s.
    assert_eq!(
        host.manual,
        [ManualReset::NotResponding { timed_out: true }]
    );
    // 10 s for the read of the attempt, half a second for the phone to drop
    // the connection, 20 s for it to restart, then the manual restart.
    let waited = rig.bus.now() - start;
    assert!(
        waited >= Duration::from_millis(30_500) && waited < Duration::from_secs(35),
        "{waited:?}"
    );
}

// ---------------------------------------------------------------------------
// The partition table of a phone with a secure boot loader
// ---------------------------------------------------------------------------

#[test]
fn a_secure_boot_loader_gives_the_partition_table_through_the_boot_manager() {
    let mut rig = Rig::new(Settings {
        // Secure FFU on, neither authenticated nor an RDC.
        security: [0x03, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x01],
        ..Settings::default()
    });
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let (chunk, phone) = flasher
        .gpt_chunk_from_flash_or_boot_manager(&mut rig.session, phone, 0x20000)
        .unwrap();
    assert_eq!(chunk.len(), 0x20000);
    assert_eq!(phone.map(|phone| phone.mode()), Some(Mode::Flash));
    assert_eq!(
        rig.phone.commands(),
        names(&[
            "NOKD", "NOKV", "NOKV", "NOKXCBB", "NOKD", "NOKT", "NOKV", "NOKV", "NOKXCBF", "NOKD",
            "NOKD"
        ])
    );
}

// ---------------------------------------------------------------------------
// Flash applications of protocol 1
// ---------------------------------------------------------------------------

#[test]
fn an_old_flash_application_gets_plain_sector_writes() {
    let mut rig = Rig::new(Settings {
        flash_protocol_major: 1,
        flash_protocol_minor: 9,
        ..Settings::default()
    });
    let raw = part_data(24, 15); // 3 MiB
    let unpacked = part_data(1, 16);
    let mut packed = Vec::new();
    {
        let mut writer = wpi_ffu::partition_image::CompressedPartitionWriter::new(
            &mut packed,
            unpacked.len() as u64,
        )
        .unwrap();
        std::io::Write::write_all(&mut writer, &unpacked).unwrap();
        writer.finish().unwrap();
    }
    let parts = [
        FlashPart::new(0x1000, &raw),
        FlashPart::new(0x9000, &packed),
    ];
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let job = CustomFlash {
        parts: Some(&parts),
        ..CustomFlash::default()
    };
    flasher.flash_parts(&mut rig.session, phone, &job).unwrap();
    let writes = rig.phone.sent("NOKF");
    let shape: Vec<(u32, u32, u8)> = writes
        .iter()
        .map(|entry| {
            let start = u32::from_be_bytes(entry.data[0x0B..0x0F].try_into().unwrap());
            let count = u32::from_be_bytes(entry.data[0x0F..0x13].try_into().unwrap());
            (start, count, entry.data[0x13])
        })
        .collect();
    let total = (raw.len() + packed.len()) as f64 / 512.0;
    let second = (0x1000 as f64 / total * 100.0) as u8;
    let third = (0x2000 as f64 / total * 100.0) as u8;
    assert_eq!(
        shape,
        [
            (0x1000, 0x1000, 0),
            (0x2000, 0x800, second),
            (0x9000, 0x100, third)
        ]
    );
    assert_eq!(&writes[2].data[0x40..], unpacked.as_slice());
    assert_eq!(rig.phone.commands()[..2], names(&["NOKD", "NOKV"]));
}

// ---------------------------------------------------------------------------
// The operations
// ---------------------------------------------------------------------------

#[test]
fn a_stored_profile_ends_the_search_at_once() {
    let mut rig = Rig::new(Settings::default());
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    store.save_profile(
        &PhoneIdentity {
            platform_id: Some("Nokia.TEST.P0001".into()),
            phone_firmware: Some("02540.00019.14522.26003".into()),
            ..PhoneIdentity::default()
        },
        None,
        FlashProfile {
            fill_size: 0x800,
            header_size: 0x21000,
            assume_image_header_falls_in_gap: false,
            allocate_async_buffers_on_phone: true,
        },
    );
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let (outcome, phone) = flasher
        .find_flashing_profile(&mut rig.session, phone, None, true, false)
        .unwrap();
    assert_eq!(outcome, FindProfileOutcome::AlreadyPresent);
    assert!(phone.is_some());
    assert_eq!(
        rig.phone.commands(),
        names(&["NOKD", "NOKV", "NOKXFR", "NOKXFR"])
    );
}

/// Shared profiles that have one for every phone, and count the lookups.
#[derive(Debug, Default)]
struct OneShared(AtomicUsize);

impl ProfileSharing for OneShared {
    fn find(&self, _: &PhoneIdentity, _: Option<&str>) -> Result<SharedLookup, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(SharedLookup::Found(wpi_repo::FlashProfile {
            phone_type: None,
            platform_id: None,
            product_code: None,
            phone_firmware: None,
            ffu_firmware: None,
            settings: wpi_repo::FlashSettings {
                fill_size: 0x800,
                header_size: 0x21000,
                assume_image_header_falls_in_gap: false,
                allocate_async_buffers_on_phone: true,
            },
            source: wpi_repo::ProfileSource::Shared {
                confirmed: false,
                installs: 1,
            },
        }))
    }

    fn report(&self, _: &wpi_repo::shared::FlashReport<'_>) -> Result<bool, String> {
        Ok(false)
    }
}

#[test]
fn the_search_for_a_profile_tries_a_shared_one_and_saves_it() {
    let mut rig = Rig::new(Settings::default());
    let ffu = rig.ffu();
    let mut host = Recorder::default();
    let sharing = Arc::new(OneShared::default());
    let mut store =
        ConfigStore::new(wpi_repo::Config::default(), None).with_sharing(sharing.clone());
    let phone = rig.take();
    let (outcome, _) = Flasher::new(&mut host, &mut store)
        .find_flashing_profile(&mut rig.session, phone, Some(&ffu), true, false)
        .unwrap();
    assert_eq!(outcome, FindProfileOutcome::Found);
    let saved = &store.config.flash_profiles;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].settings.header_size, 0x21000);
    assert_eq!(sharing.0.load(Ordering::SeqCst), 1);
}

#[test]
fn the_search_for_a_profile_writes_nothing_and_saves_what_worked() {
    let mut rig = Rig::new(Settings {
        fail_gpt_sends: 2,
        ..Settings::default()
    });
    let ffu = rig.ffu();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let (outcome, _) = flasher
        .find_flashing_profile(&mut rig.session, phone, Some(&ffu), true, false)
        .unwrap();
    drop(flasher);
    assert_eq!(outcome, FindProfileOutcome::Found);
    assert_eq!(store.profiles.len(), 1);
    // The phone's boot loader is not secure: the headers say "skip write".
    let headers = rig.phone.sent("NOKXFS");
    let first_v1 = headers
        .iter()
        .find(|entry| u32::from_be_bytes(entry.data[0x0C..0x10].try_into().unwrap()) == 0x0B)
        .unwrap();
    assert_eq!(first_v1.data[0x1C] & 0x01, 0x01, "skip write");
    // Of the status only the headline of the search itself and mode switches
    // reach the host.
    let others: Vec<_> = host
        .statuses
        .iter()
        .filter(|(activity, _)| *activity != Activity::SwitchingMode)
        .collect();
    assert_eq!(
        others,
        [&(
            Activity::Scanning,
            Some("Scanning for flashing-profile".to_owned())
        )]
    );
}

#[test]
fn a_partition_image_of_the_wrong_size_is_refused() {
    let mut rig = Rig::new(Settings::default());
    let image = rig.dir.path().join("plat.bin");
    std::fs::write(&image, vec![0u8; 0x200]).unwrap();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let error = flasher
        .flash_partition(&mut rig.session, phone, None, "PLAT", &image, true)
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::WrongSize {
                size: 0x200,
                expected: 0x20000
            }
        ),
        "{error:?}"
    );
}

#[test]
fn a_missing_partition_is_named() {
    let mut rig = Rig::new(Settings::default());
    let image = rig.dir.path().join("x.bin");
    std::fs::write(&image, vec![0u8; 0x200]).unwrap();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let error = flasher
        .flash_partition(&mut rig.session, phone, None, "NOPE", &image, true)
        .unwrap_err();
    assert!(
        matches!(&error, Error::PartitionNotFound(name) if name == "NOPE"),
        "{error:?}"
    );
}

#[test]
fn a_partition_is_written_with_the_newer_method() {
    let mut rig = Rig::new(Settings::default());
    let image = rig.dir.path().join("plat.bin");
    std::fs::write(&image, part_data(1, 17)).unwrap();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    flasher
        .flash_partition(&mut rig.session, phone, None, "plat", &image, true)
        .unwrap();
    assert_eq!(
        rig.phone.commands(),
        names(&[
            "NOKD", "NOKV", "NOKXFR", "NOKXFR", "NOKT", "NOKT", "NOKT", "NOKXFS", "NOKXFS", "NOKR"
        ])
    );
}

#[test]
fn clearing_the_nv_variables_moves_them_and_keeps_the_flashing_status() {
    let mut rig = Rig::new(Settings::default());
    let ffu = rig.ffu();
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut counter = 0u8;
    let mut flasher = Flasher::new(&mut host, &mut store).with_guid_source(Box::new(move || {
        counter += 1;
        wpi_bytes::Guid::from_random_bytes([counter; 16])
    }));
    let phone = rig.take();
    flasher
        .clear_nv(&mut rig.session, phone, Some(&ffu), false)
        .unwrap();
    drop(flasher);
    assert!(
        host.events
            .iter()
            .any(|event| event.contains("NV successfully cleared!"))
    );
    let commands = rig.phone.commands();
    // The older method, without its restart first, and the crash at the end.
    assert_eq!(&commands[commands.len() - 2..], ["NOKR", "NOKD"]);
    assert!(commands.contains(&"NOKXCBP".to_owned()));
}

#[test]
fn the_partition_table_for_the_nv_variables() {
    let mut gpt = wpi_gpt::Gpt::parse(common::disk_start(PHONE_PARTITIONS)).unwrap();
    let original = gpt.partition("UEFI_BS_NV").unwrap().clone();
    let mut next = 0u8;
    let changed = wpi_unlock::nv_backup_layout(&mut gpt, &mut || {
        next += 1;
        wpi_bytes::Guid::from_random_bytes([next; 16])
    })
    .unwrap();
    assert!(changed);
    let backup = gpt.partition("BACKUP_BS_NV").unwrap();
    assert_eq!(
        (backup.first_sector(), backup.last_sector()),
        (0x5100, 0x51FF)
    );
    let nv = gpt.partition("UEFI_BS_NV").unwrap();
    assert_eq!((nv.first_sector(), nv.last_sector()), (0x5200, 0x52FF));
    assert_eq!(nv.partition_guid, original.partition_guid);
    assert_eq!(nv.partition_type_guid, original.partition_type_guid);
    assert_ne!(backup.partition_guid, original.partition_guid);
    let reparsed = wpi_gpt::Gpt::parse(gpt.buffer().to_vec()).unwrap();
    assert!(reparsed.partition("BACKUP_BS_NV").is_some());
    // A second time nothing changes.
    let mut gpt = reparsed;
    assert!(!wpi_unlock::nv_backup_layout(&mut gpt, &mut || unreachable!()).unwrap());
}
