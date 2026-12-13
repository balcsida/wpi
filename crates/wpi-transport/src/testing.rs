//! Stand-ins for a phone, for tests of the protocol crates.

use std::collections::VecDeque;
use std::time::Duration;

use crate::{Result, Transport, TransportError};

/// What a [`ScriptedTransport`] saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A transfer towards the phone.
    Write(Vec<u8>),
    /// A read with a buffer of this size, and what it returned.
    Read {
        /// Size of the buffer of the caller.
        max: usize,
        /// The bytes handed out.
        data: Vec<u8>,
    },
    /// A read that found nothing.
    Timeout {
        /// Size of the buffer of the caller.
        max: usize,
    },
    /// A change of the time limits.
    SetTimeouts(Option<Duration>, Option<Duration>),
    /// Pending input was thrown away.
    FlushInput,
    /// Both pipes were reset.
    ResetPipes,
    /// A control transfer towards the phone.
    ControlOut {
        /// `bmRequestType`.
        request_type: u8,
        /// `bRequest`.
        request: u8,
        /// `wValue`.
        value: u16,
        /// `wIndex`.
        index: u16,
        /// The data stage.
        data: Vec<u8>,
    },
}

/// A phone that answers reads from a fixed list, whatever is written to it,
/// and keeps a record of everything.
///
/// A read when the list is empty fails with [`TransportError::Timeout`]. An
/// answer that is longer than the buffer of the caller is cut and the rest is
/// handed out by the next read, like a real pipe does.
#[derive(Debug, Default)]
pub struct ScriptedTransport {
    answers: VecDeque<Option<Vec<u8>>>,
    events: Vec<Event>,
    fail_writes_after: Option<usize>,
    writes: usize,
}

impl ScriptedTransport {
    /// A phone with these answers.
    pub fn new<I, A>(answers: I) -> Self
    where
        I: IntoIterator<Item = A>,
        A: Into<Vec<u8>>,
    {
        Self {
            answers: answers
                .into_iter()
                .map(|answer| Some(answer.into()))
                .collect(),
            ..Self::default()
        }
    }

    /// Adds an answer at the end of the list.
    pub fn answer(&mut self, data: impl Into<Vec<u8>>) -> &mut Self {
        self.answers.push_back(Some(data.into()));
        self
    }

    /// Adds one read that times out at the end of the list.
    pub fn silence(&mut self) -> &mut Self {
        self.answers.push_back(None);
        self
    }

    /// Makes every write after the first `count` writes fail with
    /// [`TransportError::Disconnected`].
    pub fn disconnect_after_writes(&mut self, count: usize) -> &mut Self {
        self.fail_writes_after = Some(count);
        self
    }

    /// Everything that happened, in order.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// The transfers towards the phone, in order.
    pub fn written(&self) -> Vec<&[u8]> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Write(data) => Some(data.as_slice()),
                _ => None,
            })
            .collect()
    }

    /// Number of answers that were not read.
    pub fn unread(&self) -> usize {
        self.answers.len()
    }
}

impl Transport for ScriptedTransport {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        if self
            .fail_writes_after
            .is_some_and(|count| self.writes >= count)
        {
            return Err(TransportError::Disconnected);
        }
        self.writes += 1;
        self.events.push(Event::Write(data.to_vec()));
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let max = buffer.len();
        let Some(Some(mut data)) = self.answers.pop_front() else {
            self.events.push(Event::Timeout { max });
            return Err(TransportError::Timeout);
        };
        if data.len() > max {
            let rest = data.split_off(max);
            self.answers.push_front(Some(rest));
        }
        buffer[..data.len()].copy_from_slice(&data);
        let length = data.len();
        self.events.push(Event::Read { max, data });
        Ok(length)
    }

    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()> {
        self.events.push(Event::SetTimeouts(read, write));
        Ok(())
    }

    fn flush_input(&mut self) -> Result<()> {
        self.events.push(Event::FlushInput);
        Ok(())
    }

    fn reset_pipes(&mut self) -> Result<()> {
        self.events.push(Event::ResetPipes);
        Ok(())
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<()> {
        self.events.push(Event::ControlOut {
            request_type,
            request,
            value,
            index,
            data: data.to_vec(),
        });
        Ok(())
    }
}

/// A phone whose answers are computed: every write is handed to a closure,
/// and what the closure returns is queued for the following reads.
pub struct RespondingTransport<F> {
    respond: F,
    pending: VecDeque<Vec<u8>>,
    written: Vec<Vec<u8>>,
}

impl<F> RespondingTransport<F>
where
    F: FnMut(&[u8]) -> Vec<Vec<u8>>,
{
    /// A phone that answers each write with the transfers `respond` returns.
    pub fn new(respond: F) -> Self {
        Self {
            respond,
            pending: VecDeque::new(),
            written: Vec::new(),
        }
    }

    /// The transfers towards the phone, in order.
    pub fn written(&self) -> &[Vec<u8>] {
        &self.written
    }
}

impl<F> Transport for RespondingTransport<F>
where
    F: FnMut(&[u8]) -> Vec<Vec<u8>>,
{
    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.written.push(data.to_vec());
        self.pending.extend((self.respond)(data));
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let Some(mut data) = self.pending.pop_front() else {
            return Err(TransportError::Timeout);
        };
        if data.len() > buffer.len() {
            let rest = data.split_off(buffer.len());
            self.pending.push_front(rest);
        }
        buffer[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }

    fn set_timeouts(&mut self, _read: Option<Duration>, _write: Option<Duration>) -> Result<()> {
        Ok(())
    }

    fn flush_input(&mut self) -> Result<()> {
        self.pending.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_answers_come_in_order_and_long_ones_are_cut() {
        let mut phone = ScriptedTransport::new([vec![1, 2, 3, 4, 5], vec![9]]);
        phone.write(b"NOKV").unwrap();
        assert_eq!(phone.read_vec(4).unwrap(), [1, 2, 3, 4]);
        assert_eq!(phone.read_vec(4).unwrap(), [5]);
        assert_eq!(phone.read_vec(4).unwrap(), [9]);
        assert!(matches!(phone.read_vec(4), Err(TransportError::Timeout)));
        assert_eq!(phone.written(), [b"NOKV"]);
        assert_eq!(phone.unread(), 0);
        assert_eq!(phone.events().len(), 5);
    }

    #[test]
    fn scripted_silence_and_disconnect() {
        let mut phone = ScriptedTransport::default();
        phone.silence().answer([7]).disconnect_after_writes(1);
        assert!(matches!(phone.read_vec(8), Err(TransportError::Timeout)));
        assert_eq!(phone.read_vec(8).unwrap(), [7]);
        phone.write(&[1]).unwrap();
        assert!(matches!(
            phone.write(&[2]),
            Err(TransportError::Disconnected)
        ));
        assert_eq!(phone.written(), [&[1]]);
    }

    #[test]
    fn responding_phone_echoes() {
        let mut phone = RespondingTransport::new(|data: &[u8]| vec![data.to_vec(), vec![0]]);
        let through_reference: &mut dyn Transport = &mut phone;
        through_reference.write(&[4, 2]).unwrap();
        assert_eq!(through_reference.read_vec(16).unwrap(), [4, 2]);
        assert_eq!(through_reference.read_vec(16).unwrap(), [0]);
        assert!(matches!(
            through_reference.control_out(0x21, 0x22, 1, 0, &[]),
            Err(TransportError::Unsupported(_))
        ));
        through_reference
            .set_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(phone.written(), [vec![4, 2]]);
    }
}
