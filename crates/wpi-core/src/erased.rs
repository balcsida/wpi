//! A bus and connections whose types are not known at compile time.
//!
//! The operations of this crate are generic over the [`Bus`]. A step that a
//! caller hands in behind a pointer, like
//! [`CustomFlash`](crate::switch::CustomFlash), cannot be generic. It gets
//! the bus as a [`DynBus`] instead, which is a [`Bus`] again, so everything
//! in this crate works on it as it does on the bus it wraps.

use std::time::Duration;

use wpi_transport::Transport;

use crate::bus::{Bus, BusDevice, BusError};

/// A connection of a type that is not known at compile time.
pub type DynLink<'a> = Box<dyn Transport + 'a>;

/// A [`Bus`] that hands out its connections behind a pointer. Every bus is
/// one; the trait only exists so that [`DynBus`] can hold any of them.
trait AnyBus<'a> {
    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError>;
    fn open(&mut self, device: &BusDevice) -> Result<DynLink<'a>, BusError>;
    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError>;
    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError>;
    fn pause(&mut self, duration: Duration);
    fn elapsed(&mut self) -> Duration;
    fn last_link_description(&self) -> Option<String>;
}

impl<'a, B> AnyBus<'a> for B
where
    B: Bus,
    B::Link: 'a,
{
    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError> {
        Bus::devices(self)
    }

    fn open(&mut self, device: &BusDevice) -> Result<DynLink<'a>, BusError> {
        Ok(Box::new(Bus::open(self, device)?))
    }

    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError> {
        Bus::release_disk(self, device)
    }

    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError> {
        Bus::eject(self, device)
    }

    fn pause(&mut self, duration: Duration) {
        Bus::pause(self, duration);
    }

    fn elapsed(&mut self) -> Duration {
        Bus::elapsed(self)
    }

    fn last_link_description(&self) -> Option<String> {
        Bus::last_link_description(self)
    }
}

/// A borrowed bus of a type that is not known at compile time.
pub struct DynBus<'a> {
    bus: &'a mut (dyn AnyBus<'a> + 'a),
}

impl<'a> DynBus<'a> {
    /// The same bus as `bus`, without its type.
    pub fn new<B>(bus: &'a mut B) -> Self
    where
        B: Bus,
        B::Link: 'a,
    {
        DynBus { bus }
    }
}

impl<'a> Bus for DynBus<'a> {
    type Link = DynLink<'a>;

    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError> {
        self.bus.devices()
    }

    fn open(&mut self, device: &BusDevice) -> Result<Self::Link, BusError> {
        self.bus.open(device)
    }

    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError> {
        self.bus.release_disk(device)
    }

    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError> {
        self.bus.eject(device)
    }

    fn pause(&mut self, duration: Duration) {
        self.bus.pause(duration);
    }

    fn elapsed(&mut self) -> Duration {
        self.bus.elapsed()
    }

    fn last_link_description(&self) -> Option<String> {
        self.bus.last_link_description()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::Mode;
    use crate::session::Session;
    use crate::sim::{Presence, Reaction, SimBus, Stage, StagedPhone};

    #[test]
    fn a_session_works_on_a_bus_without_its_type() {
        let mut bus = SimBus::new();
        let phone =
            StagedPhone::new(vec![Stage::new(
                Presence::new(0x0421, 0x066E),
                |request| match request {
                    b"NOKV" => Reaction::answer(*b"NOKV\0\x01"),
                    _ => Reaction::answer(*b"NOKU"),
                },
            )]);
        let journal = phone.journal();
        bus.plug("1", phone);

        let clock = bus.clone();
        let mut session = Session::new(DynBus::new(&mut bus));
        let found = session.connect(Duration::from_secs(1)).unwrap();
        assert_eq!(found.phone.mode(), Mode::BootManager);
        assert_eq!(*journal.lock().unwrap(), vec![(0, b"NOKV".to_vec())]);

        drop(found);
        assert!(session.wait_until_gone(Duration::from_secs(2)).is_err());
        assert_eq!(clock.now(), Duration::from_secs(2));
    }
}
