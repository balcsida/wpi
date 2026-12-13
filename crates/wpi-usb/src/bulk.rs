//! A connection over two bulk pipes of a claimed interface.

use std::io;
use std::time::Duration;

use nusb::descriptors::TransferType;
use nusb::transfer::{
    Buffer, Bulk, ControlOut, ControlType, Direction, In, Out, Recipient, TransferError,
};
use nusb::{Endpoint, Interface, MaybeFuture};
use wpi_transport::{Result, Transport, TransportError};

use crate::Error;
use crate::mode::PipeChoice;

/// Stands for "no time limit". WinUSB, which the original tool uses, waits
/// without a limit until one is set.
const NO_LIMIT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Time limit of a control transfer.
const CONTROL_LIMIT: Duration = Duration::from_secs(5);

pub(crate) struct BulkConnection {
    interface: Interface,
    input: Endpoint<Bulk, In>,
    output: Endpoint<Bulk, Out>,
    read_limit: Duration,
    write_limit: Duration,
    /// The rest of a transfer that was longer than the buffer of the caller.
    pending: Vec<u8>,
}

/// The addresses of the bulk pipes of an interface that a mode uses.
pub(crate) fn choose_pipes(interface: &Interface, pipes: PipeChoice) -> Option<(u8, u8)> {
    let descriptor = interface.descriptor()?;
    let bulk = |direction: Direction| {
        let mut addresses = descriptor
            .endpoints()
            .filter(|endpoint| {
                endpoint.transfer_type() == TransferType::Bulk && endpoint.direction() == direction
            })
            .map(|endpoint| endpoint.address());
        match pipes {
            PipeChoice::First => addresses.next(),
            PipeChoice::Last => addresses.last(),
        }
    };
    Some((bulk(Direction::In)?, bulk(Direction::Out)?))
}

impl BulkConnection {
    pub(crate) fn open(
        interface: Interface,
        pipes: PipeChoice,
    ) -> std::result::Result<Self, Error> {
        let number = interface.interface_number();
        let (input, output) = choose_pipes(&interface, pipes).ok_or(Error::NoPipes(number))?;
        let input = interface
            .endpoint::<Bulk, In>(input)
            .map_err(|_| Error::NoPipes(number))?;
        let output = interface
            .endpoint::<Bulk, Out>(output)
            .map_err(|_| Error::NoPipes(number))?;
        Ok(Self {
            interface,
            input,
            output,
            read_limit: NO_LIMIT,
            write_limit: NO_LIMIT,
            pending: Vec::new(),
        })
    }

    /// Says which device, interface and pipes are used, and why that
    /// interface, such as `USB 0421:0661, interface 3 (identified by its
    /// interface GUID), endpoints 0x03 out / 0x84 in`.
    pub(crate) fn describe(&self, vendor_id: u16, product_id: u16, reason: &str) -> String {
        describe_pipes(
            vendor_id,
            product_id,
            self.interface.interface_number(),
            reason,
            self.output.endpoint_address(),
            self.input.endpoint_address(),
        )
    }

    fn take_pending(&mut self, buffer: &mut [u8]) -> usize {
        let length = self.pending.len().min(buffer.len());
        buffer[..length].copy_from_slice(&self.pending[..length]);
        self.pending.drain(..length);
        length
    }
}

fn describe_pipes(
    vendor_id: u16,
    product_id: u16,
    interface: u8,
    reason: &str,
    output: u8,
    input: u8,
) -> String {
    format!(
        "USB {vendor_id:04X}:{product_id:04X}, interface {interface} ({reason}), endpoints {output:#04X} out / {input:#04X} in"
    )
}

fn failure(error: TransferError) -> TransportError {
    match error {
        TransferError::Cancelled => TransportError::Timeout,
        TransferError::Disconnected => TransportError::Disconnected,
        TransferError::Stall => TransportError::Stall,
        other => TransportError::Io(io::Error::other(other)),
    }
}

/// A limit of zero means no limit, as it does for a WinUSB pipe.
fn limit(requested: Duration) -> Duration {
    if requested.is_zero() {
        NO_LIMIT
    } else {
        requested.min(NO_LIMIT)
    }
}

impl Transport for BulkConnection {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        let completion = self
            .output
            .transfer_blocking(Buffer::from(data), self.write_limit);
        completion.status.map_err(failure)?;
        if completion.actual_len != data.len() {
            return Err(TransportError::Io(io::Error::new(
                io::ErrorKind::WriteZero,
                format!(
                    "the phone took {} of {} bytes",
                    completion.actual_len,
                    data.len()
                ),
            )));
        }
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if !self.pending.is_empty() {
            return Ok(self.take_pending(buffer));
        }

        // A request has to be a whole number of packets. What the phone sends
        // beyond the buffer of the caller is kept for the next read.
        let packet = self.input.max_packet_size().max(1);
        let request = buffer.len().div_ceil(packet) * packet;
        let completion = self
            .input
            .transfer_blocking(Buffer::new(request), self.read_limit);
        let received = completion.actual_len.min(completion.buffer.len());
        match completion.status {
            Ok(()) => {}
            // A transfer that timed out may still have brought data.
            Err(TransferError::Cancelled) if received > 0 => {}
            Err(error) => return Err(failure(error)),
        }
        self.pending
            .extend_from_slice(&completion.buffer[..received]);
        Ok(self.take_pending(buffer))
    }

    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()> {
        if let Some(read) = read {
            self.read_limit = limit(read);
        }
        if let Some(write) = write {
            self.write_limit = limit(write);
        }
        Ok(())
    }

    fn flush_input(&mut self) -> Result<()> {
        self.pending.clear();
        Ok(())
    }

    fn reset_pipes(&mut self) -> Result<()> {
        self.pending.clear();
        self.input.cancel_all();
        self.output.cancel_all();
        let input = self.input.clear_halt().wait();
        let output = self.output.clear_halt().wait();
        input
            .and(output)
            .map_err(|error| TransportError::Io(io::Error::other(error)))
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<()> {
        if request_type & 0x80 != 0 {
            return Err(TransportError::Unsupported(
                "control transfers towards the host",
            ));
        }
        let control_type = match (request_type >> 5) & 0x03 {
            0 => ControlType::Standard,
            1 => ControlType::Class,
            2 => ControlType::Vendor,
            _ => {
                return Err(TransportError::Unsupported(
                    "reserved control request types",
                ));
            }
        };
        let recipient = match request_type & 0x1F {
            0 => Recipient::Device,
            1 => Recipient::Interface,
            2 => Recipient::Endpoint,
            _ => Recipient::Other,
        };
        self.interface
            .control_out(
                ControlOut {
                    control_type,
                    recipient,
                    request,
                    value,
                    index,
                    data,
                },
                CONTROL_LIMIT,
            )
            .wait()
            .map_err(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_description_names_interface_reason_and_pipes() {
        assert_eq!(
            describe_pipes(
                0x0421,
                0x0661,
                3,
                "identified by its interface GUID",
                0x03,
                0x84
            ),
            "USB 0421:0661, interface 3 (identified by its interface GUID), endpoints 0x03 out / 0x84 in"
        );
    }

    #[test]
    fn zero_means_no_limit() {
        assert_eq!(limit(Duration::ZERO), NO_LIMIT);
        assert_eq!(limit(Duration::from_secs(3)), Duration::from_secs(3));
        assert_eq!(limit(Duration::MAX), NO_LIMIT);
    }

    #[test]
    fn transfer_failures_keep_their_meaning() {
        assert!(matches!(
            failure(TransferError::Cancelled),
            TransportError::Timeout
        ));
        assert!(matches!(
            failure(TransferError::Disconnected),
            TransportError::Disconnected
        ));
        assert!(matches!(
            failure(TransferError::Stall),
            TransportError::Stall
        ));
        assert!(matches!(
            failure(TransferError::Fault),
            TransportError::Io(_)
        ));
    }
}
