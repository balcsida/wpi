//! The connection to a phone in one of the Qualcomm emergency modes, with
//! or without framing. Port of `QualcommSerial`.

use std::time::Duration;

use wpi_transport::Transport;

use crate::frame::{self, FrameError};
use crate::{BadAnswer, Error, Result};

/// Size of the buffer that an answer is read into, unless another size is
/// asked for.
pub const DEFAULT_RESPONSE_SIZE: usize = 0x2000;

/// The time limit that the original code gives a COM port when it opens one.
/// It gives a USB connection none, so [`QualcommSerial::new`] sets none
/// either. A caller with a serial connection sets this limit itself.
pub const SERIAL_PORT_TIMEOUT: Duration = Duration::from_millis(1000);

/// Number of bytes of a wrong answer that are kept for the error message.
const SHOWN_BYTES: usize = 0x10;

/// A connection to a phone in emergency download mode (9008), in the mode of
/// a flash loader (9006), or to a Firehose programmer.
///
/// By default commands are sent in frames and answers are expected in frames
/// (see [`frame`]). Sahara and Firehose do not use frames;
/// [`Sahara::new`](crate::Sahara::new) switches both off.
#[derive(Debug)]
pub struct QualcommSerial<T> {
    transport: T,
    encode_commands: bool,
    decode_responses: bool,
}

impl<T: Transport> QualcommSerial<T> {
    /// Takes over a connection. Framing is on in both directions. The time
    /// limits of the connection are left as they are.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            encode_commands: true,
            decode_responses: true,
        }
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// The connection underneath.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Whether commands are put into frames before they are sent.
    pub fn encode_commands(&self) -> bool {
        self.encode_commands
    }

    /// Switches the framing of commands on or off.
    pub fn set_encode_commands(&mut self, encode: bool) {
        self.encode_commands = encode;
    }

    /// Whether answers are expected in frames.
    pub fn decode_responses(&self) -> bool {
        self.decode_responses
    }

    /// Switches the unframing of answers on or off.
    pub fn set_decode_responses(&mut self, decode: bool) {
        self.decode_responses = decode;
    }

    /// Sets the time limit of reads and writes. Port of `SetTimeOut`.
    pub fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.transport
            .set_timeout(timeout)
            .map_err(Error::Transport)
    }

    /// Sends data and waits for no answer. Port of `SendData`.
    pub fn send_data(&mut self, data: &[u8]) -> Result<()> {
        if self.encode_commands {
            let framed = frame::encode_frame(data)?;
            self.transport.write(&framed)
        } else {
            // The USB library of the original refuses a transfer of zero
            // bytes before anything goes to the phone.
            if data.is_empty() {
                return Err(Error::EmptyCommand);
            }
            self.transport.write(data)
        }
        .map_err(Error::Transport)
    }

    /// Sends a command and returns the answer. Port of `SendCommand`.
    ///
    /// See [`get_response`](Self::get_response) for the answer.
    pub fn send_command(
        &mut self,
        command: &[u8],
        response_pattern: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        self.send_data(command)?;
        self.get_response(response_pattern)
    }

    /// Reads an answer of at most [`DEFAULT_RESPONSE_SIZE`] bytes. Port of
    /// `GetResponse`.
    ///
    /// See [`get_response_sized`](Self::get_response_sized).
    pub fn get_response(&mut self, response_pattern: Option<&[u8]>) -> Result<Vec<u8>> {
        self.get_response_sized(response_pattern, DEFAULT_RESPONSE_SIZE)
    }

    /// Reads an answer into a buffer of `size` bytes. Port of `GetResponse`.
    ///
    /// With unframing on, the payload of the frame is returned; with
    /// unframing off, what one read delivered. With a `response_pattern` the
    /// answer has to start with those bytes.
    ///
    /// When no answer comes, or one that is not a frame or does not start
    /// with the pattern, pending input is thrown away and the error is
    /// [`Error::BadConnection`].
    ///
    /// A frame has to arrive in one transfer. This follows what the original
    /// code does on a USB connection: when the end of the frame is missing it
    /// reads again, but into the start of the same buffer, while it adds up
    /// the lengths. The second transfer therefore replaces the start of the
    /// first one, and the frame is only accepted when the second transfer
    /// happens to be a whole frame itself.
    pub fn get_response_sized(
        &mut self,
        response_pattern: Option<&[u8]>,
        size: usize,
    ) -> Result<Vec<u8>> {
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(size)
            .map_err(|_| Error::OutOfMemory(size))?;
        buffer.resize(size, 0);

        match self.receive(response_pattern, &mut buffer) {
            Ok(answer) => Ok(answer),
            Err(reason) => {
                self.transport.flush_input().map_err(Error::Transport)?;
                Err(Error::BadConnection(reason))
            }
        }
    }

    fn receive(
        &mut self,
        response_pattern: Option<&[u8]>,
        buffer: &mut [u8],
    ) -> std::result::Result<Vec<u8>, BadAnswer> {
        // The USB library of the original refuses to read into nothing.
        if buffer.is_empty() {
            return Err(BadAnswer::NoRoom);
        }

        let mut length = 0usize;
        let answer = loop {
            let read = self.transport.read(buffer).map_err(BadAnswer::Receive)?;
            if read == 0 {
                return Err(BadAnswer::Empty);
            }
            length = length.saturating_add(read);

            if !self.decode_responses {
                break buffer
                    .get(..length)
                    .ok_or(BadAnswer::Frame(FrameError::Overrun))?
                    .to_vec();
            }
            match frame::decode_in_buffer(buffer, length) {
                Ok(payload) => break payload,
                Err(FrameError::Incomplete) => {}
                Err(other) => return Err(BadAnswer::Frame(other)),
            }
        };

        if let Some(pattern) = response_pattern
            && !answer.starts_with(pattern)
        {
            return Err(BadAnswer::Unexpected {
                expected: pattern.to_vec(),
                received: answer.iter().take(SHOWN_BYTES).copied().collect(),
            });
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::TransportError;
    use wpi_transport::testing::{Event, ScriptedTransport};

    use super::*;
    use crate::frame::encode_frame;

    fn serial(answers: &[&[u8]]) -> QualcommSerial<ScriptedTransport> {
        QualcommSerial::new(ScriptedTransport::new(answers.iter().map(|a| a.to_vec())))
    }

    #[test]
    fn a_command_is_framed_and_the_answer_unframed() {
        let ack = encode_frame(&[0x02]).unwrap();
        let mut serial = serial(&[&ack]);
        assert_eq!(serial.send_command(&[0x06], Some(&[0x02])).unwrap(), [0x02]);
        let phone = serial.into_inner();
        assert_eq!(phone.written(), [encode_frame(&[0x06]).unwrap()]);
        assert_eq!(
            phone.events()[1],
            Event::Read {
                max: DEFAULT_RESPONSE_SIZE,
                data: ack
            }
        );
    }

    #[test]
    fn without_framing_bytes_pass_as_they_are() {
        let mut serial = serial(&[&[1, 0, 0, 0, 9]]);
        serial.set_encode_commands(false);
        serial.set_decode_responses(false);
        assert_eq!(
            serial
                .send_command(&[0x7E, 0x7D], Some(&[1, 0, 0, 0]))
                .unwrap(),
            [1, 0, 0, 0, 9]
        );
        assert_eq!(serial.into_inner().written(), [&[0x7E, 0x7D]]);
    }

    #[test]
    fn nothing_of_zero_bytes_is_sent() {
        let mut serial = serial(&[]);
        assert!(matches!(serial.send_data(&[]), Err(Error::EmptyCommand)));
        serial.set_encode_commands(false);
        assert!(matches!(serial.send_data(&[]), Err(Error::EmptyCommand)));
        assert!(serial.into_inner().events().is_empty());
    }

    #[test]
    fn silence_flushes_and_is_a_bad_connection() {
        let mut serial = serial(&[]);
        let error = serial.get_response(None).unwrap_err();
        assert!(error.is_bad_connection());
        assert!(matches!(
            error,
            Error::BadConnection(BadAnswer::Receive(TransportError::Timeout))
        ));
        assert_eq!(
            serial.into_inner().events(),
            [
                Event::Timeout {
                    max: DEFAULT_RESPONSE_SIZE
                },
                Event::FlushInput
            ]
        );
    }

    #[test]
    fn a_wrong_start_of_the_answer_flushes() {
        let nak = encode_frame(&[0x03, 0x00, 0x06]).unwrap();
        let mut serial = serial(&[&nak]);
        let error = serial.send_command(&[0x06], Some(&[0x02])).unwrap_err();
        match error {
            Error::BadConnection(BadAnswer::Unexpected { expected, received }) => {
                assert_eq!(expected, [0x02]);
                assert_eq!(received, [0x03, 0x00, 0x06]);
            }
            other => panic!("unexpected error {other:?}"),
        }
        assert_eq!(
            serial.into_inner().events().last(),
            Some(&Event::FlushInput)
        );
    }

    #[test]
    fn an_answer_shorter_than_the_pattern_is_refused() {
        let short = encode_frame(&[0x18]).unwrap();
        let mut serial = serial(&[&short]);
        assert!(matches!(
            serial.get_response(Some(&[0x18, 0x01, 0x00])),
            Err(Error::BadConnection(BadAnswer::Unexpected { .. }))
        ));
    }

    #[test]
    fn a_frame_in_two_transfers_is_lost() {
        let ack = encode_frame(&[0x02]).unwrap();
        let (start, end) = ack.split_at(2);
        let mut serial = serial(&[start, end]);
        assert!(matches!(
            serial.get_response(None),
            Err(Error::BadConnection(BadAnswer::Frame(FrameError::NoStart)))
        ));
        let phone = serial.into_inner();
        assert_eq!(phone.unread(), 0);
        assert_eq!(phone.events().last(), Some(&Event::FlushInput));
    }

    #[test]
    fn a_whole_frame_after_a_part_is_accepted() {
        let ack = encode_frame(&[0x02]).unwrap();
        let mut serial = serial(&[&ack[..3], &ack]);
        assert_eq!(serial.get_response(Some(&[0x02])).unwrap(), [0x02]);
    }

    #[test]
    fn an_empty_transfer_is_a_bad_connection() {
        let mut serial = serial(&[&[]]);
        assert!(matches!(
            serial.get_response(None),
            Err(Error::BadConnection(BadAnswer::Empty))
        ));
    }

    #[test]
    fn a_buffer_of_zero_bytes_is_not_read_into() {
        let mut serial = serial(&[&[1, 2, 3]]);
        assert!(matches!(
            serial.get_response_sized(None, 0),
            Err(Error::BadConnection(BadAnswer::NoRoom))
        ));
        assert_eq!(serial.into_inner().events(), [Event::FlushInput]);
    }

    #[test]
    fn a_failed_write_is_a_transport_error() {
        let mut phone = ScriptedTransport::default();
        phone.disconnect_after_writes(0);
        let mut serial = QualcommSerial::new(phone);
        let error = serial.send_command(&[0x06], Some(&[0x02])).unwrap_err();
        assert!(matches!(
            error,
            Error::Transport(TransportError::Disconnected)
        ));
        assert!(!error.is_bad_connection());
    }

    #[test]
    fn the_time_limit_goes_to_both_directions() {
        let mut serial = serial(&[]);
        serial.set_timeout(Duration::from_millis(200)).unwrap();
        let limit = Some(Duration::from_millis(200));
        assert_eq!(
            serial.into_inner().events(),
            [Event::SetTimeouts(limit, limit)]
        );
    }
}
