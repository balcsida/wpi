use wpi_transport::testing::{Event, ScriptedTransport};

use super::*;

const ACK: [u8; 1] = [3];
const NACK: [u8; 1] = [4];

/// The answer to "who are you". `fast`, `v2` and `compat` are the three
/// bytes of the id that are flags.
fn id_answer(position: i64, fast: u8, v2: u8, compat: u8, name: &[u8]) -> Vec<u8> {
    let mut answer = position.to_le_bytes().to_vec();
    let mut id = [0x11u8; 16];
    id[0] = fast;
    id[14] = v2;
    id[15] = compat;
    answer.extend_from_slice(&id);
    answer.extend_from_slice(&[0x22; 16]);
    answer.push(u8::try_from(name.len()).expect("a short name"));
    answer.extend_from_slice(name);
    answer
}

/// A phone of protocol version 1 that knows the fast transfer.
fn fast_phone() -> Vec<u8> {
    id_answer(0, 1, 0, 0, b"Fast")
}

/// A phone that can be asked which commands it knows.
fn v2_phone() -> Vec<u8> {
    id_answer(0, 0, 1, 0, b"V2")
}

/// A phone of protocol version 1 that only knows the compatible fast transfer.
fn compat_phone() -> Vec<u8> {
    id_answer(0, 0, 0, 1, b"Compat")
}

fn scripted<const N: usize>(answers: [&[u8]; N]) -> SimpleIo<ScriptedTransport> {
    SimpleIo::new(ScriptedTransport::new(answers)).expect("a scripted phone takes everything")
}

fn written(phone: SimpleIo<ScriptedTransport>) -> Vec<Vec<u8>> {
    phone
        .into_inner()
        .written()
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect()
}

#[test]
fn opening_makes_one_control_transfer_and_sets_no_time_limits() {
    let phone = scripted([]);
    assert_eq!(
        phone.into_inner().events(),
        [Event::ControlOut {
            request_type: 0x21,
            request: 0x22,
            value: 1,
            index: 0,
            data: Vec::new(),
        }]
    );
}

#[test]
fn the_last_pipe_of_each_direction_is_taken() {
    assert_eq!(
        select_pipes(&[0x81, 0x01]),
        Some(Pipes {
            input: 0x81,
            output: 0x01
        })
    );
    assert_eq!(
        select_pipes(&[0x81, 0x01, 0x82, 0x02]),
        Some(Pipes {
            input: 0x82,
            output: 0x02
        })
    );
    assert_eq!(
        select_pipes(&[0x02, 0x83, 0x81, 0x01]),
        Some(Pipes {
            input: 0x81,
            output: 0x01
        })
    );
    assert_eq!(select_pipes(&[0x81, 0x82]), None);
    assert_eq!(select_pipes(&[0x01]), None);
    assert_eq!(select_pipes(&[]), None);
}

#[test]
fn commands_have_the_numbers_of_the_original() {
    assert_eq!(u8::from(SioOpcode::Id), 1);
    assert_eq!(u8::from(SioOpcode::Skip), 7);
    assert_eq!(u8::from(SioOpcode::WriteDisk), 14);
    assert_eq!(u8::from(SioOpcode::FastFlash), 20);
    assert_eq!(u8::from(SioOpcode::LAST), 29);
    for number in 1..=29 {
        let opcode = SioOpcode::from_byte(number).expect("a command");
        assert_eq!(u8::from(opcode), number);
    }
    assert_eq!(SioOpcode::from_byte(0), None);
    assert_eq!(SioOpcode::from_byte(30), None);
}

#[test]
fn an_id_is_read() {
    let mut phone = scripted([&id_answer(-2, 0, 0, 0, b"Lumia")]);
    let id = phone.id().unwrap();
    assert_eq!(id.position, -2);
    assert_eq!(id.id.to_bytes()[1], 0x11);
    assert_eq!(id.device_unique_id, Guid::from_bytes([0x22; 16]));
    assert_eq!(id.friendly_name, "Lumia");
    assert!(!id.supports_fast_flash);
    assert!(!id.supports_compat_fast_flash);
    assert_eq!(id.client_version, 1);
    assert_eq!(written(phone), [[1]]);
}

#[test]
fn three_bytes_of_the_id_are_flags() {
    let parse = |fast, v2, compat| DeviceId::parse(&id_answer(0, fast, v2, compat, b"")).unwrap();

    let id = parse(1, 0, 0);
    assert!(id.supports_fast_flash && !id.supports_compat_fast_flash);
    // The compatible transfer is not looked at when the phone knows the fast one.
    let id = parse(2, 0, 1);
    assert!(id.supports_fast_flash && !id.supports_compat_fast_flash);
    let id = parse(0, 0, 1);
    assert!(!id.supports_fast_flash && id.supports_compat_fast_flash);
    // Only a one means the compatible transfer.
    assert!(!parse(0, 0, 2).supports_compat_fast_flash);

    assert_eq!(parse(0, 0, 0).client_version, 1);
    assert_eq!(parse(0, 1, 0).client_version, 2);
    assert_eq!(parse(0, 255, 0).client_version, 256);
}

#[test]
fn the_name_has_its_length_in_front() {
    let name = |bytes: &[u8]| {
        let mut answer = id_answer(0, 0, 0, 0, b"");
        answer.pop();
        answer.extend_from_slice(bytes);
        DeviceId::parse(&answer).map(|id| id.friendly_name)
    };

    assert_eq!(name(&[0]).unwrap(), "");
    assert_eq!(name(&[2, b'O', b'K', b'!']).unwrap(), "OK");
    // 200 bytes: the length takes two bytes.
    let mut long = vec![0xC8, 0x01];
    long.extend_from_slice(&[b'x'; 200]);
    assert_eq!(name(&long).unwrap(), "x".repeat(200));
    // The length may be written with more bytes than it needs.
    assert_eq!(name(&[0x81, 0x80, 0x80, 0x80, 0x00, b'a']).unwrap(), "a");

    assert_eq!(name(&[2, 0xC3, 0xA9]).unwrap(), "\u{E9}");
    // Bytes that are no UTF-8 are replaced, one mark for each broken piece.
    assert_eq!(name(&[3, b'a', 0xFF, b'b']).unwrap(), "a\u{FFFD}b");
    assert_eq!(name(&[4, 0xE2, 0x82, b'(', b')']).unwrap(), "\u{FFFD}()");
    // A character that is cut off at the end is replaced as well,
    assert_eq!(name(&[3, b'a', 0xE2, 0x82]).unwrap(), "a\u{FFFD}");
    let mut cut_off = vec![0x80, 0x01];
    cut_off.extend_from_slice(&[b'x'; 126]);
    cut_off.extend_from_slice(&[0xE2, 0x82]);
    assert_eq!(
        name(&cut_off).unwrap(),
        format!("{}\u{FFFD}", "x".repeat(126))
    );
    // but dropped in a name of more than 128 bytes.
    let mut cut_off = vec![0x81, 0x01];
    cut_off.extend_from_slice(&[b'x'; 127]);
    cut_off.extend_from_slice(&[0xE2, 0x82]);
    assert_eq!(name(&cut_off).unwrap(), "x".repeat(127));
    let mut broken = vec![0x81, 0x01];
    broken.extend_from_slice(&[b'x'; 128]);
    broken.push(0xFF);
    assert_eq!(
        name(&broken).unwrap(),
        format!("{}\u{FFFD}", "x".repeat(128))
    );

    assert!(matches!(name(&[]), Err(Error::BadAnswer)));
    assert!(matches!(name(&[3, b'a', b'b']), Err(Error::BadAnswer)));
    assert!(matches!(name(&[0x80]), Err(Error::BadAnswer)));
    // A fifth byte of the length that does not fit 32 bits, and a negative length.
    assert!(matches!(
        name(&[0x80, 0x80, 0x80, 0x80, 0x10]),
        Err(Error::BadAnswer)
    ));
    assert!(matches!(
        name(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]),
        Err(Error::BadAnswer)
    ));
}

#[test]
fn an_id_that_is_cut_off_is_an_error() {
    let whole = id_answer(0, 1, 0, 0, b"Lumia");
    for length in 0..whole.len() {
        let mut phone = scripted([&whole[..length]]);
        assert!(
            matches!(phone.id(), Err(Error::BadAnswer)),
            "{length} bytes"
        );
    }
    assert!(matches!(
        scripted([]).id(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn the_phone_is_asked_until_it_settles_and_the_answer_is_kept() {
    let plain = id_answer(0, 0, 0, 0, b"Plain");
    let mut phone = scripted([&plain, &plain, &fast_phone()]);
    assert!(phone.id_v2().unwrap().supports_fast_flash);
    // The second call asks nothing.
    assert_eq!(phone.id_v2().unwrap().friendly_name, "Fast");
    assert_eq!(written(phone), [[1], [1], [1]]);
}

#[test]
fn a_phone_that_never_settles_is_asked_a_thousand_times() {
    let plain = id_answer(0, 0, 0, 0, b"Plain");
    let mut transport = ScriptedTransport::default();
    for _ in 0..1001 {
        transport.answer(plain.clone());
    }
    let mut phone = SimpleIo::new(transport).unwrap();
    assert_eq!(phone.id_v2().unwrap().friendly_name, "Plain");
    let transport = phone.into_inner();
    assert_eq!(transport.written().len(), 1000);
    assert_eq!(transport.unread(), 1);
}

#[test]
fn an_id_that_does_not_come_is_not_kept() {
    let mut phone = scripted([]);
    assert!(matches!(
        phone.id_v2(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
    assert!(phone.id_v2().is_err());
    assert_eq!(written(phone), [[1], [1]]);
}

#[test]
fn commands_that_the_phone_acknowledges() {
    let mut good = scripted([&ACK, &ACK]);
    good.continue_boot().unwrap();
    good.enter_mass_storage().unwrap();
    assert_eq!(written(good), [[7], [11]]);

    assert!(matches!(
        scripted([&NACK]).continue_boot(),
        Err(Error::NotAcknowledged(4))
    ));
    assert!(matches!(
        scripted([&[6, 1, 2]]).enter_mass_storage(),
        Err(Error::NotAcknowledged(6))
    ));
    assert!(matches!(
        scripted([&[]]).continue_boot(),
        Err(Error::BadAnswer)
    ));
    assert!(matches!(
        scripted([]).enter_mass_storage(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn clearing_the_id_override_asks_for_the_id_again() {
    let mut phone = scripted([&compat_phone(), &ACK, &fast_phone()]);
    assert_eq!(phone.id_v2().unwrap().friendly_name, "Compat");
    phone.clear_id_override().unwrap();
    assert_eq!(phone.id_v2().unwrap().friendly_name, "Fast");
    assert_eq!(written(phone), [[1], [15], [1]]);

    // A phone that says no is not asked again.
    let mut refused = scripted([&compat_phone(), &NACK]);
    refused.id_v2().unwrap();
    assert!(matches!(
        refused.clear_id_override(),
        Err(Error::NotAcknowledged(4))
    ));
    assert_eq!(refused.id_v2().unwrap().friendly_name, "Compat");
    assert_eq!(written(refused), [[1], [15]]);
}

#[test]
fn ending_a_transfer_that_is_not_going_on_asks_only_for_the_id() {
    let mut phone = scripted([&fast_phone()]);
    assert!(phone.end_transfer().unwrap());
    assert_eq!(written(phone), [[1]]);
}

#[test]
fn ending_a_transfer_resets_it_and_reads_the_log_lines() {
    let busy = id_answer(4096, 1, 0, 0, b"Fast");
    let mut phone = scripted([
        &fast_phone(),
        &busy,
        &[5, b'l', b'o', b'g'],
        &[],
        &[5],
        &[6, 0, 0, 0, 1],
        &fast_phone(),
    ]);
    // A kept id is not trusted: the position is asked for again.
    phone.id_v2().unwrap();
    assert!(phone.end_transfer().unwrap());
    let transport = phone.into_inner();
    assert_eq!(transport.written(), [[1], [1], [8], [1]]);
    assert_eq!(transport.unread(), 0);
    // The empty transfer leaves the log byte in the buffer, and the loop goes on.
    let reads = transport
        .events()
        .iter()
        .filter(|event| matches!(event, Event::Read { max: 16376, .. }))
        .count();
    assert_eq!(reads, 4);
}

#[test]
fn ending_a_transfer_can_fail() {
    let busy = id_answer(4096, 1, 0, 0, b"Fast");

    // The phone reports an error and is still not at the start.
    assert!(!scripted([&busy, &[6], &busy]).end_transfer().unwrap());
    // The phone answers with something else.
    assert!(!scripted([&busy, &ACK]).end_transfer().unwrap());
    assert!(!scripted([&busy, &[]]).end_transfer().unwrap());
    // The phone says nothing.
    assert!(matches!(
        scripted([&busy, &[5]]).end_transfer(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
    assert!(matches!(
        scripted([&busy, &[6]]).end_transfer(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn commands_without_an_answer() {
    let mut phone = scripted([]);
    phone.flash_data_file().unwrap();
    phone.reboot().unwrap();
    phone.send_raw(&[1, 2, 3]).unwrap();
    assert_eq!(written(phone), [vec![9], vec![10], vec![1, 2, 3]]);
}

#[test]
fn raw_requests() {
    let mut phone = scripted([&[9, 8, 7], &[]]);
    assert_eq!(phone.execute_raw(&[22]).unwrap(), [9, 8, 7]);
    assert_eq!(phone.execute_raw(&[]).unwrap(), []);
    assert!(matches!(
        phone.execute_raw(&[1]),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
    let transport = phone.into_inner();
    assert!(transport.events().contains(&Event::Read {
        max: 0xF000,
        data: vec![9, 8, 7]
    }));

    let mut broken = ScriptedTransport::default();
    broken.disconnect_after_writes(0);
    let mut phone = SimpleIo::new(broken).unwrap();
    assert!(matches!(
        phone.execute_raw(&[1]),
        Err(Error::BadConnection(TransportError::Disconnected))
    ));
}

#[test]
fn the_geometry_of_the_disk() {
    let mut answer = 0x0010_0000u32.to_le_bytes().to_vec();
    answer.extend_from_slice(&512u32.to_le_bytes());
    answer.extend_from_slice(&0x03A3_DFFFu64.to_le_bytes());
    let mut good = scripted([&answer]);
    assert_eq!(
        good.read_disk_info().unwrap(),
        DiskInfo {
            transfer_size: 0x0010_0000,
            block_size: 512,
            last_block: 0x03A3_DFFF,
        }
    );
    assert_eq!(written(good), [[12]]);

    assert!(matches!(
        scripted([&answer[..15]]).read_disk_info(),
        Err(Error::BadAnswer)
    ));
    assert!(matches!(
        scripted([]).read_disk_info(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn the_disk_is_read_in_parts() {
    let data: Vec<u8> = (0..2500u32).map(|index| (index % 251) as u8).collect();
    let mut phone = scripted([&data[..1024], &data[1024..2048], &data[2048..]]);
    let mut buffer = vec![0u8; 2500];
    phone.read_disk(0x1_0000_0200, &mut buffer, 1024).unwrap();
    assert_eq!(buffer, data);

    let transport = phone.into_inner();
    let mut range = 0x1_0000_0200u64.to_le_bytes().to_vec();
    range.extend_from_slice(&2500u64.to_le_bytes());
    assert_eq!(transport.written(), [&[13][..], &range]);
    let sizes: Vec<usize> = transport
        .events()
        .iter()
        .filter_map(|event| match event {
            Event::Read { max, .. } => Some(*max),
            _ => None,
        })
        .collect();
    assert_eq!(sizes, [1024, 1024, 452]);
}

#[test]
fn phones_with_an_msm8960_send_an_empty_transfer_after_full_packets() {
    let id = id_answer(0, 1, 0, 0, b"Nokia.MSM8960.P4301.1.0");
    let data: Vec<u8> = (0..2500u32).map(|index| (index % 251) as u8).collect();
    let mut phone = scripted([
        &id,
        &data[..1024],
        &[],
        &data[1024..2048],
        &[],
        &data[2048..],
    ]);
    phone.id_v2().unwrap();
    let mut buffer = vec![0u8; 2500];
    phone.read_disk(0, &mut buffer, 1024).unwrap();
    assert_eq!(buffer, data);
    // The last part ends in the middle of a packet, so nothing follows it.
    assert_eq!(phone.into_inner().unread(), 0);

    // Without the empty transfer the next answer would be out of step.
    let mut silent = scripted([&id, &[0u8; 1024]]);
    silent.id_v2().unwrap();
    assert!(matches!(
        silent.read_disk(0, &mut [0u8; 1024], 1024),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn reading_nothing_from_the_disk_makes_no_read() {
    let mut phone = scripted([]);
    phone.read_disk(0, &mut [], 1024).unwrap();
    assert_eq!(written(phone), [vec![13], vec![0; 16]]);
}

#[test]
fn a_part_of_the_disk_that_is_short_is_an_error() {
    let mut short = scripted([&[0u8; 1024], &[0u8; 1000]]);
    let mut buffer = vec![0u8; 2500];
    assert!(matches!(
        short.read_disk(0, &mut buffer, 1024),
        Err(Error::BadAnswer)
    ));

    let mut silent = scripted([&[0u8; 1024]]);
    assert!(matches!(
        silent.read_disk(0, &mut buffer, 1024),
        Err(Error::BadConnection(TransportError::Timeout))
    ));

    let mut unasked = scripted([]);
    assert!(matches!(
        unasked.read_disk(0, &mut buffer, 0),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        unasked.write_disk(0, &buffer, 0),
        Err(Error::InvalidArgument(_))
    ));
    assert!(written(unasked).is_empty());
}

#[test]
fn full_packets_written_to_the_disk_are_followed_by_an_empty_transfer() {
    let data: Vec<u8> = (0..2560u32).map(|index| (index % 253) as u8).collect();
    let mut phone = scripted([&2560u64.to_le_bytes()]);
    phone.write_disk(512, &data, 1024).unwrap();

    let mut range = 512u64.to_le_bytes().to_vec();
    range.extend_from_slice(&2560u64.to_le_bytes());
    let transport = phone.into_inner();
    assert_eq!(
        transport.written(),
        [
            &[14][..],
            &range,
            &data[..1024],
            &[],
            &data[1024..2048],
            &[],
            // 512 bytes are full packets as well.
            &data[2048..],
            &[],
        ]
    );
    assert!(transport.events().contains(&Event::Read {
        max: 8,
        data: 2560u64.to_le_bytes().to_vec()
    }));
}

#[test]
fn other_sizes_written_to_the_disk_end_on_their_own() {
    let data = [0x5A; 1100];
    let mut phone = scripted([&1100u64.to_le_bytes()]);
    phone.write_disk(0, &data, 1000).unwrap();
    let written = written(phone);
    assert_eq!(written.len(), 4);
    assert_eq!(written[2].len(), 1000);
    assert_eq!(written[3].len(), 100);
}

#[test]
fn the_phone_says_how_much_it_wrote() {
    let data = [1u8; 100];
    assert!(matches!(
        scripted([&99u64.to_le_bytes()]).write_disk(0, &data, 1024),
        Err(Error::WriteIncomplete {
            expected: 100,
            reported: 99
        })
    ));
    assert!(matches!(
        scripted([&100u32.to_le_bytes()]).write_disk(0, &data, 1024),
        Err(Error::BadAnswer)
    ));
    assert!(matches!(
        scripted([]).write_disk(0, &data, 1024),
        Err(Error::BadConnection(TransportError::Timeout))
    ));

    // Nothing to write is still announced, and the phone confirms it.
    let mut nothing = scripted([&0u64.to_le_bytes()]);
    nothing.write_disk(0, &[], 1024).unwrap();
    assert_eq!(written(nothing), [vec![14], vec![0; 16]]);
}

#[test]
fn the_serial_number_is_sixteen_bytes() {
    let bytes: [u8; 16] = std::array::from_fn(|index| index as u8);
    let mut good = scripted([&bytes]);
    assert_eq!(
        good.serial_number().unwrap().to_string(),
        "03020100-0504-0706-0809-0a0b0c0d0e0f"
    );
    assert_eq!(written(good), [[17]]);

    assert!(matches!(
        scripted([&bytes[..15]]).serial_number(),
        Err(Error::BadAnswer)
    ));
    assert!(matches!(
        scripted([&[0u8; 17]]).serial_number(),
        Err(Error::BadAnswer)
    ));
}

#[test]
fn the_boot_mode_goes_out_with_the_name_of_its_profile() {
    let mut phone = scripted([&0u32.to_le_bytes()]);
    assert_eq!(phone.set_boot_mode(0x0102_0304, "Ab").unwrap(), 0);
    let written = written(phone);
    assert_eq!(written[0], [19]);
    assert_eq!(written[1].len(), 132);
    assert_eq!(written[1][..8], [4, 3, 2, 1, b'A', 0, b'b', 0]);
    assert!(written[1][8..].iter().all(|byte| *byte == 0));
}

#[test]
fn the_name_of_a_profile_has_at_most_63_units() {
    let mut phone = scripted([&0x8000_0015u32.to_le_bytes()]);
    assert!(matches!(
        phone.set_boot_mode(1, &"x".repeat(64)),
        Err(Error::InvalidArgument(_))
    ));
    // One character outside the basic plane is two units.
    assert!(matches!(
        phone.set_boot_mode(1, &"\u{1F600}".repeat(32)),
        Err(Error::InvalidArgument(_))
    ));
    assert_eq!(
        phone.set_boot_mode(1, &"x".repeat(63)).unwrap(),
        0x8000_0015
    );
    let written = written(phone);
    assert_eq!(written.len(), 2);
    assert_eq!(written[1][128..], [b'x', 0, 0, 0]);
}

#[test]
fn the_device_version_is_returned_as_it_came() {
    let mut phone = scripted([&[1, 0, 2, 0]]);
    assert_eq!(phone.device_version().unwrap(), [1, 0, 2, 0]);
    assert_eq!(written(phone), [[22]]);
}

#[test]
fn an_old_phone_is_not_asked_which_commands_it_knows() {
    let mut compat = scripted([&compat_phone()]);
    assert!(compat.is_command_available(SioOpcode::SetBootMode).unwrap());
    assert!(!compat.is_command_available(SioOpcode::FastFlash).unwrap());
    assert!(
        !compat
            .is_command_available(SioOpcode::QueryBitlockerState)
            .unwrap()
    );
    assert_eq!(written(compat), [[1]]);

    let mut fast = scripted([&fast_phone()]);
    assert!(
        fast.is_command_available(SioOpcode::QueryBitlockerState)
            .unwrap()
    );
    assert_eq!(written(fast), [[1]]);
}

#[test]
fn a_newer_phone_is_asked_which_commands_it_knows() {
    let mut phone = scripted([&v2_phone(), &[1], &[0], &[]]);
    assert!(
        phone
            .is_command_available(SioOpcode::GetUpdateLogs)
            .unwrap()
    );
    // Also for the commands that every phone knows.
    assert!(!phone.is_command_available(SioOpcode::Reboot).unwrap());
    assert!(matches!(
        phone.is_command_available(SioOpcode::Id),
        Err(Error::BadAnswer)
    ));
    assert!(matches!(
        phone.is_command_available(SioOpcode::Id),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
    assert_eq!(
        written(phone),
        [[1], [23], [24], [23], [10], [23], [1], [23], [1]]
    );
}

#[test]
fn the_logs_come_in_parts() {
    let logs: Vec<u8> = (0..300_000u32).map(|index| (index % 241) as u8).collect();
    let mut phone = scripted([&fast_phone(), &300_000i32.to_le_bytes(), &logs]);
    assert_eq!(phone.servicing_logs().unwrap(), logs);
    let transport = phone.into_inner();
    assert_eq!(transport.written(), [[1], [24]]);
    let sizes: Vec<(usize, usize)> = transport
        .events()
        .iter()
        .filter_map(|event| match event {
            Event::Read { max, data } => Some((*max, data.len())),
            _ => None,
        })
        .collect();
    assert_eq!(
        sizes[1..],
        [(4, 4), (262_144, 262_144), (262_144, 300_000 - 262_144)]
    );
}

#[test]
fn logs_of_no_bytes_are_still_read_once() {
    let mut empty = scripted([&fast_phone(), &0i32.to_le_bytes(), &[]]);
    assert!(empty.servicing_logs().unwrap().is_empty());
    assert_eq!(empty.into_inner().unread(), 0);

    let mut silent = scripted([&fast_phone(), &0i32.to_le_bytes()]);
    assert!(matches!(
        silent.servicing_logs(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}

#[test]
fn logs_that_do_not_match_their_length_are_an_error() {
    let mut longer = scripted([&fast_phone(), &10i32.to_le_bytes(), &[0; 11]]);
    assert!(matches!(longer.servicing_logs(), Err(Error::BadAnswer)));

    let mut negative = scripted([&fast_phone(), &(-1i32).to_le_bytes(), &[]]);
    assert!(matches!(negative.servicing_logs(), Err(Error::BadAnswer)));

    let mut shorter = scripted([&fast_phone(), &10i32.to_le_bytes(), &[0; 9]]);
    assert!(matches!(
        shorter.servicing_logs(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));

    let mut no_length = scripted([&fast_phone(), &[10, 0]]);
    assert!(matches!(no_length.servicing_logs(), Err(Error::BadAnswer)));
}

#[test]
fn a_command_that_the_phone_does_not_know_is_not_sent() {
    let mut old = scripted([&compat_phone()]);
    assert!(matches!(
        old.servicing_logs(),
        Err(Error::CommandNotAvailable(SioOpcode::GetUpdateLogs))
    ));
    assert!(matches!(
        old.device_unlock_id(),
        Err(Error::CommandNotAvailable(SioOpcode::QueryDeviceUnlockId))
    ));
    assert!(matches!(
        old.relock_device_unlock_id(),
        Err(Error::CommandNotAvailable(SioOpcode::RelockDeviceUnlockId))
    ));
    assert!(matches!(
        old.unlock_token_files(),
        Err(Error::CommandNotAvailable(SioOpcode::QueryUnlockTokenFiles))
    ));
    assert!(matches!(
        old.write_unlock_token_file(0, &[1]),
        Err(Error::CommandNotAvailable(SioOpcode::WriteUnlockTokenFile))
    ));
    assert!(matches!(
        old.bitlocker_state(),
        Err(Error::CommandNotAvailable(SioOpcode::QueryBitlockerState))
    ));
    assert_eq!(written(old), [[1]]);

    let mut newer = scripted([&v2_phone(), &[0]]);
    assert!(matches!(
        newer.bitlocker_state(),
        Err(Error::CommandNotAvailable(SioOpcode::QueryBitlockerState))
    ));
    assert_eq!(written(newer), [[1], [23], [29]]);
}

#[test]
fn the_unlock_ids_come_in_one_answer_or_in_pieces() {
    let mut answer = vec![0u8; 8];
    answer.extend_from_slice(&[0xAA; 32]);
    answer.extend_from_slice(&[0xBB; 16]);
    answer.extend_from_slice(&[0xCC; 16]);
    let expected = DeviceUnlockId {
        unlock_id: [0xAA; 32],
        oem_id: [0xBB; 16],
        platform_id: [0xCC; 16],
    };

    let mut whole = scripted([&fast_phone(), &answer]);
    assert_eq!(whole.device_unlock_id().unwrap(), expected);
    assert_eq!(written(whole), [[1], [25]]);

    let mut pieces = scripted([
        &fast_phone(),
        &answer[..4],
        &answer[4..8],
        &answer[8..40],
        &answer[40..56],
        &answer[56..],
    ]);
    assert_eq!(pieces.device_unlock_id().unwrap(), expected);

    let mut short = scripted([&fast_phone(), &answer[..71]]);
    assert!(matches!(short.device_unlock_id(), Err(Error::BadAnswer)));
}

#[test]
fn a_status_other_than_zero_is_an_error() {
    let failed = 0x8000_4005u32.to_le_bytes();
    let mut answer = failed.to_vec();
    answer.extend_from_slice(&[0; 68]);

    assert!(matches!(
        scripted([&fast_phone(), &answer]).device_unlock_id(),
        Err(Error::Status {
            status: -2_147_467_259,
            ..
        })
    ));
    assert!(matches!(
        scripted([&fast_phone(), &failed]).relock_device_unlock_id(),
        Err(Error::Status { .. })
    ));
    assert!(matches!(
        scripted([&fast_phone(), &answer[..24]]).unlock_token_files(),
        Err(Error::Status { .. })
    ));
    assert!(matches!(
        scripted([&fast_phone(), &failed]).write_unlock_token_file(1, &[1, 2]),
        Err(Error::Status { .. })
    ));
    assert!(matches!(
        scripted([&fast_phone(), &answer[..5]]).bitlocker_state(),
        Err(Error::Status { .. })
    ));
}

#[test]
fn the_boot_loader_is_locked_again() {
    let mut phone = scripted([&fast_phone(), &[0; 4]]);
    phone.relock_device_unlock_id().unwrap();
    assert_eq!(written(phone), [[1], [26]]);

    let mut short = scripted([&fast_phone(), &[0; 3]]);
    assert!(matches!(
        short.relock_device_unlock_id(),
        Err(Error::BadAnswer)
    ));
}

#[test]
fn the_unlock_token_files_are_bits() {
    let mut answer = vec![0u8; 8];
    let mut bitmap = [0u8; 16];
    bitmap[0] = 0b1000_0101;
    bitmap[1] = 0b0000_0010;
    bitmap[15] = 0b1000_0000;
    answer.extend_from_slice(&bitmap);
    let mut phone = scripted([&fast_phone(), &answer]);
    assert_eq!(phone.unlock_token_files().unwrap(), [0, 2, 7, 9, 127]);
    assert_eq!(written(phone), [[1], [27]]);

    let mut none = scripted([&fast_phone(), &[0; 24]]);
    assert!(none.unlock_token_files().unwrap().is_empty());
}

#[test]
fn an_unlock_token_file_is_written_in_four_transfers() {
    let mut phone = scripted([&fast_phone(), &[0; 4]]);
    phone.write_unlock_token_file(5, &[9, 8, 7]).unwrap();
    assert_eq!(
        written(phone),
        [
            vec![1],
            vec![28],
            vec![0, 0, 0, 0],
            vec![3, 0, 0, 0],
            vec![5, 0, 0, 0],
            vec![9, 8, 7],
        ]
    );
}

#[test]
fn an_unlock_token_file_has_limits() {
    let mut phone = scripted([&fast_phone(), &[0; 4], &[0; 4]]);
    assert!(matches!(
        phone.write_unlock_token_file(128, &[1]),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        phone.write_unlock_token_file(0, &vec![0; 1_048_577]),
        Err(Error::InvalidArgument(_))
    ));
    // Nothing was sent so far, not even the question for the id.
    phone
        .write_unlock_token_file(127, &vec![0; 1_048_576])
        .unwrap();
    // An empty file is an empty transfer.
    phone.write_unlock_token_file(0, &[]).unwrap();
    let written = written(phone);
    assert_eq!(written.len(), 11);
    assert_eq!(written[0], [1]);
    assert_eq!(written[3], [0, 0, 0x10, 0]);
    assert_eq!(written[5].len(), 1_048_576);
    assert!(written[10].is_empty());
}

#[test]
fn the_bitlocker_state_is_one_byte_after_the_status() {
    let mut on = scripted([&fast_phone(), &[0, 0, 0, 0, 1]]);
    assert!(on.bitlocker_state().unwrap());
    assert_eq!(written(on), [[1], [29]]);

    let mut off = scripted([&fast_phone(), &[0; 4], &[0]]);
    assert!(!off.bitlocker_state().unwrap());

    let mut no_flag = scripted([&fast_phone(), &[0; 4], &[]]);
    assert!(matches!(no_flag.bitlocker_state(), Err(Error::BadAnswer)));

    let mut silent = scripted([&fast_phone(), &[0; 4]]);
    assert!(matches!(
        silent.bitlocker_state(),
        Err(Error::BadConnection(TransportError::Timeout))
    ));
}
