use std::collections::VecDeque;
use std::io::{self, Cursor};

use wpi_bytes::text;
use wpi_transport::Result as TransportResult;

use super::*;

/// The chunk size of real images. Two chunks fill a packet.
const CHUNK: usize = 0x2_0000;

/// An FFU image of three chunks with headers and `payload_chunks` more, of
/// which the first holds the partition table.
fn image(payload_chunks: usize) -> Vec<u8> {
    let pad = |mut data: Vec<u8>| {
        data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
        data
    };

    let mut disk: Vec<u8> = (0..payload_chunks * CHUNK)
        .map(|at| (at * 7 + at / CHUNK * 13 + 1) as u8)
        .collect();
    disk[..0x4400].fill(0);
    disk[0x200..0x208].copy_from_slice(b"EFI PART");
    le::write_u32(&mut disk, 0x20C, 0x5C).unwrap();
    le::write_u32(&mut disk, 0x250, 0x80).unwrap();
    le::write_u32(&mut disk, 0x254, 0x80).unwrap();
    le::write_u64(&mut disk, 0x420, 40).unwrap();
    le::write_u64(&mut disk, 0x428, 50).unwrap();
    text::write_utf16le(&mut disk, 0x438, "Data", Some(0x48)).unwrap();

    let mut store = vec![0u8; 248];
    text::write_ascii(&mut store, 0x0C, "Test.Platform", Some(192)).unwrap();
    le::write_u32(&mut store, 208, 1).unwrap();
    le::write_u32(&mut store, 212, 16).unwrap();
    // One descriptor: all chunks, in order, from the start of the disk.
    store.extend_from_slice(&1u32.to_le_bytes());
    store.extend_from_slice(&(payload_chunks as u32).to_le_bytes());
    store.extend_from_slice(&[0; 8]);

    let mut image = vec![0u8; 24];
    le::write_u32(&mut image, 0, 24).unwrap();
    image[4..16].copy_from_slice(b"ImageFlash  ");

    let mut security = vec![0u8; 32];
    le::write_u32(&mut security, 0, 32).unwrap();
    security[4..16].copy_from_slice(b"SignedImage ");
    le::write_u32(&mut security, 0x10, (CHUNK / 1024) as u32).unwrap();
    le::write_u32(&mut security, 0x14, 0x800C).unwrap();
    le::write_u32(&mut security, 0x1C, 32 * (2 + payload_chunks) as u32).unwrap();
    security.resize(32 + 32 * (2 + payload_chunks), 0xAA);

    [pad(security), pad(image), pad(store), disk].concat()
}

/// Where a phone in its boot loader is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Waits for a command.
    Commands,
    /// Reads packets, since this command.
    Packets(u8),
    /// Had to drop a packet. It answers who it is and waits until the
    /// command that started the transfer comes again.
    Interrupted(u8),
    /// Restarted, so it is gone.
    Restarted,
}

/// What goes wrong with a transfer to the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The cable is pulled before it.
    Unplugged,
    /// It gets lost, and the phone does not notice.
    Lost,
    /// The phone crashes and comes back at the start of its boot loader.
    Crash,
    /// The phone gives up and takes nothing more before it is heard.
    GivenUp,
}

/// Which boot loader a phone has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    /// Only knows the normal transfer.
    Old,
    /// Knows the fast one, but says so only after it was asked who it is more
    /// than a hundred times in a row.
    New,
    /// Knows the fast one and doesn't say which sizes it wants. I haven't
    /// seen such a boot loader, only what Microsoft's library does for it.
    Compatible,
}

/// The sizes that the new boot loader asks for. A real one takes the largest
/// transfer that its USB controller can do, and half of that for the data of
/// a packet.
const FAST_TRANSFER_SIZE: usize = 0x10_0000;
const FAST_DATA_SIZE: usize = 0x8_0000;

/// A phone in its boot loader. It does with every transfer what the two boot
/// loaders do that I took the protocol from.
struct Loader {
    version: Version,
    /// How often it was asked who it is since the last other command.
    asked: usize,
    state: State,
    plugged_in: bool,
    /// Whether the computer has said that it is there. The phone waits for
    /// that after it was plugged in.
    greeted: bool,
    /// Whether it forgot how large a transfer may be. A real phone does that
    /// after a failure and asks again when it connects.
    forgetful: bool,
    unique_id: u8,
    /// The image that this phone takes. It stands for the hashes that a real
    /// phone checks.
    expected: Vec<u8>,
    /// The packet that is coming in.
    half: Vec<u8>,
    /// The data of the packets that it has.
    data: Vec<u8>,
    /// The number of the last one.
    last: Option<u32>,
    /// The checksums of all packets.
    checksums: Vec<u32>,
    /// A file that it was sent, with its name before it.
    files: Vec<Vec<u8>>,
    answers: VecDeque<Vec<u8>>,
    /// Lengths of all transfers to the phone.
    writes: Vec<usize>,
    reads: usize,
    /// What goes wrong at which write, counted from one.
    faults: Vec<(usize, Fault)>,
    /// The cable is pulled before this read.
    unplugged_at_read: Option<usize>,
    /// Packets that arrive damaged, once for every time they are in here.
    damaged: Vec<u32>,
    /// What the phone logs before it gives up at this packet.
    refuses: Option<(u32, Vec<Vec<u8>>)>,
    /// The position that the phone says, if it is not the right one.
    wrong_position: Option<i64>,
    read_limit: Duration,
    write_limit: Duration,
    /// The shortest time that a transfer of a packet was given.
    least_write_limit: Duration,
}

/// The answer to the start of a fast transfer.
fn sizes(length: u32, transfer_size: u32, data_size: u32) -> Vec<u8> {
    let mut answer = vec![21];
    for number in [length, transfer_size, data_size] {
        answer.extend_from_slice(&number.to_le_bytes());
    }
    answer
}

/// A line of the log of the phone.
fn log(id: u16, level: u8, text: &str) -> Vec<u8> {
    let mut line = vec![5];
    line.extend_from_slice(&id.to_le_bytes());
    // Version, channel, level, opcode and task.
    line.extend_from_slice(&[0, 0, level, 10, 4, 0]);
    line.extend_from_slice(&[0; 8]);
    line.push(u8::try_from(text.len()).unwrap());
    line.extend_from_slice(text.as_bytes());
    line
}

impl Loader {
    fn new(expected: &[u8]) -> Self {
        Self {
            version: Version::Old,
            asked: 0,
            state: State::Commands,
            plugged_in: true,
            greeted: false,
            forgetful: false,
            unique_id: 0x22,
            expected: expected.to_vec(),
            half: Vec::new(),
            data: Vec::new(),
            last: None,
            checksums: Vec::new(),
            files: Vec::new(),
            answers: VecDeque::new(),
            writes: Vec::new(),
            reads: 0,
            faults: Vec::new(),
            unplugged_at_read: None,
            damaged: Vec::new(),
            refuses: None,
            wrong_position: None,
            read_limit: Duration::ZERO,
            write_limit: Duration::ZERO,
            least_write_limit: Duration::MAX,
        }
    }

    fn unplug(&mut self) {
        self.plugged_in = false;
        self.greeted = false;
        self.answers.clear();
    }

    /// A phone that is still plugged in does not notice when the computer
    /// opens it again.
    fn plug_in(&mut self) {
        if !self.plugged_in {
            self.plugged_in = true;
            self.forgetful = false;
            self.interrupt();
        }
    }

    fn interrupt(&mut self) {
        self.half.clear();
        if let State::Packets(command) = self.state {
            self.state = State::Interrupted(command);
        }
    }

    fn start_over(&mut self) {
        self.state = State::Commands;
        self.half.clear();
        self.data.clear();
        self.last = None;
    }

    /// Bytes of data in a packet, and the largest transfer.
    fn sizes(&self) -> (usize, usize) {
        match (self.state, self.version) {
            (State::Packets(20), Version::Compatible) => (0x80_0000, 0x80_0000),
            (State::Packets(20), _) => (FAST_DATA_SIZE, FAST_TRANSFER_SIZE),
            _ => (PACKET_DATA_SIZE, 0x4000),
        }
    }

    fn say_id(&mut self) {
        self.asked += 1;
        let position = self.wrong_position.unwrap_or(self.data.len() as i64);
        let mut answer = position.to_le_bytes().to_vec();
        let mut id = [0; 16];
        match self.version {
            Version::New if self.asked > 100 => (id[0], id[14], id[15]) = (1, 1, 1),
            Version::Compatible => id[15] = 1,
            Version::Old | Version::New => {}
        }
        answer.extend_from_slice(&id);
        answer.extend_from_slice(&[self.unique_id; 16]);
        answer.push(5);
        answer.extend_from_slice(b"Phone");
        self.answers.push_back(answer);
    }

    fn give_up(&mut self, lines: Vec<Vec<u8>>) {
        self.answers.extend(lines);
        self.answers.push_back(vec![6]);
        self.start_over();
        self.forgetful = true;
    }

    /// Waits for the packets of a transfer. A phone that does not know how
    /// large a transfer may be takes that for a broken connection.
    fn start(&mut self, command: u8) {
        self.state = if self.forgetful {
            State::Interrupted(command)
        } else {
            State::Packets(command)
        };
    }

    fn command(&mut self, command: u8) {
        if command != 1 {
            self.asked = 0;
        }
        match (command, self.version) {
            (1, _) => self.say_id(),
            (2 | 9, _) | (20, Version::Compatible) => self.start(command),
            (20, Version::New) => {
                self.start(command);
                self.answers
                    .push_back(sizes(13, FAST_TRANSFER_SIZE as u32, FAST_DATA_SIZE as u32));
            }
            _ => self.forgetful = true,
        }
    }

    /// In a fast transfer nothing is checked but the number, and there is no
    /// answer unless something is wrong.
    fn fast_packet(&mut self) {
        let packet = std::mem::take(&mut self.half);
        let (data_size, _) = self.sizes();
        let trailer = |at| le::read_u32(&packet, data_size + at).unwrap();
        let (length, number) = (trailer(0) as usize, trailer(4));
        self.checksums.push(trailer(8));
        if self.last == Some(number) {
            return;
        }
        if number != self.last.map_or(0, |last| last + 1) {
            self.give_up(vec![log(15, 2, "")]);
            return;
        }
        if let Some((_, lines)) = self.refuses.take_if(|(refused, _)| *refused == number) {
            self.give_up(lines);
            return;
        }
        self.last = Some(number);
        self.data.extend_from_slice(&packet[..length]);
        if length == data_size {
        } else if self.data == self.expected {
            self.state = State::Restarted;
        } else {
            self.give_up(vec![log(23, 2, ""), log(12, 2, "")]);
        }
    }

    fn packet(&mut self) {
        let mut packet = std::mem::take(&mut self.half);
        let number = le::read_u32(&packet, PACKET_DATA_SIZE + 4).unwrap();
        if let Some(at) = self.damaged.iter().position(|damaged| *damaged == number) {
            self.damaged.remove(at);
            packet[1000] ^= 1;
        }
        let checksum = le::read_u32(&packet, PACKET_DATA_SIZE + 8).unwrap();
        self.checksums.push(checksum);
        if checksum::crc32(&packet[..PACKET_DATA_SIZE + 8]) != checksum {
            self.answers.extend([log(14, 2, ""), vec![4]]);
            return;
        }
        if self.last == Some(number) {
            self.answers.push_back(vec![3]);
            return;
        }
        let length = le::read_u32(&packet, PACKET_DATA_SIZE).unwrap() as usize;
        if number != self.last.map_or(0, |last| last + 1) || length > PACKET_DATA_SIZE {
            self.give_up(vec![log(15, 2, "")]);
            return;
        }
        if let Some((_, lines)) = self.refuses.take_if(|(refused, _)| *refused == number) {
            self.give_up(lines);
            return;
        }

        self.last = Some(number);
        self.data.extend_from_slice(&packet[..length]);
        if length == PACKET_DATA_SIZE {
            // The answer comes when the phone wants the next packet, and it
            // may have something to say before.
            self.answers
                .extend([log(7, 5, ""), Vec::new(), log(25, 4, "fine"), vec![3]]);
        } else if self.state == State::Packets(9) {
            self.answers.extend([vec![3], vec![3]]);
            self.files.push(std::mem::take(&mut self.data));
            if self.files.len() == 2 {
                self.start_over();
            }
        } else if self.data == self.expected {
            self.answers.extend([vec![3], vec![3]]);
            self.state = State::Restarted;
        } else {
            self.give_up(vec![log(23, 2, ""), log(12, 2, "")]);
        }
    }
}

impl Transport for Loader {
    fn write(&mut self, data: &[u8]) -> TransportResult<()> {
        self.writes.push(data.len());
        let count = self.writes.len();
        if let Some((_, fault)) = self.faults.iter().find(|(at, _)| *at == count) {
            match fault {
                Fault::Unplugged => self.unplug(),
                Fault::Lost => return Err(TransportError::Timeout),
                Fault::Crash => {
                    self.start_over();
                    self.unplug();
                }
                Fault::GivenUp => {
                    self.give_up(vec![log(13, 2, "Status: 0x80000007")]);
                    return Err(TransportError::Timeout);
                }
            }
        }
        if !self.plugged_in || self.state == State::Restarted {
            return Err(TransportError::Disconnected);
        }
        if !self.greeted {
            return Err(TransportError::Timeout);
        }

        match self.state {
            State::Commands => match *data {
                [command] => self.command(command),
                _ => self.unplug(),
            },
            State::Interrupted(running) => match *data {
                [1] => self.say_id(),
                [command] if command == running => self.start(running),
                [_] => self.give_up(vec![log(15, 2, "")]),
                // A command has one byte. With anything else the phone
                // connects again.
                _ => self.unplug(),
            },
            State::Packets(command) => {
                self.least_write_limit = self.least_write_limit.min(self.write_limit);
                let (data_size, transfer_size) = self.sizes();
                let missing = data_size + 12 - self.half.len();
                if data.len() > missing.min(transfer_size) {
                    self.interrupt();
                } else {
                    self.half.extend_from_slice(data);
                    if data.len() == missing {
                        if command == 20 {
                            self.fast_packet();
                        } else {
                            self.packet();
                        }
                    }
                }
            }
            State::Restarted => {}
        }
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> TransportResult<usize> {
        self.reads += 1;
        if self.unplugged_at_read == Some(self.reads) {
            self.unplug();
        }
        if !self.plugged_in {
            return Err(TransportError::Disconnected);
        }
        match self.answers.pop_front() {
            Some(answer) => {
                buffer[..answer.len()].copy_from_slice(&answer);
                Ok(answer.len())
            }
            None if self.state == State::Restarted => Err(TransportError::Disconnected),
            None => Err(TransportError::Timeout),
        }
    }

    fn set_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> TransportResult<()> {
        self.read_limit = read.unwrap_or(self.read_limit);
        self.write_limit = write.unwrap_or(self.write_limit);
        Ok(())
    }

    fn reset_pipes(&mut self) -> TransportResult<()> {
        self.answers.clear();
        Ok(())
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> TransportResult<()> {
        assert_eq!((request_type, request, value, index), (0x21, 0x22, 1, 0));
        assert!(data.is_empty());
        self.greeted = self.plugged_in;
        if self.greeted {
            Ok(())
        } else {
            Err(TransportError::Disconnected)
        }
    }
}

/// The connection to a phone, without the pause that a real one needs.
fn connect(phone: &mut Loader) -> SimpleIo<&mut Loader> {
    let mut phone = SimpleIo::new(phone).unwrap();
    phone.junk_pause = Duration::ZERO;
    phone
}

fn plug_in(phone: &mut Loader) -> TransportResult<&mut Loader> {
    phone.plug_in();
    Ok(phone)
}

fn open(file: &[u8]) -> Ffu<Cursor<&[u8]>> {
    Ffu::new(Cursor::new(file)).unwrap()
}

fn flash(phone: &mut Loader, file: &[u8]) -> Result<(), Error> {
    connect(phone).flash_ffu(open(file), false, None, plug_in)
}

fn flash_fast(phone: &mut Loader, file: &[u8]) -> Result<(), Error> {
    connect(phone).flash_ffu(open(file), true, None, plug_in)
}

/// The number of transfers that a packet is cut into.
const TRANSFERS: usize = 17;

/// The bytes of the reference packets.
fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|at| (at * 7 + 1) as u8).collect()
}

#[test]
fn packets_are_those_of_microsofts_library() {
    // The last twelve bytes, as the class PacketConstructor of
    // FFUComponents.dll made them from the same data.
    let trailer = |data: &[u8], number| {
        let mut packet = vec![0xEE; PACKET_DATA_SIZE + PACKET_TRAILER_SIZE];
        packet[..data.len()].copy_from_slice(data);
        seal(&mut packet, data.len(), number, true);
        assert_eq!(&packet[..data.len()], data);
        assert!(packet[data.len()..PACKET_DATA_SIZE].iter().all(|b| *b == 0));
        packet.split_off(PACKET_DATA_SIZE)
    };
    assert_eq!(
        trailer(&pattern(1000), 0),
        [0xE8, 3, 0, 0, 0, 0, 0, 0, 0x1F, 0x31, 0x8F, 0xF4]
    );
    assert_eq!(
        trailer(&pattern(PACKET_DATA_SIZE), 0),
        [0, 0, 4, 0, 0, 0, 0, 0, 0xCA, 0x3C, 0x1D, 0x3F]
    );
    assert_eq!(
        trailer(&[], 1),
        [0, 0, 0, 0, 1, 0, 0, 0, 0xB1, 0xD1, 0x03, 0xA9]
    );
}

#[test]
fn an_image_goes_out_packet_by_packet() {
    // Five chunks: two full packets and a half one.
    let file = image(2);
    let mut phone = Loader::new(&file);
    let mut seen = Vec::new();
    let mut progress = |done: u64, total: u64| seen.push((done, total));
    connect(&mut phone)
        .flash_ffu(open(&file), false, Some(&mut progress), plug_in)
        .unwrap();

    assert_eq!(phone.state, State::Restarted);
    assert_eq!(phone.data, file);
    assert!(phone.answers.is_empty());
    let total = file.len() as u64;
    assert_eq!(seen, [(0x4_0000, total), (0x8_0000, total), (total, total)]);
    // Who are you, the start, and the packets.
    let packet = [vec![TRANSFER_SIZE; TRANSFERS - 1], vec![140]].concat();
    assert_eq!(phone.writes, [vec![1, 1], packet.repeat(3)].concat());
    // The phone may be busy writing for a while.
    assert_eq!(phone.read_limit, Duration::from_secs(60));
    assert_eq!(phone.least_write_limit, Duration::from_secs(60));
}

#[test]
fn an_image_of_full_packets_ends_with_an_empty_one() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    let mut seen = Vec::new();
    let mut progress = |done: u64, _| seen.push(done);
    connect(&mut phone)
        .flash_ffu(open(&file), false, Some(&mut progress), plug_in)
        .unwrap();
    assert_eq!(phone.data, file);
    assert_eq!(phone.last, Some(2));
    assert_eq!(phone.writes.len(), 2 + 3 * TRANSFERS);
    assert_eq!(seen, [0x4_0000, 0x8_0000]);
}

#[test]
fn a_damaged_packet_is_sent_again() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.damaged = vec![0, 1, 1];
    flash(&mut phone, &file).unwrap();
    assert_eq!(phone.data, file);
    assert_eq!(phone.writes.len(), 2 + 6 * TRANSFERS);

    let mut phone = Loader::new(&file);
    phone.damaged = vec![1; 100];
    assert!(matches!(
        flash(&mut phone, &file),
        Err(Error::PacketRefused(1))
    ));
}

#[test]
fn the_phone_says_why_it_gives_up() {
    let file = image(1);
    let refused = |lines: Vec<Vec<u8>>| {
        let mut phone = Loader::new(&file);
        phone.refuses = Some((1, lines));
        let error = flash(&mut phone, &file).unwrap_err();
        // It takes another image now.
        assert_eq!(phone.state, State::Commands);
        flash(&mut phone, &file).unwrap();
        match error {
            Error::Flash(error) => error,
            error => panic!("{error}"),
        }
    };

    let error = refused(vec![log(22, 2, "Device: A, Image: B")]);
    assert_eq!(error.code, 22);
    assert_eq!(
        error.to_string(),
        "error 22, the image is for another platform (Device: A, Image: B)"
    );
    // The first line is the cause and the others follow from it. Lines that
    // are not errors do not count.
    let error = refused(vec![
        log(6, 5, "start"),
        log(23, 2, ""),
        log(12, 1, "Status: 0x80000007"),
        log(7, 5, "stop"),
    ]);
    assert_eq!(error.to_string(), "error 23, the hash of the data is wrong");
    assert_eq!(refused(Vec::new()), FlashError::default());
    assert_eq!(refused(vec![vec![5, 24]]), FlashError::default());
}

#[test]
fn a_phone_that_refused_an_image_connects_again_for_the_next_one() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.refuses = Some((1, vec![log(23, 2, "")]));
    assert!(matches!(flash(&mut phone, &file), Err(Error::Flash(_))));

    phone.writes.clear();
    let mut reconnects = 0;
    connect(&mut phone)
        .flash_ffu(open(&file), false, None, |phone: &mut Loader| {
            reconnects += 1;
            plug_in(phone)
        })
        .unwrap();
    assert_eq!(phone.data, file);
    assert_eq!(reconnects, 1);
    // The id, the start, and two transfers until it is gone. Then all of it
    // again, without any junk.
    assert_eq!(phone.writes.len(), 4 + 2 + 3 * TRANSFERS);
}

#[test]
fn a_phone_that_takes_nothing_more_is_asked_why() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.faults = vec![(2 + TRANSFERS + 5, Fault::GivenUp)];
    let result = connect(&mut phone).flash_ffu(open(&file), false, None, |_: &mut Loader| {
        panic!("the connection is all right")
    });
    match result {
        Err(Error::Flash(error)) => assert_eq!(
            error.to_string(),
            "error 13, a block could not be written (Status: 0x80000007)"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_failure_at_the_end_is_not_missed() {
    let file = image(1);
    let mut phone = Loader::new(&file[1..]);
    match flash(&mut phone, &file) {
        Err(Error::Flash(error)) => assert_eq!(error.code, 23),
        other => panic!("{other:?}"),
    }
}

/// The first and the last transfers of every packet, and the start.
fn interesting_transfers(packets: usize) -> Vec<usize> {
    let mut transfers = vec![2];
    for packet in 0..packets {
        let first = 3 + packet * TRANSFERS;
        transfers.extend([first, first + 1, first + TRANSFERS - 1]);
    }
    transfers
}

#[test]
fn a_flash_goes_on_after_the_connection_broke() {
    let file = image(1);
    for at in interesting_transfers(3) {
        for fault in [Fault::Unplugged, Fault::Lost, Fault::Crash] {
            let mut phone = Loader::new(&file);
            phone.faults = vec![(at, fault)];
            flash(&mut phone, &file)
                .unwrap_or_else(|error| panic!("{fault:?} at transfer {at}: {error}"));
            assert_eq!(phone.data, file, "{fault:?} at transfer {at}");
            assert_eq!(phone.state, State::Restarted);
        }
    }
}

#[test]
fn only_what_the_phone_does_not_have_is_sent_again() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    // In the middle of the second packet.
    phone.faults = vec![(2 + TRANSFERS + 5, Fault::Unplugged)];
    let mut seen = Vec::new();
    let mut progress = |done: u64, _| seen.push(done);
    connect(&mut phone)
        .flash_ffu(open(&file), false, Some(&mut progress), plug_in)
        .unwrap();
    assert_eq!(phone.data, file);
    assert_eq!(seen, [0x4_0000, 0x8_0000]);
    // It knows that the connection broke, so it gets no junk.
    assert_eq!(phone.writes.len(), 2 + TRANSFERS + 5 + 2 + 2 * TRANSFERS);
}

#[test]
fn an_answer_that_gets_lost_does_no_harm() {
    let file = image(1);
    // The id, and three transfers for each of the two full packets.
    for read in 2..=7 {
        let mut phone = Loader::new(&file);
        phone.unplugged_at_read = Some(read);
        flash(&mut phone, &file).unwrap_or_else(|error| panic!("read {read}: {error}"));
        assert_eq!(phone.data, file);
    }
}

#[test]
fn a_phone_that_does_not_get_further_is_given_up() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    let mut reconnects = 0;
    // The second packet never gets through.
    phone.faults = (2 + TRANSFERS + 1..1000)
        .map(|at| (at, Fault::Unplugged))
        .collect();
    let result = connect(&mut phone).flash_ffu(open(&file), false, None, |phone: &mut Loader| {
        reconnects += 1;
        plug_in(phone)
    });
    assert!(matches!(
        result,
        Err(Error::BadConnection(TransportError::Disconnected))
    ));
    assert_eq!(reconnects, 3);
}

#[test]
fn a_phone_that_gets_further_every_time_is_not_given_up() {
    let file = image(5);
    let mut phone = Loader::new(&file);
    // One failure in each of the four packets and in the empty one. After
    // each the id and the start come first.
    let again = 2;
    phone.faults = (0..5)
        .map(|packet| (3 + packet * (TRANSFERS + 1 + again), Fault::Unplugged))
        .collect();
    let mut reconnects = 0;
    connect(&mut phone)
        .flash_ffu(open(&file), false, None, |phone: &mut Loader| {
            reconnects += 1;
            plug_in(phone)
        })
        .unwrap();
    assert_eq!(phone.data, file);
    assert_eq!(reconnects, 5);
}

#[test]
fn a_phone_that_does_not_come_back_ends_the_flash() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.faults = vec![(10, Fault::Unplugged)];
    let result = connect(&mut phone).flash_ffu(open(&file), false, None, |_: &mut Loader| {
        Err(TransportError::Timeout)
    });
    assert!(matches!(
        result,
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn another_phone_is_not_flashed() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.faults = vec![(10, Fault::Crash)];
    let result = connect(&mut phone).flash_ffu(open(&file), false, None, |phone: &mut Loader| {
        phone.unique_id = 0x23;
        plug_in(phone)
    });
    assert!(matches!(result, Err(Error::OtherPhone)));
    assert!(phone.data.is_empty());
}

#[test]
fn a_place_that_makes_no_sense_ends_the_flash() {
    let file = image(1);
    // The connection breaks in the second packet.
    for position in [-1, 1, 0x4_0001, 0xC_0000, i64::MAX] {
        let mut phone = Loader::new(&file);
        phone.faults = vec![(2 + TRANSFERS + 5, Fault::Unplugged)];
        let result =
            connect(&mut phone).flash_ffu(open(&file), false, None, |phone: &mut Loader| {
                phone.wrong_position = Some(position);
                plug_in(phone)
            });
        match result {
            Err(Error::WrongPosition { sent, reported }) => {
                assert_eq!((sent, reported), (0x4_0000, position));
            }
            other => panic!("{position}: {other:?}"),
        }
    }
}

#[test]
fn a_transfer_that_was_cut_off_is_ended_first() {
    let file = image(1);

    // The phone waits for the rest of a packet and takes everything for it.
    for have in [0, 1, TRANSFER_SIZE, PACKET_DATA_SIZE + 11] {
        let mut phone = Loader::new(&file);
        phone.state = State::Packets(2);
        phone.data = vec![1; 2 * PACKET_DATA_SIZE];
        phone.last = Some(1);
        phone.half = vec![0; have];
        flash(&mut phone, &file).unwrap_or_else(|error| panic!("{have}: {error}"));
        assert_eq!(phone.data, file);
    }

    // The phone noticed, and waits for the command.
    let mut phone = Loader::new(&file);
    phone.state = State::Interrupted(2);
    phone.data = vec![1; PACKET_DATA_SIZE];
    phone.last = Some(0);
    flash(&mut phone, &file).unwrap();
    assert_eq!(phone.data, file);

    // It does not end the transfer.
    let mut phone = Loader::new(&file);
    phone.wrong_position = Some(0x4_0000);
    assert!(matches!(
        flash(&mut phone, &file),
        Err(Error::TransferGoesOn)
    ));

    // It says nothing.
    let mut phone = Loader::new(&file);
    phone.state = State::Restarted;
    assert!(matches!(
        flash(&mut phone, &file),
        Err(Error::BadConnection(TransportError::Disconnected))
    ));
}

/// An image that says that parts of it may be missing.
struct Partial(Cursor<Vec<u8>>);

impl Read for Partial {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Seek for Partial {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl ImageSource for Partial {
    fn is_partial(&self) -> bool {
        true
    }
}

#[test]
fn an_image_that_is_not_all_there_is_refused() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    let ffu = Ffu::new(Partial(Cursor::new(file))).unwrap();
    assert!(matches!(
        connect(&mut phone).flash_ffu(ffu, false, None, plug_in),
        Err(Error::Ffu(wpi_ffu::Error::PartialImage))
    ));
    assert!(phone.writes.is_empty());
}

/// An image whose file got shorter after it was opened.
struct Shortened(Cursor<Vec<u8>>);

impl Read for Shortened {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = 0x9_0000u64.saturating_sub(self.0.position());
        (&mut self.0).take(left).read(buffer)
    }
}

impl Seek for Shortened {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl ImageSource for Shortened {}

#[test]
fn an_image_that_cannot_be_read_is_not_sent_as_a_shorter_one() {
    let file = image(2);
    let mut phone = Loader::new(&file);
    let ffu = Ffu::new(Shortened(Cursor::new(file))).unwrap();
    assert!(matches!(
        connect(&mut phone).flash_ffu(ffu, false, None, plug_in),
        Err(Error::Io(_))
    ));
    // The last packet is not sent at all.
    assert_eq!(phone.last, Some(1));
    assert_eq!(phone.writes.len(), 2 + 2 * TRANSFERS);
}

#[test]
fn a_fast_transfer_has_large_packets_and_no_answers() {
    // Seven chunks: one full packet of four and three more.
    let file = image(4);
    let mut phone = Loader::new(&file);
    phone.version = Version::New;
    let mut seen = Vec::new();
    let mut progress = |done: u64, total: u64| seen.push((done, total));
    connect(&mut phone)
        .flash_ffu(open(&file), true, Some(&mut progress), plug_in)
        .unwrap();

    assert_eq!(phone.state, State::Restarted);
    assert_eq!(phone.data, file);
    assert_eq!(phone.checksums, [0, 0]);
    let total = file.len() as u64;
    assert_eq!(seen, [(0x8_0000, total), (total, total)]);
    // Once to see that it is ready, and until it says that it knows the fast
    // transfer. Then the start and the packets.
    let packet = FAST_DATA_SIZE + 12;
    assert_eq!(phone.writes, [vec![1; 101 + 1], vec![packet; 2]].concat());
    assert_eq!(phone.least_write_limit, Duration::from_secs(60));
}

#[test]
fn the_packet_without_data_has_a_checksum_in_a_fast_transfer_too() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.version = Version::New;
    flash_fast(&mut phone, &file).unwrap();
    assert_eq!(phone.data, file);
    let mut empty = vec![0; FAST_DATA_SIZE + 8];
    empty[FAST_DATA_SIZE + 4] = 1;
    assert_eq!(phone.checksums, [0, checksum::crc32(&empty)]);
}

#[test]
fn a_phone_without_the_fast_transfer_gets_a_normal_one() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    flash_fast(&mut phone, &file).unwrap();
    assert_eq!(phone.data, file);
    let start = 1 + 1000 + 1;
    assert_eq!(phone.writes.len(), start + 3 * TRANSFERS);

    // So that one can go on after the connection broke.
    let mut phone = Loader::new(&file);
    phone.faults = vec![(start + TRANSFERS + 5, Fault::Unplugged)];
    let mut seen = Vec::new();
    let mut progress = |done: u64, _| seen.push(done);
    connect(&mut phone)
        .flash_ffu(open(&file), true, Some(&mut progress), plug_in)
        .unwrap();
    assert_eq!(phone.data, file);
    assert_eq!(seen, [0x4_0000, 0x8_0000]);
}

#[test]
fn a_phone_with_the_compatible_fast_transfer_does_not_say_its_sizes() {
    let file = image(1);
    let mut phone = Loader::new(&file);
    phone.version = Version::Compatible;
    flash_fast(&mut phone, &file).unwrap();
    assert_eq!(phone.state, State::Restarted);
    assert_eq!(phone.data, file);
    assert_eq!(phone.writes, [1, 1, 1, 8_388_600, 20]);
}

#[test]
fn sizes_that_make_no_sense_are_refused() {
    let good = Flow {
        data_size: 0x40_0000,
        transfer_size: 0x80_0000,
        fast: true,
    };
    assert_eq!(Flow::parse(&sizes(13, 0x80_0000, 0x40_0000)).unwrap(), good);
    assert!(Flow::parse(&sizes(13, 16376, 0x4_0000)).is_ok());
    assert!(Flow::parse(&sizes(13, 16376, 0x80_0000)).is_ok());
    for answer in [
        sizes(12, 0x80_0000, 0x40_0000),
        sizes(13, 16375, 0x40_0000),
        sizes(13, 0x80_0000, 0),
        sizes(13, 0x80_0000, 0x2_0000),
        sizes(13, 0x80_0000, 0x40_0001),
        sizes(13, 0x80_0000, 0x84_0000),
        sizes(13, 0x80_0000, 0x40_0000)[..12].to_vec(),
        [vec![3], sizes(13, 0x80_0000, 0x40_0000)[1..].to_vec()].concat(),
        Vec::new(),
    ] {
        assert!(
            matches!(Flow::parse(&answer), Err(Error::BadAnswer)),
            "{answer:?}"
        );
    }
}

#[test]
fn a_phone_that_gives_up_a_fast_transfer_is_heard() {
    let file = image(9);
    let error = |phone: &mut Loader| match flash_fast(phone, &file) {
        Err(Error::Flash(error)) => error.to_string(),
        other => panic!("{other:?}"),
    };
    let start = 101 + 1;

    // It says so after the first packet of three.
    let mut phone = Loader::new(&file);
    phone.version = Version::New;
    phone.refuses = Some((0, vec![log(24, 2, ""), log(2, 2, "")]));
    assert_eq!(
        error(&mut phone),
        "error 24, the signature of the image is not accepted"
    );
    assert_eq!(phone.writes.len(), start + 1);

    // It takes nothing more.
    let mut phone = Loader::new(&file);
    phone.version = Version::New;
    phone.faults = vec![(start + 2, Fault::GivenUp)];
    assert_eq!(
        error(&mut phone),
        "error 13, a block could not be written (Status: 0x80000007)"
    );

    // It says so after it has everything.
    let mut phone = Loader::new(&file[1..]);
    phone.version = Version::New;
    assert_eq!(error(&mut phone), "error 23, the hash of the data is wrong");
}

#[test]
fn a_fast_transfer_that_broke_starts_again_as_a_normal_one() {
    let file = image(9);
    let start = 101 + 1;
    for at in start..=start + 3 {
        for fault in [Fault::Unplugged, Fault::Crash] {
            let mut phone = Loader::new(&file);
            phone.version = Version::New;
            phone.faults = vec![(at, fault)];
            flash_fast(&mut phone, &file)
                .unwrap_or_else(|error| panic!("{fault:?} at transfer {at}: {error}"));
            assert_eq!(phone.data, file, "{fault:?} at transfer {at}");
            assert_eq!(phone.writes.last(), Some(&140));
        }
    }

    // The normal transfer breaks as well. That one can go on.
    let mut phone = Loader::new(&file);
    phone.version = Version::New;
    // The id, the end of the fast one, the id and the start come before it.
    // That end is a failure, so the phone leaves once more: two transfers, the
    // id and the start.
    let before = start + 1 + 4 + 4;
    phone.faults = vec![
        (start + 1, Fault::Unplugged),
        (before + 2 * TRANSFERS + 3, Fault::Unplugged),
    ];
    let mut seen = Vec::new();
    let mut progress = |done: u64, _| seen.push(done);
    connect(&mut phone)
        .flash_ffu(open(&file), true, Some(&mut progress), plug_in)
        .unwrap();
    assert_eq!(phone.data, file);
    let packets = (1..=6).map(|packet| packet * PACKET_DATA_SIZE as u64);
    assert_eq!(seen, packets.collect::<Vec<_>>());

    // The sizes got lost.
    let mut phone = Loader::new(&file);
    phone.version = Version::New;
    phone.unplugged_at_read = Some(start);
    flash_fast(&mut phone, &file).unwrap();
    assert_eq!(phone.data, file);
}

#[test]
fn a_file_goes_out_after_its_name() {
    // The name as .NET writes it, the way Microsoft's library does.
    let name = b"\x10\0t\0e\0s\0t\0.\0b\0i\0n";
    // A full packet and a part of one, a full packet, and nothing.
    for (length, packets) in [(300_000, 2), (PACKET_DATA_SIZE, 2), (0, 1)] {
        let file = pattern(length);
        let mut phone = Loader::new(&[]);
        connect(&mut phone)
            .flash_data_file("test.bin", &file)
            .unwrap();
        assert_eq!(phone.files, [name.to_vec(), file]);
        assert_eq!(phone.checksums.len(), 1 + packets);
        // It waits for the next command.
        assert_eq!(phone.state, State::Commands);
        assert!(phone.answers.is_empty());
    }
}

#[test]
fn a_file_that_the_phone_cannot_write_is_an_error() {
    let mut phone = Loader::new(&[]);
    phone.refuses = Some((1, Vec::new()));
    assert!(matches!(
        connect(&mut phone).flash_data_file("test.bin", &[1, 2, 3]),
        Err(Error::Flash(FlashError { code: 0, .. }))
    ));
}

#[test]
fn the_name_of_a_file_has_limits() {
    let mut phone = Loader::new(&[]);
    let long = "a".repeat(63);
    connect(&mut phone).flash_data_file(&long, &[]).unwrap();
    assert_eq!(phone.files[0][0], 126);

    let mut phone = Loader::new(&[]);
    for name in ["", &"a".repeat(64), "caf\u{E9}", "..\\a", "a/b"] {
        assert!(
            matches!(
                connect(&mut phone).flash_data_file(name, &[]),
                Err(Error::InvalidArgument(_))
            ),
            "{name}"
        );
    }
    assert!(phone.writes.is_empty());
}
