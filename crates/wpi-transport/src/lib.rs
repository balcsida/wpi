//! The connection to a phone, as the protocol crates see it.
//!
//! Every protocol of a Lumia (the boot manager and flash application, the
//! Qualcomm emergency download modes, the interface of the running phone) is a
//! conversation over one pipe towards the phone and one pipe back. The
//! protocol crates are written against the [`Transport`] trait and know
//! nothing of USB; `wpi-usb` implements it for real devices, and [`testing`]
//! has implementations for tests.

use std::io;
use std::time::Duration;

pub mod testing;

/// Why a transfer failed.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    /// Nothing arrived, or nothing was accepted, in the time allowed.
    #[error("the phone did not answer in time")]
    Timeout,
    /// The device went away. A reboot of the phone looks like this.
    #[error("the phone is no longer connected")]
    Disconnected,
    /// The device refused the transfer.
    #[error("the phone refused the transfer")]
    Stall,
    /// The connection has no such operation.
    #[error("this kind of connection cannot do {0}")]
    Unsupported(&'static str),
    /// Any other failure of the operating system.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Result of a transfer.
pub type Result<T> = std::result::Result<T, TransportError>;

/// One pipe to the phone and one pipe back.
///
/// A [`write`](Self::write) is one transfer and a [`read`](Self::read) returns
/// what one transfer of the phone delivered; the protocols rely on those
/// boundaries.
pub trait Transport {
    /// Sends `data` as one transfer.
    fn write(&mut self, data: &[u8]) -> Result<()>;

    /// Receives one transfer into `buffer` and returns its length.
    ///
    /// A transfer that is longer than the buffer is cut at the buffer size;
    /// the rest comes with the next read.
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize>;

    /// Sets how long a read and a write may take. `None` leaves that
    /// direction as it is. A limit of zero means no limit, as it does for the
    /// WinUSB pipes of the original tool; so does never setting one.
    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()>;

    /// Throws away what the phone has sent and nobody has read.
    fn flush_input(&mut self) -> Result<()> {
        Ok(())
    }

    /// Cancels what is pending on both pipes and clears an error state.
    fn reset_pipes(&mut self) -> Result<()> {
        Ok(())
    }

    /// Makes a control transfer towards the device.
    fn control_out(
        &mut self,
        _request_type: u8,
        _request: u8,
        _value: u16,
        _index: u16,
        _data: &[u8],
    ) -> Result<()> {
        Err(TransportError::Unsupported("control transfers"))
    }

    /// Sets the same limit for reads and writes.
    fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.set_timeouts(Some(timeout), Some(timeout))
    }

    /// Receives one transfer of at most `max` bytes.
    fn read_vec(&mut self, max: usize) -> Result<Vec<u8>> {
        let mut buffer = vec![0; max];
        let length = self.read(&mut buffer)?;
        buffer.truncate(length);
        Ok(buffer)
    }
}

impl<T: Transport + ?Sized> Transport for &mut T {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        (**self).write(data)
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        (**self).read(buffer)
    }

    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()> {
        (**self).set_timeouts(read, write)
    }

    fn flush_input(&mut self) -> Result<()> {
        (**self).flush_input()
    }

    fn reset_pipes(&mut self) -> Result<()> {
        (**self).reset_pipes()
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<()> {
        (**self).control_out(request_type, request, value, index, data)
    }
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        (**self).write(data)
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        (**self).read(buffer)
    }

    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()> {
        (**self).set_timeouts(read, write)
    }

    fn flush_input(&mut self) -> Result<()> {
        (**self).flush_input()
    }

    fn reset_pipes(&mut self) -> Result<()> {
        (**self).reset_pipes()
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<()> {
        (**self).control_out(request_type, request, value, index, data)
    }
}
