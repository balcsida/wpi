//! The HDLC-style framing of the download protocols.
//!
//! A frame is `7E`, the payload, the CRC-16 of the payload (low byte first)
//! and `7E`. Inside the frame the bytes `7D` and `7E` are sent as `7D`
//! followed by the byte with bit 5 flipped.

use wpi_bytes::checksum::crc16_x25;

use crate::{Error, Result};

/// The byte that starts and ends a frame.
pub const FLAG: u8 = 0x7E;

/// The byte that announces an escaped byte.
pub const ESCAPE: u8 = 0x7D;

/// What an escaped byte is combined with.
const ESCAPE_MASK: u8 = 0x20;

/// Why received bytes are not a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// The first byte is not the start marker.
    #[error("the data does not start with 7E")]
    NoStart,
    /// The end marker has not arrived yet.
    #[error("the frame has no end yet")]
    Incomplete,
    /// There is less between the markers than one byte and a checksum.
    #[error("the frame is too short")]
    TooShort,
    /// The checksum at the end of the frame is not that of the payload.
    #[error("the checksum of the frame is {received:#06x}, that of its payload is {expected:#06x}")]
    BadChecksum {
        /// Checksum of the payload that was received.
        expected: u16,
        /// Checksum that the frame carries.
        received: u16,
    },
    /// The frame goes on past the end of the buffer: more was received than
    /// the buffer holds, or the data ends right after an escape byte.
    #[error("the frame runs past the end of the buffer")]
    Overrun,
}

fn push_escaped(frame: &mut Vec<u8>, byte: u8) {
    if byte == ESCAPE || byte == FLAG {
        frame.push(ESCAPE);
        frame.push(byte ^ ESCAPE_MASK);
    } else {
        frame.push(byte);
    }
}

/// Puts a command into a frame. Port of `QualcommSerial.FormatCommand`.
///
/// A command of zero bytes gives [`Error::EmptyCommand`].
pub fn encode_frame(command: &[u8]) -> Result<Vec<u8>> {
    if command.is_empty() {
        return Err(Error::EmptyCommand);
    }
    let mut frame = Vec::with_capacity(command.len() + 8);
    frame.push(FLAG);
    for &byte in command {
        push_escaped(&mut frame, byte);
    }
    for byte in crc16_x25(command).to_le_bytes() {
        push_escaped(&mut frame, byte);
    }
    frame.push(FLAG);
    Ok(frame)
}

/// Takes the payload out of a frame and checks its checksum. Port of
/// `QualcommSerial.DecodeResponse`.
///
/// The frame has to start at the first byte. What follows its end marker is
/// ignored, so of several frames only the first is returned.
pub fn decode_frame(data: &[u8]) -> std::result::Result<Vec<u8>, FrameError> {
    decode_in_buffer(data, data.len())
}

/// Decodes the frame in the first `length` bytes of `buffer`.
///
/// The original code counts the bytes it received apart from the buffer they
/// are in, and that shows in two places that are kept here:
///
/// - An escape byte at the very end of the received data is not taken as an
///   incomplete frame. The byte after it is read from the buffer anyway, and
///   the frame is then judged as if it were complete.
/// - `length` may be larger than the buffer. Decoding fails with
///   [`FrameError::Overrun`] when it gets to the end of the buffer.
pub(crate) fn decode_in_buffer(
    buffer: &[u8],
    length: usize,
) -> std::result::Result<Vec<u8>, FrameError> {
    if buffer.first() != Some(&FLAG) {
        return Err(FrameError::NoStart);
    }

    let mut message = Vec::new();
    let mut position = 1;
    while position < length {
        let byte = *buffer.get(position).ok_or(FrameError::Overrun)?;
        if byte == FLAG {
            break;
        }
        if byte == ESCAPE {
            position += 1;
            let escaped = *buffer.get(position).ok_or(FrameError::Overrun)?;
            message.push(escaped ^ ESCAPE_MASK);
        } else {
            message.push(byte);
        }
        position += 1;
    }

    if position == length {
        return Err(FrameError::Incomplete);
    }
    let Some((payload, checksum)) = message.split_last_chunk::<2>() else {
        return Err(FrameError::TooShort);
    };
    if payload.is_empty() {
        return Err(FrameError::TooShort);
    }
    let expected = crc16_x25(payload);
    let received = u16::from_le_bytes(*checksum);
    if expected != received {
        return Err(FrameError::BadChecksum { expected, received });
    }
    Ok(payload.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_the_reset_packet_of_the_mass_storage_mode() {
        // MassStorage.cs sends this frame ready-made.
        assert_eq!(
            encode_frame(&[0x0A, 0x00, 0x00]).unwrap(),
            [0x7E, 0x0A, 0x00, 0x00, 0xB6, 0xB5, 0x7E]
        );
    }

    #[test]
    fn escapes_markers_in_the_payload() {
        let frame = encode_frame(&[0x7E, 0x01, 0x7D]).unwrap();
        assert_eq!(&frame[..6], [0x7E, 0x7D, 0x5E, 0x01, 0x7D, 0x5D]);
        assert_eq!(frame.last(), Some(&0x7E));
        assert_eq!(decode_frame(&frame).unwrap(), [0x7E, 0x01, 0x7D]);
    }

    #[test]
    fn escapes_markers_in_the_checksum() {
        // Payloads whose checksum has 7E or 7D as its low or high byte.
        let mut seen = [false; 4];
        for value in 0..=u16::MAX {
            let payload = value.to_le_bytes();
            let [low, high] = crc16_x25(&payload).to_le_bytes();
            let frame = encode_frame(&payload).unwrap();
            let escapes_in_payload = payload
                .iter()
                .filter(|&&byte| byte == FLAG || byte == ESCAPE)
                .count();
            let escapes_in_checksum = [low, high]
                .iter()
                .filter(|&&byte| byte == FLAG || byte == ESCAPE)
                .count();
            assert_eq!(frame.len(), 6 + escapes_in_payload + escapes_in_checksum);
            assert_eq!(decode_frame(&frame).unwrap(), payload);
            seen[0] |= low == FLAG;
            seen[1] |= low == ESCAPE;
            seen[2] |= high == FLAG;
            seen[3] |= high == ESCAPE;
        }
        assert_eq!(seen, [true; 4]);
    }

    #[test]
    fn an_empty_command_is_refused() {
        assert!(matches!(encode_frame(&[]), Err(Error::EmptyCommand)));
    }

    #[test]
    fn decoding_stops_at_the_first_end_marker() {
        let mut data = encode_frame(&[0x02]).unwrap();
        data.extend(encode_frame(&[0x03, 0x04]).unwrap());
        assert_eq!(decode_frame(&data).unwrap(), [0x02]);
    }

    #[test]
    fn bad_frames_are_told_apart() {
        let good = encode_frame(&[0x18, 0x01, 0x00]).unwrap();
        assert_eq!(decode_frame(&[]), Err(FrameError::NoStart));
        assert_eq!(decode_frame(&good[1..]), Err(FrameError::NoStart));
        assert_eq!(
            decode_frame(&good[..good.len() - 1]),
            Err(FrameError::Incomplete)
        );
        assert_eq!(decode_frame(&[0x7E]), Err(FrameError::Incomplete));
        assert_eq!(decode_frame(&[0x7E, 0x7E]), Err(FrameError::TooShort));
        assert_eq!(
            decode_frame(&[0x7E, 0x01, 0x02, 0x7E]),
            Err(FrameError::TooShort)
        );

        let mut wrong = good.clone();
        wrong[1] ^= 1;
        assert!(matches!(
            decode_frame(&wrong),
            Err(FrameError::BadChecksum { .. })
        ));
    }

    #[test]
    fn an_escape_at_the_end_reads_on_in_the_buffer() {
        // Data that ends in an escape byte, in a buffer that is larger.
        let buffer = [0x7E, 0x01, 0x02, 0x7D, 0x00, 0x00];
        assert!(matches!(
            decode_in_buffer(&buffer, 4),
            Err(FrameError::BadChecksum { .. })
        ));
        // The same data when the buffer ends there.
        assert_eq!(decode_frame(&buffer[..4]), Err(FrameError::Overrun));
        // More bytes counted than the buffer holds.
        assert_eq!(
            decode_in_buffer(&[0x7E, 0x01, 0x02], 5),
            Err(FrameError::Overrun)
        );
    }
}
