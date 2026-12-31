//! A bus with phones that exist only in memory, and a clock that does not
//! wait.
//!
//! The operations of this crate are tested on it: a simulated phone answers,
//! leaves the bus, comes back in another mode or stays silent, and the test
//! sees what the operation does about it and how much time it allowed. A
//! program can use it as well to show its screens without a phone.
//!
//! The bus behaves like the unkindest real one: a phone that reconnects gets
//! the same connection name again, so an operation that does not wait until
//! the phone is gone will take the old device for the new one here too. The
//! other kind, where the old name leads nowhere after that, is
//! [`SimBus::rename_on_reconnect`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use wpi_transport::{Result as TransferResult, Transport, TransportError};

use crate::bus::{Bus, BusDevice, BusError};

/// How a simulated phone shows on the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    /// USB vendor ID.
    pub vendor_id: u16,
    /// USB product ID.
    pub product_id: u16,
    /// The name the device reports.
    pub product: Option<String>,
    /// The serial number the device reports.
    pub serial_number: Option<String>,
}

impl Presence {
    /// A device with these IDs that reports no name and no serial number.
    pub fn new(vendor_id: u16, product_id: u16) -> Self {
        Presence {
            vendor_id,
            product_id,
            product: None,
            serial_number: None,
        }
    }

    /// The same device with a name.
    pub fn named(mut self, product: &str) -> Self {
        self.product = Some(product.to_owned());
        self
    }
}

/// A phone that exists only in memory.
pub trait SimPhone: Send {
    /// How the phone shows on the bus right now. `None` while it is off the
    /// bus: switched off, or on its way from one mode to another.
    fn presence(&self) -> Option<Presence>;

    /// The computer sent a transfer.
    fn write(&mut self, data: &[u8]) -> TransferResult<()>;

    /// The computer asks for a transfer of at most `max` bytes. A phone that
    /// has nothing to say returns [`TransportError::Timeout`]; the bus then
    /// lets the time limit of the read pass.
    fn read(&mut self, max: usize) -> TransferResult<Vec<u8>>;

    /// The computer sent a control request.
    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> TransferResult<()> {
        let _ = (request_type, request, value, index, data);
        Ok(())
    }

    /// The computer asked the phone in mass storage mode to restart (see
    /// [`Bus::eject`]). `Ok` when the phone gives no answer; the default is a
    /// phone without the patch, which answers and stays.
    fn eject(&mut self) -> Result<(), wpi_usb::Error> {
        Err(wpi_usb::Error::EjectIgnored)
    }

    /// Time passed.
    fn advance(&mut self, by: Duration) {
        let _ = by;
    }
}

/// What a read without a time limit does when the phone stays silent. On a
/// real bus the program would hang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndlessWait {
    /// Panic, so that a test fails at the place that would hang.
    Panic,
    /// Let a week pass on the clock and report a timeout.
    GiveUp,
}

/// The time that passes on the clock for a wait without a limit when
/// [`EndlessWait::GiveUp`] is chosen.
pub const ENDLESS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

struct Slot {
    socket: String,
    phone: Box<dyn SimPhone>,
    shown: Option<Presence>,
    generation: u64,
}

impl Slot {
    /// Notes whether the phone has left, arrived or changed since the last look.
    fn refresh(&mut self) {
        let now = self.phone.presence();
        if now != self.shown {
            if now.is_some() {
                self.generation += 1;
            }
            self.shown = now;
        }
    }
}

struct Inner {
    clock: Duration,
    slots: Vec<Slot>,
    endless_wait: EndlessWait,
    opened: usize,
    windows_refused: Option<String>,
    disk_held: Option<String>,
    released: usize,
    renames: bool,
}

impl Inner {
    /// The name of the connection that the phone in a slot has now.
    fn connection(&self, index: usize) -> String {
        if self.renames {
            format!("sim{index}.{}", self.slots[index].generation)
        } else {
            format!("sim{index}")
        }
    }

    fn pass(&mut self, by: Duration) {
        self.clock += by;
        for slot in &mut self.slots {
            slot.phone.advance(by);
            slot.refresh();
        }
    }

    fn slot(&mut self, socket: &str) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.socket == socket)
    }

    /// The slot of `device`, when it is still plugged in there.
    fn present(&mut self, device: &BusDevice) -> Result<&mut Slot, BusError> {
        let gone = || BusError::Gone(device.describe());
        let index = self
            .slots
            .iter()
            .position(|slot| slot.socket == device.socket)
            .ok_or_else(gone)?;
        self.slots[index].refresh();
        let same_name = self.connection(index) == device.connection;
        let slot = &mut self.slots[index];
        let present = slot.shown.as_ref().is_some_and(|presence| {
            presence.vendor_id == device.vendor_id && presence.product_id == device.product_id
        });
        if present && same_name {
            Ok(slot)
        } else {
            Err(gone())
        }
    }
}

/// A bus with simulated phones. Clones share the same bus, so a test can keep
/// one to plug phones in and to read the clock while an operation uses
/// another.
#[derive(Clone)]
pub struct SimBus {
    inner: Arc<Mutex<Inner>>,
}

impl SimBus {
    /// An empty bus at time zero.
    pub fn new() -> Self {
        SimBus {
            inner: Arc::new(Mutex::new(Inner {
                clock: Duration::ZERO,
                slots: Vec::new(),
                endless_wait: EndlessWait::Panic,
                opened: 0,
                windows_refused: None,
                disk_held: None,
                released: 0,
                renames: false,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic inside a simulated phone is the failure of a test; what
        // the bus holds is still good enough to report it.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Plugs a phone into a socket. A phone that was in that socket is
    /// replaced.
    pub fn plug(&self, socket: &str, phone: impl SimPhone + 'static) {
        let mut inner = self.lock();
        let generation = inner.slot(socket).map_or(0, |slot| slot.generation);
        inner.slots.retain(|slot| slot.socket != socket);
        let mut slot = Slot {
            socket: socket.to_owned(),
            phone: Box::new(phone),
            shown: None,
            generation,
        };
        slot.refresh();
        inner.slots.push(slot);
    }

    /// Pulls the phone out of a socket.
    pub fn unplug(&self, socket: &str) {
        self.lock().slots.retain(|slot| slot.socket != socket);
    }

    /// Chooses what a read without a time limit does when the phone stays
    /// silent. The default is [`EndlessWait::Panic`].
    pub fn on_endless_wait(&self, behaviour: EndlessWait) {
        self.lock().endless_wait = behaviour;
    }

    /// From now on a phone that runs Windows cannot be opened: the opening
    /// ends with these words, as it does on a system that has not loaded
    /// the drivers of the phone in that mode. `None` opens it again.
    pub fn refuse_to_open_in_windows(&self, why: Option<&str>) {
        self.lock().windows_refused = why.map(str::to_owned);
    }

    /// From now on [`Bus::release_disk`] ends with these words, as when a
    /// program has a file on the disk open.
    pub fn refuse_to_release_disks(&self, why: &str) {
        self.lock().disk_held = Some(why.to_owned());
    }

    /// How often [`Bus::release_disk`] took a disk away so far.
    pub fn disks_released(&self) -> usize {
        self.lock().released
    }

    /// From now on a phone that reconnects gets a new connection name, and
    /// nothing reaches it under the old one.
    pub fn rename_on_reconnect(&self) {
        self.lock().renames = true;
    }

    /// The time on the clock of the bus.
    pub fn now(&self) -> Duration {
        self.lock().clock
    }

    /// How many connections were opened so far.
    pub fn connections_opened(&self) -> usize {
        self.lock().opened
    }
}

impl Default for SimBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus for SimBus {
    type Link = SimLink;

    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError> {
        let mut inner = self.lock();
        let mut devices = Vec::new();
        for index in 0..inner.slots.len() {
            inner.slots[index].refresh();
            let slot = &inner.slots[index];
            let Some(presence) = &slot.shown else {
                continue;
            };
            // Like the real bus, this one lists only what is in a known mode.
            let Some(profile) = wpi_usb::mode::profile(presence.vendor_id, presence.product_id)
            else {
                continue;
            };
            devices.push(BusDevice {
                vendor_id: presence.vendor_id,
                product_id: presence.product_id,
                mode: profile.mode,
                product: presence.product.clone(),
                serial_number: presence.serial_number.clone(),
                socket: slot.socket.clone(),
                connection: inner.connection(index),
            });
        }
        Ok(devices)
    }

    fn open(&mut self, device: &BusDevice) -> Result<Self::Link, BusError> {
        let mut inner = self.lock();
        let generation = inner.present(device)?.generation;
        if let Some(why) = &inner.windows_refused
            && device.mode == wpi_usb::PhoneMode::Normal
        {
            return Err(BusError::Other(why.clone()));
        }
        inner.opened += 1;
        Ok(SimLink {
            inner: Arc::clone(&self.inner),
            socket: device.socket.clone(),
            generation,
            read_limit: Duration::ZERO,
            write_limit: Duration::ZERO,
        })
    }

    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError> {
        let mut inner = self.lock();
        inner.present(device)?;
        if let Some(why) = &inner.disk_held {
            return Err(BusError::Other(why.clone()));
        }
        inner.released += 1;
        Ok(())
    }

    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError> {
        let mut inner = self.lock();
        let slot = inner.present(device)?;
        let result = slot.phone.eject();
        slot.refresh();
        Ok(result?)
    }

    fn pause(&mut self, duration: Duration) {
        self.lock().pass(duration);
    }

    fn elapsed(&mut self) -> Duration {
        self.lock().clock
    }
}

/// An open connection to a simulated phone. It stops working when the phone
/// leaves the bus, as a real one does.
pub struct SimLink {
    inner: Arc<Mutex<Inner>>,
    socket: String,
    generation: u64,
    read_limit: Duration,
    write_limit: Duration,
}

impl SimLink {
    /// The time limits that are set for reads and for writes. Zero means
    /// that none is set.
    pub fn time_limits(&self) -> (Duration, Duration) {
        (self.read_limit, self.write_limit)
    }

    /// Runs `action` on the phone if it is still the one that was opened.
    fn with_phone<T>(
        &mut self,
        action: impl FnOnce(&mut dyn SimPhone) -> TransferResult<T>,
    ) -> (TransferResult<T>, MutexGuard<'_, Inner>) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let generation = self.generation;
        let result = match inner.slot(&self.socket) {
            None => Err(TransportError::Disconnected),
            Some(slot) => {
                slot.refresh();
                if slot.shown.is_none() || slot.generation != generation {
                    Err(TransportError::Disconnected)
                } else {
                    let result = action(slot.phone.as_mut());
                    slot.refresh();
                    result
                }
            }
        };
        (result, inner)
    }
}

impl Transport for SimLink {
    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        self.with_phone(|phone| phone.write(data)).0
    }

    fn read(&mut self, buffer: &mut [u8]) -> TransferResult<usize> {
        let limit = self.read_limit;
        let max = buffer.len();
        let (result, mut inner) = self.with_phone(|phone| phone.read(max));
        match result {
            Ok(data) => {
                assert!(
                    data.len() <= max,
                    "a simulated phone answered {} bytes to a read of {max}",
                    data.len()
                );
                buffer[..data.len()].copy_from_slice(&data);
                Ok(data.len())
            }
            Err(TransportError::Timeout) => {
                if limit.is_zero() {
                    match inner.endless_wait {
                        EndlessWait::Panic => panic!(
                            "a read without a time limit met a silent phone: on a real bus the program would hang here"
                        ),
                        EndlessWait::GiveUp => inner.pass(ENDLESS),
                    }
                } else {
                    inner.pass(limit);
                }
                Err(TransportError::Timeout)
            }
            Err(other) => Err(other),
        }
    }

    fn set_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> TransferResult<()> {
        if let Some(read) = read {
            self.read_limit = read;
        }
        if let Some(write) = write {
            self.write_limit = write;
        }
        Ok(())
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> TransferResult<()> {
        self.with_phone(|phone| phone.control_out(request_type, request, value, index, data))
            .0
    }
}

/// What a [`StagedPhone`] does about a transfer from the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    /// The transfers the phone has to say, in order.
    pub answers: Vec<Vec<u8>>,
    /// What the phone does after that.
    pub then: Then,
}

/// What a [`StagedPhone`] does after it reacted to a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// It stays as it is.
    Stay,
    /// It leaves the bus at once, without saying what it had to say, and
    /// comes back after `away` as stage number `to`.
    Go {
        /// How long the phone is off the bus.
        away: Duration,
        /// The stage it comes back as, counted from zero.
        to: usize,
    },
    /// It becomes stage number `to` without leaving the bus: the same USB
    /// device with another program behind it. What it had to say is still
    /// said.
    Become {
        /// The stage it becomes, counted from zero.
        to: usize,
    },
    /// It switches itself off and does not come back.
    Off,
}

impl Reaction {
    /// The phone says nothing and stays.
    pub fn silence() -> Self {
        Reaction {
            answers: Vec::new(),
            then: Then::Stay,
        }
    }

    /// The phone answers with one transfer and stays.
    pub fn answer(data: impl Into<Vec<u8>>) -> Self {
        Reaction {
            answers: vec![data.into()],
            then: Then::Stay,
        }
    }

    /// The phone answers with these transfers and stays.
    pub fn answers(data: Vec<Vec<u8>>) -> Self {
        Reaction {
            answers: data,
            then: Then::Stay,
        }
    }

    /// The same reaction, after which the phone leaves the bus and comes
    /// back after `away` as stage `to`.
    pub fn and_go(mut self, away: Duration, to: usize) -> Self {
        self.then = Then::Go { away, to };
        self
    }

    /// The same reaction, after which the phone is stage `to` without having
    /// left the bus.
    pub fn and_become(mut self, to: usize) -> Self {
        self.then = Then::Become { to };
        self
    }

    /// The same reaction, after which the phone is off.
    pub fn and_switch_off(mut self) -> Self {
        self.then = Then::Off;
        self
    }
}

/// How a stage reacts to a transfer from the computer.
type Respond = Box<dyn FnMut(&[u8]) -> Reaction + Send>;

/// One of the shapes a [`StagedPhone`] takes: how it shows on the bus and
/// what it answers.
pub struct Stage {
    presence: Presence,
    respond: Respond,
    moves_on: Option<(Duration, usize)>,
}

impl Stage {
    /// A stage that shows as `presence` and reacts to each transfer from the
    /// computer as `respond` says.
    pub fn new(
        presence: Presence,
        respond: impl FnMut(&[u8]) -> Reaction + Send + 'static,
    ) -> Self {
        Stage {
            presence,
            respond: Box::new(respond),
            moves_on: None,
        }
    }

    /// A stage that never answers.
    pub fn silent(presence: Presence) -> Self {
        Stage::new(presence, |_| Reaction::silence())
    }

    /// The same stage, which the phone leaves by itself when the computer
    /// sent nothing for `after`: it then becomes stage `to`. This is a boot
    /// loader that goes on booting.
    pub fn moving_on(mut self, after: Duration, to: usize) -> Self {
        self.moves_on = Some((after, to));
        self
    }
}

enum State {
    In {
        stage: usize,
        quiet_for: Duration,
        heard: bool,
    },
    Away {
        left: Duration,
        to: usize,
    },
    Off,
}

/// What the computer sent to a [`StagedPhone`]: the stage it was in, and the
/// transfer.
pub type Journal = Arc<Mutex<Vec<(usize, Vec<u8>)>>>;

/// A simulated phone made of stages: in each it shows as one USB device and
/// reacts to transfers through a function, and a reaction can send it to
/// another stage.
pub struct StagedPhone {
    stages: Vec<Stage>,
    state: State,
    to_say: VecDeque<Vec<u8>>,
    journal: Journal,
}

impl StagedPhone {
    /// A phone that starts in the first of `stages`.
    ///
    /// # Panics
    ///
    /// Panics when `stages` is empty.
    pub fn new(stages: Vec<Stage>) -> Self {
        assert!(!stages.is_empty(), "a staged phone needs a stage");
        StagedPhone {
            stages,
            state: State::In {
                stage: 0,
                quiet_for: Duration::ZERO,
                heard: false,
            },
            to_say: VecDeque::new(),
            journal: Journal::default(),
        }
    }

    /// Everything the computer sends, as a handle that stays readable after
    /// the phone was plugged into a bus.
    pub fn journal(&self) -> Journal {
        Arc::clone(&self.journal)
    }

    fn enter(&mut self, stage: usize) {
        assert!(
            stage < self.stages.len(),
            "a staged phone was sent to stage {stage}, which it does not have"
        );
        self.state = State::In {
            stage,
            quiet_for: Duration::ZERO,
            heard: false,
        };
    }
}

impl SimPhone for StagedPhone {
    fn presence(&self) -> Option<Presence> {
        match self.state {
            State::In { stage, .. } => Some(self.stages[stage].presence.clone()),
            State::Away { .. } | State::Off => None,
        }
    }

    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        let State::In { stage, heard, .. } = &mut self.state else {
            return Err(TransportError::Disconnected);
        };
        *heard = true;
        let stage = *stage;
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((stage, data.to_vec()));
        let reaction = (self.stages[stage].respond)(data);
        match reaction.then {
            Then::Stay => self.to_say.extend(reaction.answers),
            Then::Become { to } => {
                self.to_say.extend(reaction.answers);
                self.enter(to);
            }
            Then::Go { away, to } => {
                self.to_say.clear();
                self.state = State::Away { left: away, to };
            }
            Then::Off => {
                self.to_say.clear();
                self.state = State::Off;
            }
        }
        Ok(())
    }

    fn read(&mut self, max: usize) -> TransferResult<Vec<u8>> {
        let Some(mut transfer) = self.to_say.pop_front() else {
            return Err(TransportError::Timeout);
        };
        if transfer.len() > max {
            // The rest of a transfer that does not fit stays for the next read.
            let rest = transfer.split_off(max);
            self.to_say.push_front(rest);
        }
        Ok(transfer)
    }

    fn advance(&mut self, by: Duration) {
        match &mut self.state {
            State::Away { left, to } => {
                if by >= *left {
                    let to = *to;
                    self.enter(to);
                } else {
                    *left -= by;
                }
            }
            State::In {
                stage,
                quiet_for,
                heard,
            } => {
                let Some((after, to)) = self.stages[*stage].moves_on else {
                    return;
                };
                if *heard {
                    return;
                }
                *quiet_for += by;
                if *quiet_for >= after {
                    self.to_say.clear();
                    // The bus notices by itself when the new stage shows as
                    // another device, and closes the connections to the old one.
                    self.enter(to);
                }
            }
            State::Off => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{wait_until, wait_until_gone};

    const UEFI: (u16, u16) = (0x0421, 0x066E);
    const NORMAL: (u16, u16) = (0x0421, 0x0661);

    fn echo_then_restart() -> StagedPhone {
        StagedPhone::new(vec![
            Stage::new(Presence::new(UEFI.0, UEFI.1), |data| match data {
                b"restart" => Reaction::silence().and_go(Duration::from_secs(8), 1),
                b"off" => Reaction::answer(*b"bye").and_switch_off(),
                other => Reaction::answer(other.to_vec()),
            }),
            Stage::silent(Presence::new(NORMAL.0, NORMAL.1)),
        ])
    }

    #[test]
    fn a_phone_answers_and_is_followed_through_a_restart() {
        let mut bus = SimBus::new();
        bus.plug("1", echo_then_restart());

        let devices = bus.devices().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].mode, wpi_usb::PhoneMode::Uefi);

        let mut link = bus.open(&devices[0]).unwrap();
        link.set_timeout(Duration::from_secs(1)).unwrap();
        link.write(b"hello").unwrap();
        assert_eq!(link.read_vec(100).unwrap(), b"hello");

        link.write(b"restart").unwrap();
        assert!(matches!(
            link.write(b"hello"),
            Err(TransportError::Disconnected)
        ));
        assert!(wait_until_gone(&mut bus, &devices[0], Duration::from_secs(1)).unwrap());

        let back = wait_until(&mut bus, Duration::from_secs(30), |devices| {
            devices.first().cloned()
        })
        .unwrap()
        .expect("the phone comes back");
        assert_eq!(back.mode, wpi_usb::PhoneMode::Normal);
        assert_eq!(back.socket, "1");
        assert_eq!(bus.now(), Duration::from_secs(8));

        // The connection that was open before the restart stays dead.
        assert!(matches!(
            link.write(b"hello"),
            Err(TransportError::Disconnected)
        ));
    }

    #[test]
    fn waiting_ends_when_the_time_is_up() {
        let mut bus = SimBus::new();
        let found = wait_until(&mut bus, Duration::from_secs(5), |devices| {
            devices.first().cloned()
        })
        .unwrap();
        assert!(found.is_none());
        assert_eq!(bus.now(), Duration::from_secs(5));
    }

    #[test]
    fn a_silent_phone_costs_the_time_limit_of_the_read() {
        let mut bus = SimBus::new();
        bus.plug(
            "1",
            StagedPhone::new(vec![Stage::silent(Presence::new(UEFI.0, UEFI.1))]),
        );
        let device = bus.devices().unwrap().remove(0);
        let mut link = bus.open(&device).unwrap();
        link.set_timeout(Duration::from_secs(3)).unwrap();
        link.write(b"anyone?").unwrap();
        assert!(matches!(link.read_vec(16), Err(TransportError::Timeout)));
        assert_eq!(bus.now(), Duration::from_secs(3));
    }

    #[test]
    #[should_panic(expected = "would hang")]
    fn a_read_without_a_time_limit_on_a_silent_phone_is_caught() {
        let mut bus = SimBus::new();
        bus.plug(
            "1",
            StagedPhone::new(vec![Stage::silent(Presence::new(UEFI.0, UEFI.1))]),
        );
        let device = bus.devices().unwrap().remove(0);
        let mut link = bus.open(&device).unwrap();
        let _ = link.read_vec(16);
    }

    #[test]
    fn an_endless_wait_can_be_given_up_instead() {
        let mut bus = SimBus::new();
        bus.on_endless_wait(EndlessWait::GiveUp);
        bus.plug(
            "1",
            StagedPhone::new(vec![Stage::silent(Presence::new(UEFI.0, UEFI.1))]),
        );
        let device = bus.devices().unwrap().remove(0);
        let mut link = bus.open(&device).unwrap();
        assert!(matches!(link.read_vec(16), Err(TransportError::Timeout)));
        assert_eq!(bus.now(), ENDLESS);
    }

    #[test]
    fn a_long_answer_is_read_in_pieces() {
        let mut bus = SimBus::new();
        bus.plug("1", echo_then_restart());
        let device = bus.devices().unwrap().remove(0);
        let mut link = bus.open(&device).unwrap();
        link.set_timeout(Duration::from_secs(1)).unwrap();
        link.write(b"0123456789").unwrap();
        assert_eq!(link.read_vec(4).unwrap(), b"0123");
        assert_eq!(link.read_vec(4).unwrap(), b"4567");
        assert_eq!(link.read_vec(4).unwrap(), b"89");
    }

    #[test]
    fn a_phone_that_switches_off_is_gone_for_good() {
        let mut bus = SimBus::new();
        let phone = echo_then_restart();
        let journal = phone.journal();
        bus.plug("1", phone);
        let device = bus.devices().unwrap().remove(0);
        let mut link = bus.open(&device).unwrap();
        link.write(b"off").unwrap();
        assert!(wait_until_gone(&mut bus, &device, Duration::ZERO).unwrap());
        let back = wait_until(&mut bus, Duration::from_secs(60), |devices| {
            devices.first().cloned()
        })
        .unwrap();
        assert!(back.is_none());
        assert_eq!(*journal.lock().unwrap(), vec![(0, b"off".to_vec())]);
    }

    #[test]
    fn a_stage_can_move_on_by_itself_and_a_command_keeps_it() {
        let stages = || {
            vec![
                Stage::new(Presence::new(UEFI.0, UEFI.1), |data| {
                    Reaction::answer(data.to_vec())
                })
                .moving_on(Duration::from_secs(5), 1),
                Stage::silent(Presence::new(NORMAL.0, NORMAL.1)),
            ]
        };

        let mut bus = SimBus::new();
        bus.plug("1", StagedPhone::new(stages()));
        bus.pause(Duration::from_secs(5));
        assert_eq!(bus.devices().unwrap()[0].mode, wpi_usb::PhoneMode::Normal);

        let mut bus = SimBus::new();
        bus.plug("1", StagedPhone::new(stages()));
        let device = bus.devices().unwrap().remove(0);
        let mut link = bus.open(&device).unwrap();
        link.write(b"stay").unwrap();
        bus.pause(Duration::from_secs(60));
        assert_eq!(bus.devices().unwrap()[0].mode, wpi_usb::PhoneMode::Uefi);
    }

    #[test]
    fn a_device_in_no_known_mode_is_not_listed_and_two_phones_are_told_apart() {
        let mut bus = SimBus::new();
        bus.plug(
            "1",
            StagedPhone::new(vec![Stage::silent(Presence::new(0x05C6, 0x6769))]),
        );
        assert!(bus.devices().unwrap().is_empty());

        bus.plug("2", echo_then_restart());
        bus.plug("3", echo_then_restart());
        let devices = bus.devices().unwrap();
        assert_eq!(devices.len(), 2);
        assert!(!devices[0].is_same_connection(&devices[1]));
        assert!(!devices[0].shares_socket_with(&devices[1]));

        bus.unplug("2");
        assert!(matches!(bus.open(&devices[0]), Err(BusError::Gone(_))));
        assert_eq!(bus.connections_opened(), 0);
    }
}
