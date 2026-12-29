//! One phone, followed from mode to mode.

use std::time::Duration;

use wpi_usb::PhoneMode;

use crate::bus::{self, Bus, BusDevice, BusError};
use crate::error::Error;
use crate::phone::{Mode, Recognised, recognise};

/// How long a phone gets to leave the bus after it was told to restart.
pub const LEAVE_TIMEOUT: Duration = Duration::from_secs(30);

/// The same for a phone in normal mode. Windows that has just started shuts
/// down slowly: a Lumia 730 took up to 38 seconds.
pub const LEAVE_NORMAL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a phone gets to come back in a boot loader mode after it left.
pub const BOOT_LOADER_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a phone gets to come back with its operating system running
/// after it left. Starting Windows takes long, the first start after an
/// image was written longer still.
pub const OPERATING_SYSTEM_TIMEOUT: Duration = Duration::from_secs(600);

/// Follows one phone: finds it, tells its mode, and finds it again after it
/// restarted into another mode.
///
/// A phone that restarts leaves the bus and comes back as another USB
/// device. The session knows the socket of the phone it follows and takes
/// only what shows up there, so a second phone does not get in the way once
/// the first was found.
pub struct Session<B: Bus> {
    bus: B,
    socket: Option<String>,
    device: Option<BusDevice>,
    last_mode: Option<Mode>,
}

impl<B: Bus> Session<B> {
    /// A session on a bus. Nothing is looked for yet.
    pub fn new(bus: B) -> Self {
        Session {
            bus,
            socket: None,
            device: None,
            last_mode: None,
        }
    }

    /// The bus.
    pub fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }

    /// Ends the session and gives the bus back.
    pub fn into_bus(self) -> B {
        self.bus
    }

    /// The phone as the bus showed it when it was last found.
    pub fn device(&self) -> Option<&BusDevice> {
        self.device.as_ref()
    }

    /// The mode the phone was in when it was last found.
    pub fn last_mode(&self) -> Option<Mode> {
        self.last_mode
    }

    /// From now on only the phone in this socket is looked at. Use this when
    /// more than one phone is plugged in; see [`BusDevice::socket`].
    pub fn follow(&mut self, socket: &str) {
        self.socket = Some(socket.to_owned());
    }

    /// The phones on the bus that this session could mean: the one in the
    /// socket that is followed, or all of them as long as none is.
    pub fn candidates(&mut self) -> Result<Vec<BusDevice>, Error> {
        let socket = self.socket.clone();
        Ok(self
            .bus
            .devices()?
            .into_iter()
            .filter(|device| fits(&socket, device))
            .collect())
    }

    /// Waits until the phone is connected, opens it and finds out its mode.
    ///
    /// With no socket chosen and more than one phone plugged in this fails
    /// with [`Error::SeveralPhones`] at once, because nothing says which one
    /// is meant.
    pub fn connect(&mut self, timeout: Duration) -> Result<Recognised<B::Link>, Error> {
        let start = self.bus.elapsed();
        loop {
            let left = timeout.saturating_sub(self.bus.elapsed().saturating_sub(start));
            let socket = self.socket.clone();
            let found = bus::wait_until(&mut self.bus, left, |devices| {
                let mut fitting = devices.iter().filter(|device| fits(&socket, device));
                let first = fitting.next()?;
                Some(match fitting.next() {
                    None => Ok(first.clone()),
                    Some(_) => Err(devices
                        .iter()
                        .filter(|device| fits(&socket, device))
                        .map(BusDevice::describe)
                        .collect::<Vec<_>>()),
                })
            })?;
            let device = match found {
                None => return Err(Error::NoPhone { waited: timeout }),
                Some(Err(several)) => return Err(Error::SeveralPhones(several)),
                Some(Ok(device)) => device,
            };
            match recognise(&mut self.bus, &device, self.last_mode) {
                Ok(recognised) => {
                    if !device.socket.is_empty() {
                        self.socket = Some(device.socket.clone());
                    }
                    self.last_mode = Some(recognised.phone.mode());
                    self.device = Some(device);
                    return Ok(recognised);
                }
                // The phone left between the look at the bus and the attempt
                // to open it: go on waiting for as long as there is time.
                Err(Error::Bus(BusError::Gone(_)))
                    if self.bus.elapsed().saturating_sub(start) < timeout =>
                {
                    self.bus.pause(bus::POLL_INTERVAL);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Waits until the phone that was found last is no longer on the bus as
    /// it was: unplugged, off, or back as another device. Returns at once
    /// when no phone was found before.
    ///
    /// The caller has to close its connection to the phone before, or the
    /// operating system may keep the device.
    pub fn wait_until_gone(&mut self, timeout: Duration) -> Result<(), Error> {
        let Some(device) = self.device.take() else {
            return Ok(());
        };
        if bus::wait_until_gone(&mut self.bus, &device, timeout)? {
            Ok(())
        } else {
            let description = device.describe();
            self.device = Some(device);
            Err(Error::StillThere {
                device: description,
                waited: timeout,
            })
        }
    }

    /// For a phone that was told to restart into another mode: waits until
    /// it has left, then until it is back, and finds out its mode.
    pub fn reconnect(
        &mut self,
        leave_within: Duration,
        back_within: Duration,
    ) -> Result<Recognised<B::Link>, Error> {
        self.wait_until_gone(leave_within)?;
        self.connect(back_within)
    }

    /// Fails with [`Error::OtherPhoneDisk`] while a phone other than the one
    /// this session follows is in mass storage mode. Nothing tells which
    /// phone a disk belongs to, so this is asked before a phone becomes a
    /// disk and before a disk is used. A session that has not found a phone
    /// yet lets one disk pass, whichever phone it is of.
    pub fn refuse_other_phone_disk(&mut self) -> Result<(), Error> {
        let mut disks = self.bus.devices()?;
        disks.retain(|device| device.mode == PhoneMode::MassStorage);
        let refused = match (disks.as_slice(), self.last_mode) {
            ([], _) | ([_], None) => false,
            ([only], Some(Mode::MassStorage)) => !fits(&self.socket, only),
            _ => true,
        };
        if refused {
            return Err(Error::OtherPhoneDisk);
        }
        Ok(())
    }

    /// Notes that another application took over on the connection that is
    /// open, so the phone is in `mode` now without having left the bus.
    pub fn note_mode(&mut self, mode: Mode) {
        self.last_mode = Some(mode);
    }

    /// What this session knows about the phone it follows, to hand to a
    /// session on another view of the same bus with
    /// [`set_following`](Self::set_following).
    pub fn following(&self) -> Following {
        Following {
            socket: self.socket.clone(),
            device: self.device.clone(),
            last_mode: self.last_mode,
        }
    }

    /// Goes on where another session on the same bus stopped.
    pub fn set_following(&mut self, following: Following) {
        self.socket = following.socket;
        self.device = following.device;
        self.last_mode = following.last_mode;
    }
}

/// What a [`Session`] knows about the phone it follows: its socket, how it
/// showed on the bus when it was last found, and its mode then.
#[derive(Debug, Clone, Default)]
pub struct Following {
    socket: Option<String>,
    device: Option<BusDevice>,
    last_mode: Option<Mode>,
}

/// Whether a device is one that a session following `socket` looks at.
fn fits(socket: &Option<String>, device: &BusDevice) -> bool {
    match socket {
        None => true,
        Some(socket) => device.socket.is_empty() || device.socket == *socket,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::Phone;
    use crate::sim::{Presence, Reaction, SimBus, Stage, StagedPhone};

    fn uefi(app_type: u8) -> Stage {
        Stage::new(
            Presence::new(0x0421, 0x066E),
            move |request| match request {
                b"NOKV" => Reaction::answer(vec![b'N', b'O', b'K', b'V', 0, app_type]),
                b"NOKD" => Reaction::answer(*b"NOKD"),
                b"restart" => Reaction::silence().and_go(Duration::from_secs(12), 1),
                _ => Reaction::answer(*b"NOKU"),
            },
        )
    }

    fn normal() -> Stage {
        Stage::silent(Presence::new(0x0421, 0x0661))
    }

    #[test]
    fn the_three_uefi_applications_are_told_apart() {
        for (app_type, mode) in [
            (1, Mode::BootManager),
            (2, Mode::Flash),
            (3, Mode::PhoneInfo),
        ] {
            let bus = SimBus::new();
            let phone = StagedPhone::new(vec![uefi(app_type)]);
            let journal = phone.journal();
            bus.plug("1", phone);
            let mut session = Session::new(bus.clone());
            let found = session.connect(Duration::ZERO).unwrap();
            assert_eq!(found.phone.mode(), mode);
            assert!(found.responsive);
            assert_eq!(session.last_mode(), Some(mode));

            // Only the flash and the phone info application are told not to
            // restart by themselves.
            let sent: Vec<Vec<u8>> = journal
                .lock()
                .unwrap()
                .iter()
                .map(|(_, data)| data.clone())
                .collect();
            if mode == Mode::BootManager {
                assert_eq!(sent, [b"NOKV".to_vec()]);
            } else {
                assert_eq!(sent, [b"NOKV".to_vec(), b"NOKD".to_vec()]);
            }
            assert_eq!(bus.now(), Duration::ZERO);
        }
    }

    #[test]
    fn a_silent_uefi_application_is_taken_for_the_flash_application() {
        let bus = SimBus::new();
        let phone = StagedPhone::new(vec![Stage::silent(Presence::new(0x045E, 0x0A02))]);
        let journal = phone.journal();
        bus.plug("1", phone);
        let mut session = Session::new(bus.clone());
        let found = session.connect(Duration::ZERO).unwrap();
        assert_eq!(found.phone.mode(), Mode::Flash);
        assert!(!found.responsive);
        // One question with the short time limit, and no second one.
        assert_eq!(journal.lock().unwrap().len(), 1);
        assert_eq!(bus.now(), lumia_flashapp::FAST_PROBE_TIMEOUT);
        // The normal time limit is back in place for what follows.
        let Phone::Flash(app) = found.phone else {
            unreachable!()
        };
        assert_eq!(
            app.into_inner().time_limits().0,
            lumia_flashapp::DEFAULT_TRANSFER_TIMEOUT
        );
    }

    #[test]
    fn an_unknown_uefi_application_is_refused() {
        let bus = SimBus::new();
        bus.plug("1", StagedPhone::new(vec![uefi(9)]));
        let mut session = Session::new(bus);
        assert!(matches!(
            session.connect(Duration::ZERO),
            Err(Error::UnknownApplication(9))
        ));
    }

    #[test]
    fn a_phone_is_followed_through_a_restart() {
        let bus = SimBus::new();
        bus.plug("1", StagedPhone::new(vec![uefi(2), normal()]));
        let mut session = Session::new(bus.clone());
        let Phone::Flash(mut app) = session.connect(Duration::ZERO).unwrap().phone else {
            panic!("not the flash application");
        };
        app.send(b"restart").unwrap();
        drop(app);

        let back = session
            .reconnect(LEAVE_TIMEOUT, BOOT_LOADER_TIMEOUT)
            .unwrap();
        assert_eq!(back.phone.mode(), Mode::Normal);
        assert_eq!(bus.now(), Duration::from_secs(12));
        assert_eq!(session.device().unwrap().product_id, 0x0661);
    }

    #[test]
    fn a_phone_that_does_not_leave_or_does_not_come_back_ends_in_an_error() {
        let bus = SimBus::new();
        bus.plug("1", StagedPhone::new(vec![uefi(1), normal()]));
        let mut session = Session::new(bus.clone());
        let found = session.connect(Duration::ZERO).unwrap();
        drop(found);
        // Nothing told the phone to restart.
        let stayed = session.reconnect(Duration::from_secs(30), Duration::from_secs(60));
        assert!(matches!(stayed, Err(Error::StillThere { .. })));
        assert_eq!(bus.now(), Duration::from_secs(30));

        // It leaves, but takes longer than it is given.
        let device = session.device().unwrap().clone();
        let mut link = session.bus_mut().open(&device).unwrap();
        wpi_transport::Transport::write(&mut link, b"restart").unwrap();
        drop(link);
        let late = session.reconnect(Duration::from_secs(30), Duration::from_secs(5));
        assert!(matches!(late, Err(Error::NoPhone { .. })));
        // Later it is found.
        assert_eq!(
            session
                .connect(Duration::from_secs(60))
                .unwrap()
                .phone
                .mode(),
            Mode::Normal
        );
    }

    #[test]
    fn the_disk_of_another_phone_is_refused() {
        let disk = || StagedPhone::new(vec![Stage::silent(Presence::new(0x05C6, 0x9006))]);
        let refused = |session: &mut Session<SimBus>| match session.refuse_other_phone_disk() {
            Ok(()) => false,
            Err(Error::OtherPhoneDisk) => true,
            Err(error) => panic!("{error}"),
        };
        let bus = SimBus::new();
        let mut nobody = Session::new(bus.clone());
        assert!(!refused(&mut nobody));

        // The phone of the session is in another mode, or is the disk.
        bus.plug("1", StagedPhone::new(vec![normal()]));
        bus.plug("2", disk());
        let mut first = Session::new(bus.clone());
        first.follow("1");
        first.connect(Duration::ZERO).unwrap();
        let mut second = Session::new(bus.clone());
        second.follow("2");
        second.connect(Duration::ZERO).unwrap();
        assert!(refused(&mut first));
        assert!(!refused(&mut second));
        assert!(!refused(&mut nobody));

        bus.plug("1", disk());
        first.connect(Duration::ZERO).unwrap();
        for session in [&mut first, &mut second, &mut nobody] {
            assert!(refused(session));
        }

        // The wrong one of the two was unplugged.
        bus.unplug("1");
        assert!(refused(&mut first));
        assert!(!refused(&mut second));
    }

    #[test]
    fn two_phones_need_a_choice_and_the_choice_is_kept() {
        let bus = SimBus::new();
        bus.plug("left", StagedPhone::new(vec![uefi(1)]));
        bus.plug("right", StagedPhone::new(vec![uefi(2), normal()]));
        let mut session = Session::new(bus.clone());
        let Err(Error::SeveralPhones(names)) = session.connect(Duration::from_secs(10)) else {
            panic!("two phones were not noticed");
        };
        assert_eq!(names.len(), 2);
        assert_eq!(bus.now(), Duration::ZERO);

        session.follow("right");
        assert_eq!(session.candidates().unwrap().len(), 1);
        let Phone::Flash(mut app) = session.connect(Duration::ZERO).unwrap().phone else {
            panic!("not the flash application");
        };
        app.send(b"restart").unwrap();
        drop(app);
        // The other phone is in a boot loader mode the whole time and is not
        // taken for the one that restarts.
        let back = session
            .reconnect(LEAVE_TIMEOUT, BOOT_LOADER_TIMEOUT)
            .unwrap();
        assert_eq!(back.phone.mode(), Mode::Normal);
    }

    #[test]
    fn the_socket_of_the_first_phone_found_is_kept() {
        let bus = SimBus::new();
        bus.plug("1", StagedPhone::new(vec![uefi(2), normal()]));
        let mut session = Session::new(bus.clone());
        let Phone::Flash(mut app) = session.connect(Duration::ZERO).unwrap().phone else {
            panic!("not the flash application");
        };
        app.send(b"restart").unwrap();
        drop(app);
        // A second phone is plugged in while the first is away.
        bus.plug("2", StagedPhone::new(vec![uefi(1)]));
        let back = session
            .reconnect(LEAVE_TIMEOUT, BOOT_LOADER_TIMEOUT)
            .unwrap();
        assert_eq!(back.phone.mode(), Mode::Normal);
    }

    #[test]
    fn emergency_mode_without_a_name_is_told_by_what_came_before() {
        let download = || Presence::new(0x05C6, 0x9008).named("QHSUSB__BULK");
        let nameless = || Presence::new(0x05C6, 0x9008);
        let bus = SimBus::new();
        bus.plug(
            "1",
            StagedPhone::new(vec![
                Stage::new(download(), |_| {
                    Reaction::silence().and_go(Duration::from_secs(2), 1)
                }),
                Stage::silent(nameless()),
            ]),
        );
        let mut session = Session::new(bus.clone());
        let Phone::QualcommDownload(serial) = session.connect(Duration::ZERO).unwrap().phone else {
            panic!("not the boot ROM");
        };
        let mut link = serial.into_inner();
        assert_eq!(link.time_limits().0, crate::phone::DEFAULT_TRANSFER_TIMEOUT);
        wpi_transport::Transport::write(&mut link, b"a programmer").unwrap();
        drop(link);
        let back = session
            .reconnect(LEAVE_TIMEOUT, BOOT_LOADER_TIMEOUT)
            .unwrap();
        assert_eq!(back.phone.mode(), Mode::QualcommFlash);

        // Seen for the first time, a device without a name is the boot ROM.
        let bus = SimBus::new();
        bus.plug("1", StagedPhone::new(vec![Stage::silent(nameless())]));
        let mut session = Session::new(bus);
        assert_eq!(
            session.connect(Duration::ZERO).unwrap().phone.mode(),
            Mode::QualcommDownload
        );

        // A name that says nothing is refused.
        let bus = SimBus::new();
        bus.plug(
            "1",
            StagedPhone::new(vec![Stage::silent(nameless().named("Something else"))]),
        );
        let mut session = Session::new(bus);
        assert!(matches!(
            session.connect(Duration::ZERO),
            Err(Error::UnknownEmergencyName(name)) if name == "Something else"
        ));
    }

    #[test]
    fn the_other_modes_are_opened_with_their_protocols() {
        for (vendor, product, mode) in [
            (0x0421, 0x0661, Mode::Normal),
            (0x045E, 0x0A00, Mode::Normal),
            (0x0421, 0x0660, Mode::Label),
            (0x045E, 0x0658, Mode::Ufp),
            (0x045E, 0x062A, Mode::SimpleIo),
            (0x05C6, 0x9006, Mode::MassStorage),
        ] {
            let bus = SimBus::new();
            bus.plug(
                "1",
                StagedPhone::new(vec![Stage::silent(Presence::new(vendor, product))]),
            );
            let mut session = Session::new(bus.clone());
            let found = session.connect(Duration::ZERO).unwrap();
            assert_eq!(found.phone.mode(), mode);
            // Mass storage has nothing to open.
            assert_eq!(
                bus.connections_opened(),
                usize::from(mode != Mode::MassStorage)
            );
        }
    }

    #[test]
    fn no_phone_ends_in_an_error_after_the_time_given() {
        let bus = SimBus::new();
        let mut session = Session::new(bus.clone());
        assert!(matches!(
            session.connect(Duration::from_secs(7)),
            Err(Error::NoPhone { waited }) if waited == Duration::from_secs(7)
        ));
        assert_eq!(bus.now(), Duration::from_secs(7));
        assert!(session.wait_until_gone(Duration::from_secs(1)).is_ok());
    }
}
