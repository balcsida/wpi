//! Firehose, the protocol of the programmer that Sahara loads: commands and
//! answers are small XML documents. Port of `QualcommFirehose`.

use std::path::Path;
use std::time::Duration;
use std::{fs, thread};

use wpi_bytes::pattern::find_ascii;
use wpi_transport::Transport;

use crate::{Error, QualcommSerial, Result};

/// Number of hello packets that are sent before the handshake is given up.
const HELLO_ATTEMPTS: u32 = 6;

/// Time limit while a packet is sent, and for every answer after the first.
const SHORT_TIMEOUT: Duration = Duration::from_millis(200);

/// Time limit for the first answer to a packet.
const FIRST_ANSWER_TIMEOUT: Duration = Duration::from_millis(500);

/// The command that makes the programmer restart the phone.
pub const RESET_COMMAND: &str = "<?xml version=\"1.0\" ?><data><power value=\"reset\"/></data>";

/// How long [`Firehose::send_ed_payload`] waits before it sends the first
/// message, to give the programmer time to start.
pub const ED_PAYLOAD_STARTUP_DELAY: Duration = Duration::from_millis(2000);

/// The text that an emergency payload starts with.
const ED_PAYLOAD_MAGIC: &[u8] = b"Emergency Payload";

/// Size of the blocks that an emergency payload is made of.
const BLOCK_SIZE: usize = 0x200;

/// Where the name of a message starts in its first block.
const NAME_OFFSET: usize = 12;

/// The hello packet that puts a programmer into its test mode, in which it
/// takes commands that are not signed.
pub fn test_mode_hello() -> [u8; 0x20C] {
    const MARK: [u8; 4] = 0x5750_3730u32.to_le_bytes();
    let mut packet = [0u8; 0x20C];
    packet[0x000..0x004].copy_from_slice(&MARK);
    packet[0x028..0x02C].copy_from_slice(&MARK);
    packet[0x048..0x04A].copy_from_slice(&0x4445u16.to_le_bytes());
    packet[0x208..0x20C].copy_from_slice(&MARK);
    packet
}

fn contains(data: &[u8], text: &str) -> bool {
    find_ascii(data, text).is_some()
}

/// The words that mark the answer to a command, as opposed to a log line.
const ANSWER_MARK: &str = "response value";

/// Whether an answer holds [`ANSWER_MARK`], found the way the original finds
/// it.
///
/// The original looks for these words with `String.IndexOf(string)`, the
/// one search in its Firehose code that follows the rules of a language
/// instead of comparing characters. With the ICU library that .NET uses, that
/// search passes over control characters: `resp\0onse value` is found. All
/// other words (`ACK`, `rawmode`, `Chip serial num`) are compared as they
/// are. No programmer is known to send such an answer, but what is taken for
/// an answer decides what is sent next, so the port searches the same way.
fn is_answer(data: &[u8]) -> bool {
    // The characters that the search of the original passes over, of those
    // that an answer decoded as ASCII can hold.
    let skipped = |byte: u8| matches!(byte, 0x00..=0x08 | 0x0E..=0x1F | 0x7F);
    if !data.iter().copied().any(skipped) {
        return contains(data, ANSWER_MARK);
    }
    let kept: Vec<u8> = data
        .iter()
        .copied()
        .filter(|&byte| !skipped(byte))
        .collect();
    contains(&kept, ANSWER_MARK)
}

/// Text as .NET's `Encoding.ASCII.GetString` gives it: a byte above 0x7F
/// becomes a question mark.
fn ascii_lossy(data: &[u8]) -> String {
    data.iter()
        .map(|&byte| if byte < 0x80 { char::from(byte) } else { '?' })
        .collect()
}

fn trimmed(text: String) -> String {
    text.trim_matches('\0').to_owned()
}

/// What the header of an emergency payload tells about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdPayloadInfo {
    /// Time of day at which the payload was built.
    pub build_time: String,
    /// Date on which the payload was built.
    pub build_date: String,
    /// Version of the payload format.
    pub version: String,
    /// Free text: when the payload was made and for which chip and root key.
    pub info: String,
}

/// Reads an emergency payload the way the original reads its file: in
/// pieces, where a piece at the end of the data may come out short.
struct PayloadReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl PayloadReader<'_> {
    /// Fills the start of `buffer` with what is left and leaves the rest of
    /// it as it is.
    fn read(&mut self, buffer: &mut [u8]) {
        let rest = self.data.get(self.position..).unwrap_or_default();
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.position += count;
    }

    fn at_end(&self) -> bool {
        self.position == self.data.len()
    }
}

impl EdPayloadInfo {
    /// Offset of the first text of the header.
    const TEXT_OFFSET: usize = 0x64;

    /// Reads the header of an emergency payload (`*.edp`).
    ///
    /// Fails with [`Error::NotAnEdPayload`] when the data does not start
    /// with "Emergency Payload" or ends before the texts of the header.
    pub fn parse(payload: &[u8]) -> Result<Self> {
        Self::read(payload).map(|(info, _)| info)
    }

    /// Returns the texts of the header and the reader at the first message.
    fn read(payload: &[u8]) -> Result<(Self, PayloadReader<'_>)> {
        // The original code hangs on a file that ends before the texts.
        if !payload.starts_with(ED_PAYLOAD_MAGIC) || payload.len() < Self::TEXT_OFFSET {
            return Err(Error::NotAnEdPayload);
        }
        let mut reader = PayloadReader {
            data: payload,
            position: Self::TEXT_OFFSET,
        };
        // One buffer for the three short texts, like the original: in a file
        // that ends early a text repeats the one before it.
        let mut field = [0u8; 0x64];
        let mut next = |reader: &mut PayloadReader<'_>| {
            reader.read(&mut field);
            trimmed(ascii_lossy(&field))
        };
        let build_time = next(&mut reader);
        let build_date = next(&mut reader);
        let version = next(&mut reader);
        let mut field = [0u8; 0x670];
        reader.read(&mut field);
        let info = trimmed(ascii_lossy(&field));
        Ok((
            Self {
                build_time,
                build_date,
                version,
                info,
            },
            reader,
        ))
    }
}

/// A conversation with a Firehose programmer.
///
/// Firehose has no frames. The original code uses the connection as it finds
/// it, and in the application Sahara has always switched framing off before.
/// This port does the same: make a [`Sahara`](crate::Sahara) on the
/// connection first, or switch framing off on the [`QualcommSerial`].
#[derive(Debug)]
pub struct Firehose<'a, T> {
    serial: &'a mut QualcommSerial<T>,
    startup_delay: Duration,
}

impl<'a, T: Transport> Firehose<'a, T> {
    /// Starts to speak Firehose on a connection.
    pub fn new(serial: &'a mut QualcommSerial<T>) -> Self {
        Self {
            serial,
            startup_delay: ED_PAYLOAD_STARTUP_DELAY,
        }
    }

    /// Changes how long [`send_ed_payload`](Self::send_ed_payload) waits
    /// before the first message. The default is
    /// [`ED_PAYLOAD_STARTUP_DELAY`].
    pub fn set_startup_delay(&mut self, delay: Duration) {
        self.startup_delay = delay;
    }

    /// Sends `hello` until the programmer answers it, at most six times.
    /// Port of `ConnectToProgrammer`.
    ///
    /// An old programmer waits for the hello and answers it. A new one talks
    /// first, about two seconds after it was started, and still wants a
    /// hello. So after every hello, whether it was accepted or not, answers
    /// are read until one holds `response value`. Every transfer has a time
    /// limit of 200 ms, the first answer to a hello one of 500 ms.
    ///
    /// An answer is searched as one read delivered it: a `response value`
    /// that is cut in two by the end of a transfer is not found.
    pub fn connect_to_programmer(&mut self, hello: &[u8]) -> Result<()> {
        let mut attempts = 0;
        loop {
            self.serial.set_timeout(SHORT_TIMEOUT)?;
            attempts += 1;
            // Not accepted is not the end: the programmer may be about to
            // talk first.
            let _ = self.serial.send_data(hello);
            match self.await_hello_response() {
                Ok(()) => return Ok(()),
                Err(error) if attempts >= HELLO_ATTEMPTS => {
                    return Err(Error::HandshakeFailed {
                        attempts,
                        last: Box::new(error),
                    });
                }
                Err(_) => {}
            }
        }
    }

    fn await_hello_response(&mut self) -> Result<()> {
        self.serial.set_timeout(FIRST_ANSWER_TIMEOUT)?;
        let mut incoming = self.serial.get_response(None)?;
        self.serial.set_timeout(SHORT_TIMEOUT)?;
        // The hello of a new programmer comes in two packets.
        if contains(&incoming, "Chip serial num") {
            incoming = self.serial.get_response(None)?;
        }
        while !is_answer(&incoming) {
            incoming = self.serial.get_response(None)?;
        }
        if contains(&incoming, "Failed to authenticate Digital Signature.") {
            return Err(Error::SignatureRejected);
        }
        Ok(())
    }

    /// Makes the handshake with [`test_mode_hello`]. Port of
    /// `ConnectToProgrammerInTestMode`.
    pub fn connect_to_programmer_in_test_mode(&mut self) -> Result<()> {
        self.connect_to_programmer(&test_mode_hello())
    }

    /// Makes the handshake in test mode and tells the programmer to restart
    /// the phone. Port of `Reset`.
    ///
    /// Returns the answer of the programmer. Like the original, this does not
    /// look whether the answer is an ACK or a NAK. The phone leaves the
    /// emergency mode after this; the original closes the connection here,
    /// and the caller should drop it.
    pub fn reset(&mut self) -> Result<String> {
        self.connect_to_programmer_in_test_mode()?;
        self.serial.send_data(RESET_COMMAND.as_bytes())?;
        loop {
            let incoming = self.serial.get_response(None)?;
            if is_answer(&incoming) {
                return Ok(ascii_lossy(&incoming));
            }
        }
    }

    /// Sends the messages of an emergency payload (`*.edp`) to the
    /// programmer. Port of `SendEdPayload`.
    ///
    /// A payload is a header of 0x800 bytes and then messages. A message is
    /// a block of 0x200 bytes with its name (`MSG_...`) and blocks of data
    /// up to the next name. The first message is used as the hello of the
    /// handshake (see [`connect_to_programmer`](Self::connect_to_programmer));
    /// the others are sent one after the other. An answer is awaited after
    /// each message, but while the programmer takes raw data (after an
    /// answer with `rawmode="true"`) only after the messages whose names
    /// hold `LAST` or `DATA_ALL`. Every answer has to hold `ACK`.
    ///
    /// The data of a message whose name holds `XML` is sent without the
    /// zero bytes around it, and with a question mark in place of every
    /// byte above 0x7F.
    ///
    /// The original closes the connection when this ends, also when it
    /// fails; here that is up to the caller.
    pub fn send_ed_payload(&mut self, payload: &[u8]) -> Result<EdPayloadInfo> {
        let (info, mut reader) = EdPayloadInfo::read(payload)?;

        thread::sleep(self.startup_delay);

        let mut terminated = false;
        let mut connected = false;
        let mut raw_mode = false;
        while !terminated {
            let mut header = [0u8; BLOCK_SIZE];
            reader.read(&mut header);
            let command = trimmed(ascii_lossy(&header[NAME_OFFSET..]));

            // One block for all the data of the message, like the original:
            // a last block that the payload does not fill keeps the end of
            // the block before it.
            let mut packet = Vec::new();
            let mut block = [0u8; BLOCK_SIZE];
            loop {
                if reader.at_end() {
                    terminated = true;
                    break;
                }
                reader.read(&mut block);
                if block[NAME_OFFSET..].starts_with(b"MSG_") {
                    reader.position = reader.position.saturating_sub(BLOCK_SIZE);
                    break;
                }
                packet.extend_from_slice(&block);
            }

            if command.contains("XML") {
                let start = packet.iter().position(|&byte| byte != 0);
                let end = packet.iter().rposition(|&byte| byte != 0);
                packet = match (start, end) {
                    (Some(start), Some(end)) => ascii_lossy(&packet[start..=end]).into_bytes(),
                    _ => Vec::new(),
                };
            }

            let raw_data = command.contains("RAW_DATA");
            let expecting_reply = (!raw_data && !raw_mode)
                || (raw_mode && (command.contains("LAST") || command.contains("DATA_ALL")));
            if raw_data != raw_mode {
                return Err(Error::RawModeMismatch { command, raw_mode });
            }

            if connected {
                self.serial.send_data(&packet)?;
            }
            if !expecting_reply {
                continue;
            }
            if !connected {
                self.connect_to_programmer(&packet)?;
                connected = true;
                continue;
            }

            let incoming = loop {
                self.serial.set_timeout(FIRST_ANSWER_TIMEOUT)?;
                let incoming = self.serial.get_response(None)?;
                self.serial.set_timeout(SHORT_TIMEOUT)?;
                if is_answer(&incoming) {
                    break incoming;
                }
            };
            if contains(&incoming, "rawmode=\"false\"") {
                raw_mode = false;
            }
            if contains(&incoming, "rawmode=\"true\"") {
                raw_mode = true;
            }
            if !contains(&incoming, "ACK") {
                return Err(Error::NotAcknowledged {
                    command,
                    response: ascii_lossy(&incoming),
                });
            }
        }

        Ok(info)
    }

    /// Like [`send_ed_payload`](Self::send_ed_payload), with the payload in
    /// a file.
    pub fn send_ed_payload_file(&mut self, path: impl AsRef<Path>) -> Result<EdPayloadInfo> {
        let payload = fs::read(path)?;
        self.send_ed_payload(&payload)
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::{Event, ScriptedTransport};

    use super::*;
    use crate::BadAnswer;

    const ACK: &str =
        "<?xml version=\"1.0\" encoding=\"UTF-8\" ?><data><response value=\"ACK\" /></data>";
    const LOG: &str =
        "<?xml version=\"1.0\" encoding=\"UTF-8\" ?><data><log value=\"Host's payload\" /></data>";

    #[test]
    fn the_answer_mark_is_found_like_the_original_finds_it() {
        assert!(is_answer(ACK.as_bytes()));
        assert!(!is_answer(LOG.as_bytes()));
        assert!(is_answer(b"<resp\0onse\x1F va\x7Flue=\"ACK\"/>"));
        assert!(is_answer(b"\x01response value\x08"));
        // White space is not passed over, and upper case is not lower case.
        assert!(!is_answer(b"<respon\tse value=\"ACK\"/>"));
        assert!(!is_answer(b"<response\r\n value=\"ACK\"/>"));
        assert!(!is_answer(b"<RESPONSE VALUE=\"ACK\"/>"));
        assert!(!is_answer(b"<response\xFFvalue=\"ACK\"/>"));
        assert!(!is_answer(b""));
    }

    fn raw_serial(phone: &mut ScriptedTransport) -> QualcommSerial<&mut ScriptedTransport> {
        let mut serial = QualcommSerial::new(phone);
        serial.set_encode_commands(false);
        serial.set_decode_responses(false);
        serial
    }

    fn limit(milliseconds: u64) -> Event {
        let limit = Some(Duration::from_millis(milliseconds));
        Event::SetTimeouts(limit, limit)
    }

    /// An emergency payload with these messages.
    fn payload(messages: &[(&str, &[u8])]) -> Vec<u8> {
        let mut payload = vec![0u8; 0x800];
        payload[..17].copy_from_slice(ED_PAYLOAD_MAGIC);
        payload[0x64..0x6C].copy_from_slice(b"12:11:24");
        payload[0xC8..0xD3].copy_from_slice(b"Jan 10 2014");
        payload[0x12C..0x13F].copy_from_slice(b"Version 000.000.003");
        payload[0x190..0x194].copy_from_slice(b"Info");
        for (name, data) in messages {
            let mut block = [0u8; BLOCK_SIZE];
            block[NAME_OFFSET..NAME_OFFSET + name.len()].copy_from_slice(name.as_bytes());
            payload.extend_from_slice(&block);
            payload.extend_from_slice(data);
            payload.resize(payload.len().next_multiple_of(BLOCK_SIZE), 0);
        }
        payload
    }

    #[test]
    fn the_test_mode_hello_has_its_marks() {
        let hello = test_mode_hello();
        assert_eq!(&hello[..4], b"07PW");
        assert_eq!(&hello[0x28..0x2C], b"07PW");
        assert_eq!(&hello[0x48..0x4A], b"ED");
        assert_eq!(&hello[0x208..], b"07PW");
        assert_eq!(hello.iter().filter(|&&byte| byte != 0).count(), 14);
    }

    #[test]
    fn an_old_programmer_answers_the_hello() {
        let mut phone = ScriptedTransport::new([LOG, ACK]);
        let mut serial = raw_serial(&mut phone);
        Firehose::new(&mut serial)
            .connect_to_programmer(b"<hello/>")
            .unwrap();
        assert_eq!(
            phone.events(),
            [
                limit(200),
                Event::Write(b"<hello/>".to_vec()),
                limit(500),
                Event::Read {
                    max: 0x2000,
                    data: LOG.as_bytes().to_vec()
                },
                limit(200),
                Event::Read {
                    max: 0x2000,
                    data: ACK.as_bytes().to_vec()
                },
            ]
        );
    }

    #[test]
    fn a_new_programmer_talks_first() {
        let mut phone =
            ScriptedTransport::new(["<log value=\"Chip serial num: 1\"/>", "<log/>", LOG, ACK]);
        let mut serial = raw_serial(&mut phone);
        Firehose::new(&mut serial)
            .connect_to_programmer_in_test_mode()
            .unwrap();
        assert_eq!(phone.written(), [test_mode_hello()]);
        assert_eq!(phone.unread(), 0);
    }

    #[test]
    fn six_hellos_without_an_answer_are_the_end() {
        let mut phone = ScriptedTransport::default();
        let mut serial = raw_serial(&mut phone);
        let error = Firehose::new(&mut serial)
            .connect_to_programmer(b"<hello/>")
            .unwrap_err();
        match error {
            Error::HandshakeFailed { attempts: 6, last } => {
                assert!(matches!(*last, Error::BadConnection(BadAnswer::Receive(_))));
            }
            other => panic!("unexpected error {other:?}"),
        }
        assert_eq!(phone.written().len(), 6);
        let per_hello = [
            limit(200),
            Event::Write(b"<hello/>".to_vec()),
            limit(500),
            Event::Timeout { max: 0x2000 },
            Event::FlushInput,
        ];
        let expected: Vec<Event> = (0..6).flat_map(|_| per_hello.clone()).collect();
        assert_eq!(phone.events(), expected);
    }

    #[test]
    fn a_hello_that_is_not_accepted_is_followed_by_listening() {
        let mut phone = ScriptedTransport::new([ACK]);
        phone.disconnect_after_writes(0);
        let mut serial = raw_serial(&mut phone);
        Firehose::new(&mut serial)
            .connect_to_programmer(b"<hello/>")
            .unwrap();
        assert!(phone.written().is_empty());
    }

    #[test]
    fn a_rejected_signature_is_tried_again() {
        let rejected =
            "<response value=\"NAK\"/><log value=\"Failed to authenticate Digital Signature.\"/>";
        let mut phone = ScriptedTransport::new([rejected, rejected, ACK]);
        let mut serial = raw_serial(&mut phone);
        Firehose::new(&mut serial)
            .connect_to_programmer(b"<hello/>")
            .unwrap();
        assert_eq!(phone.written().len(), 3);

        let mut phone = ScriptedTransport::new([rejected; 6]);
        let mut serial = raw_serial(&mut phone);
        let error = Firehose::new(&mut serial)
            .connect_to_programmer(b"<hello/>")
            .unwrap_err();
        assert!(matches!(
            error,
            Error::HandshakeFailed { attempts: 6, last } if matches!(*last, Error::SignatureRejected)
        ));
    }

    #[test]
    fn a_reset_returns_the_answer() {
        let nak = "<data><response value=\"NAK\" /></data>";
        let mut phone = ScriptedTransport::new([ACK, LOG, nak]);
        let mut serial = raw_serial(&mut phone);
        assert_eq!(Firehose::new(&mut serial).reset().unwrap(), nak);
        assert_eq!(
            phone.written(),
            [&test_mode_hello()[..], RESET_COMMAND.as_bytes()]
        );
    }

    #[test]
    fn the_header_of_a_payload_is_read() {
        let payload = payload(&[]);
        assert_eq!(
            EdPayloadInfo::parse(&payload).unwrap(),
            EdPayloadInfo {
                build_time: "12:11:24".to_owned(),
                build_date: "Jan 10 2014".to_owned(),
                version: "Version 000.000.003".to_owned(),
                info: "Info".to_owned(),
            }
        );
        assert!(matches!(
            EdPayloadInfo::parse(b"Emergency Download"),
            Err(Error::NotAnEdPayload)
        ));
        assert!(matches!(
            EdPayloadInfo::parse(ED_PAYLOAD_MAGIC),
            Err(Error::NotAnEdPayload)
        ));
    }

    #[test]
    fn a_payload_is_sent_message_by_message() {
        let raw_on = "<data><response value=\"ACK\" rawmode=\"true\" /></data>";
        let raw_off = "<data><response value=\"ACK\" rawmode=\"false\" /></data>";
        let program = b"<?xml version=\"1.0\" ?><data><program start_sector=\"0\"/></data>";
        let power = b"<?xml version=\"1.0\" ?><data><power value=\"reset\"/></data>";
        let payload = payload(&[
            ("MSG_SIGNATURE", &[0xA5; 0x400]),
            ("MSG_HASHTABLE", &[0x5A; 0x200]),
            ("MSG_XML_PROGRAM_SBL1", program),
            ("MSG_RAW_DATA_FIRST", &[1; 0x400]),
            ("MSG_RAW_DATA_NEXT", &[2; 0x200]),
            ("MSG_RAW_DATA_LAST", &[3; 0x100]),
            ("MSG_XML_PROGRAM_GPT", program),
            ("MSG_RAW_DATA_ALL", &[4; 0x200]),
            ("MSG_XML_POWER", power),
        ]);
        let mut phone =
            ScriptedTransport::new([ACK, ACK, LOG, raw_on, raw_off, raw_on, raw_off, ACK]);
        let mut serial = raw_serial(&mut phone);
        let mut firehose = Firehose::new(&mut serial);
        firehose.set_startup_delay(Duration::ZERO);
        let info = firehose.send_ed_payload(&payload).unwrap();
        assert_eq!(info.version, "Version 000.000.003");

        let mut last = vec![3u8; 0x100];
        last.resize(0x200, 0);
        assert_eq!(
            phone.written(),
            [
                &[0xA5; 0x400][..],
                &[0x5A; 0x200],
                program,
                &[1; 0x400],
                &[2; 0x200],
                &last,
                program,
                &[4; 0x200],
                power,
            ]
        );
        assert_eq!(phone.unread(), 0);
    }

    #[test]
    fn raw_data_out_of_place_stops_the_payload() {
        let payload = payload(&[
            ("MSG_XML_CONFIGURE", b"<configure/>"),
            ("MSG_RAW_DATA_ALL", &[4; 0x200]),
        ]);
        let mut phone = ScriptedTransport::new([ACK]);
        let mut serial = raw_serial(&mut phone);
        let mut firehose = Firehose::new(&mut serial);
        firehose.set_startup_delay(Duration::ZERO);
        assert!(matches!(
            firehose.send_ed_payload(&payload),
            Err(Error::RawModeMismatch { command, raw_mode: false }) if command == "MSG_RAW_DATA_ALL"
        ));
        assert_eq!(phone.written(), [b"<configure/>"]);
    }

    #[test]
    fn an_answer_without_ack_stops_the_payload() {
        let payload = payload(&[
            ("MSG_XML_CONFIGURE", b"<configure/>"),
            ("MSG_XML_ERASE", b"<erase/>"),
            ("MSG_XML_POWER", b"<power/>"),
        ]);
        let nak = "<data><response value=\"NAK\" /></data>";
        let mut phone = ScriptedTransport::new([ACK, nak]);
        let mut serial = raw_serial(&mut phone);
        let mut firehose = Firehose::new(&mut serial);
        firehose.set_startup_delay(Duration::ZERO);
        assert!(matches!(
            firehose.send_ed_payload(&payload),
            Err(Error::NotAcknowledged { command, response }) if command == "MSG_XML_ERASE" && response == nak
        ));
        assert_eq!(phone.written().len(), 2);
    }

    #[test]
    fn bytes_above_ascii_in_xml_become_question_marks() {
        let payload = payload(&[
            ("MSG_XML_CONFIGURE", b"<configure/>"),
            ("MSG_XML_NOTE", b"\0\0<note v=\"\xE9\0\x80\"/>\0"),
        ]);
        let mut phone = ScriptedTransport::new([ACK, ACK]);
        let mut serial = raw_serial(&mut phone);
        let mut firehose = Firehose::new(&mut serial);
        firehose.set_startup_delay(Duration::ZERO);
        firehose.send_ed_payload(&payload).unwrap();
        assert_eq!(phone.written()[1], b"<note v=\"?\0?\"/>");
    }
}
