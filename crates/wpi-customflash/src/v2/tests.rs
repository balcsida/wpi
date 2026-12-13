use wpi_bytes::le;

use super::*;
use crate::payload::{FlashPart, payloads_for};

const CHUNK: u32 = 0x4000;

/// A reference FFU of one chunk per header. `catalog_size` takes room from
/// the hash table, so that a small value leaves room for many hashes.
fn reference(catalog_size: u32) -> ReferenceFfu {
    let mut security = vec![0u8; CHUNK as usize];
    le::write_u32(&mut security, 0, 0x20).unwrap();
    security[4..16].copy_from_slice(b"SignedImage ");
    le::write_u32(&mut security, 0x10, CHUNK / 1024).unwrap();
    le::write_u32(&mut security, 0x18, catalog_size).unwrap();
    le::write_u32(&mut security, 0x1C, 0x60).unwrap();
    for (i, byte) in security.iter_mut().enumerate().skip(0x20) {
        *byte = (i % 251) as u8;
    }
    let mut image = vec![0u8; CHUNK as usize];
    image[4..16].copy_from_slice(b"ImageFlash  ");
    let mut store = vec![0x5Au8; CHUNK as usize];
    le::write_u32(&mut store, 0, 0).unwrap();
    le::write_u32(&mut store, 0xD0, 1).unwrap();
    le::write_u32(&mut store, 0xD4, 0x10).unwrap();
    ReferenceFfu {
        chunk_size: CHUNK,
        security_header: security,
        image_header: image,
        store_header: store,
        total_chunk_count: 3,
        file_len: 6 * u64::from(CHUNK),
        is_partial: false,
        boot_manager_size: 0x30000,
    }
}

fn info(write_buffer_size: u32, minor: u8) -> PhoneFlashInfo {
    PhoneFlashInfo {
        platform_id: "Nokia.TEST.P0000".into(),
        write_buffer_size,
        emmc_size_in_sectors: 0x100000,
        flash_app_protocol_version_major: 2,
        flash_app_protocol_version_minor: minor,
        secure_ffu_supported_protocol_mask: 0x1F,
        uefi_secure_boot_enabled: false,
        is_bootloader_secure: false,
    }
}

fn data(chunks: u32) -> Vec<u8> {
    (0..chunks as usize * CHUNK as usize)
        .map(|i| ((i / CHUNK as usize) as u8).wrapping_mul(17) ^ (i as u8))
        .collect()
}

fn gpt_chunk() -> Vec<u8> {
    (0..CHUNK as usize).map(|i| (i * 7) as u8).collect()
}

fn sends(phase: &Phase) -> Vec<&Command> {
    phase
        .steps
        .iter()
        .filter_map(|step| match step {
            Step::Send(command) => Some(command),
            Step::FlashStarted => None,
        })
        .collect()
}

#[test]
fn limits_follow_the_boot_manager() {
    let ffu = reference(0x100);
    let limits = SearchLimits::new(&ffu, false);
    assert_eq!(limits.estimated_gap_fill, 0x18000);
    assert_eq!(limits.maximum_gap_fill, 0x60000);
    assert_eq!(limits.maximum_attempts, 100);
    let experimental = SearchLimits::new(&ffu, true);
    assert_eq!(experimental.maximum_gap_fill, 0xC0000);
    assert_eq!(experimental.maximum_attempts, (0x30 + 1) * 8);
}

#[test]
fn search_order_without_a_profile() {
    let ffu = reference(0x100);
    let mut search = ProfileSearch::new(&ffu, false, false, None);
    let mut seen = Vec::new();
    loop {
        let settings = search.begin_attempt();
        assert!(settings.scanning);
        assert_eq!(
            settings.exploit_header_allocation_size,
            settings.gap_fill + CHUNK
        );
        seen.push((
            settings.gap_fill >> 12,
            settings.assume_image_header_falls_in_gap,
            settings.allocate_async_buffers,
        ));
        if search.finish_attempt(AttemptOutcome::Failed) == NextStep::GiveUp {
            break;
        }
    }
    let round: Vec<u32> = vec![
        0x18, 0x1C, 0x14, 0x20, 0x10, 0x24, 0x0C, 0x28, 0x08, 0x2C, 0x04, 0x30, 0x00, 0x34, 0x38,
        0x3C, 0x40, 0x44, 0x48, 0x4C, 0x50, 0x54, 0x58, 0x5C, 0x60,
    ];
    assert_eq!(seen.len(), 4 * round.len());
    for (i, &(fill, assume, async_buffers)) in seen.iter().enumerate() {
        assert_eq!(fill, round[i % round.len()], "attempt {}", i + 1);
        let expected = match i / round.len() {
            0 => (true, true),
            1 => (false, true),
            2 => (true, false),
            _ => (false, false),
        };
        assert_eq!((assume, async_buffers), expected, "attempt {}", i + 1);
    }
}

#[test]
fn a_failed_profile_starts_the_search_over() {
    let ffu = reference(0x100);
    let profile = FlashProfile {
        fill_size: 0x8000,
        header_size: 0x20000,
        assume_image_header_falls_in_gap: false,
        allocate_async_buffers_on_phone: false,
    };
    let mut search = ProfileSearch::new(&ffu, false, true, Some(profile));
    let first = search.begin_attempt();
    assert!(!first.scanning);
    assert_eq!(first.gap_fill, 0x8000);
    assert_eq!(first.exploit_header_allocation_size, 0x20000);
    assert!(!first.assume_image_header_falls_in_gap);
    assert!(!first.allocate_async_buffers);
    assert_eq!(first.input_timeout_ms, DEFAULT_TRANSFER_TIMEOUT_MS);
    // Even when only the initialisation failed.
    assert_eq!(
        search.finish_attempt(AttemptOutcome::InitFailed),
        NextStep::Retry
    );
    assert_eq!(search.profile(), None);
    let second = search.begin_attempt();
    assert!(second.scanning);
    assert_eq!(second.gap_fill, 0x18000);
    assert_eq!(second.exploit_header_allocation_size, 0x1C000);
    assert!(second.assume_image_header_falls_in_gap);
    assert!(second.allocate_async_buffers);
}

#[test]
fn init_failures_retry_the_same_candidate_with_longer_waits() {
    let ffu = reference(0x100);
    let mut search = ProfileSearch::new(&ffu, false, false, None);
    let first = search.begin_attempt();
    assert_eq!(first.input_timeout_ms, 10000);
    assert_eq!(first.delay_before_start_async.as_millis(), 250);
    search.finish_attempt(AttemptOutcome::InitFailed);
    let second = search.begin_attempt();
    assert_eq!(second.gap_fill, first.gap_fill);
    assert_eq!(second.delay_before_start_async.as_millis(), 400);
    assert_eq!(second.delay_before_end_async.as_millis(), 200);
    search.finish_attempt(AttemptOutcome::InitFailed);
    let third = search.begin_attempt();
    assert_eq!(third.gap_fill, first.gap_fill);
    assert_eq!(third.delay_before_start_async.as_millis(), 550);
    search.finish_attempt(AttemptOutcome::InitFailed);
    let fourth = search.begin_attempt();
    assert_eq!(fourth.gap_fill, 0x1C000);
    assert_eq!(fourth.delay_before_start_async.as_millis(), 250);
}

#[test]
fn experimental_tries_every_candidate_with_backup_buffers() {
    let ffu = reference(0x100);
    let mut search = ProfileSearch::new(&ffu, true, false, None);
    let fills: Vec<(u32, bool)> = (0..4)
        .map(|_| {
            let settings = search.begin_attempt();
            search.finish_attempt(AttemptOutcome::Failed);
            (settings.gap_fill, settings.allocate_backup_buffers)
        })
        .collect();
    assert_eq!(
        fills,
        vec![
            (0x18000, false),
            (0x18000, true),
            (0x1C000, false),
            (0x1C000, true)
        ]
    );
}

#[test]
fn success_and_abort_end_the_search() {
    let ffu = reference(0x100);
    let mut search = ProfileSearch::new(&ffu, false, false, None);
    search.begin_attempt();
    assert_eq!(
        search.finish_attempt(AttemptOutcome::Succeeded),
        NextStep::Done
    );
    assert_eq!(
        search.finish_attempt(AttemptOutcome::Aborted),
        NextStep::GiveUp
    );
}

fn settings(gap_fill: u32, assume: bool) -> AttemptSettings {
    let ffu = reference(0x100);
    let mut search = ProfileSearch::new(
        &ffu,
        false,
        false,
        Some(FlashProfile {
            fill_size: gap_fill,
            header_size: gap_fill + CHUNK,
            assume_image_header_falls_in_gap: assume,
            allocate_async_buffers_on_phone: true,
        }),
    );
    search.begin_attempt()
}

#[test]
fn one_phase_with_bulk_payloads() {
    let ffu = reference(0x100);
    let bytes = data(5);
    let parts = [FlashPart::new(0x40, &bytes)];
    let payloads = payloads_for(&parts, CHUNK);
    let gpt = gpt_chunk();
    let phone = info(2 * CHUNK, 41);
    let input = OlderInput {
        ffu: &ffu,
        gpt_chunk: &gpt,
        payloads: &payloads,
        info: &phone,
        perform_full_flash_first: false,
        skip_write: false,
        clear_flashing_status_at_end: true,
        show_progress: true,
    };
    let settings = settings(0x18000, true);
    let mut attempt = ExploitAttempt::new(input, &settings).unwrap();
    let phase = attempt.phase().unwrap();
    assert_eq!(phase.end, PhaseEnd::Finished);
    assert_eq!(phase.payload_count, 5);
    let commands = sends(&phase);

    let options = flash_options::SKIP_SIGNATURE_CHECK;
    assert_eq!(
        commands[0],
        &Command::SendFfuHeaderV2 {
            total_header_length: 0x18000,
            offset: 0,
            data: vec![0; 0x1000],
            options
        }
    );
    assert_eq!(
        commands[1],
        &Command::SendFfuHeaderV1 {
            header: ffu.ffu_header(),
            options
        }
    );
    assert_eq!(
        commands[2],
        &Command::SendFfuHeaderV2 {
            total_header_length: 0x1C000,
            offset: 0,
            data: vec![0; 0x1000],
            options
        }
    );

    // The exploit header is the memory from one page into the exploit
    // allocation up to the end of the security header allocation.
    let memory = attempt.memory();
    let (security, image, store, partial) = attempt.allocations();
    assert!(image.is_none());
    let partial = *memory.allocation(partial);
    let security = *memory.allocation(security);
    let store = *memory.allocation(store);
    let mut exploit = Vec::new();
    let mut index = 3;
    while let Command::SendFfuHeaderV2 {
        total_header_length,
        offset,
        data,
        ..
    } = commands[index]
    {
        assert_eq!(*offset as usize, 0x1000 + exploit.len());
        assert!(data.len() <= 2 * CHUNK as usize);
        assert_eq!(*total_header_length, offset + data.len() as u32 + 1);
        exploit.extend_from_slice(data);
        index += 1;
    }
    let from = partial.content_start as usize + 0x1000;
    assert_eq!(exploit, &memory.buffer()[from..=security.tail_end as usize]);
    assert_eq!(
        attempt.last_header_v2_size(),
        0x1000 + exploit.len() as u32 + 1
    );

    // The headers in memory: two descriptors more than the payloads would
    // need is wrong; one for the partition table plus one per payload.
    let store_content = &memory.buffer()[store.content_start as usize..];
    assert_eq!(le::read_u32(store_content, 0xD0).unwrap(), 6);
    assert_eq!(le::read_u32(store_content, 0xD4).unwrap(), 0x10 + 5 * 0x10);
    assert_eq!(le::read_u32(store_content, 0xE8).unwrap(), 1);
    assert_eq!(le::read_u32(store_content, 0xEC).unwrap(), 0);
    assert_eq!(le::read_u32(store_content, 0xF8).unwrap(), 1);
    assert_eq!(le::read_u32(store_content, 0xF8 + 0x0C).unwrap(), 0);
    // The first payload goes to chunk 0x40 * 0x200 / 0x4000 = 2.
    assert_eq!(le::read_u32(store_content, 0x108 + 0x0C).unwrap(), 2);
    let security_content = &memory.buffer()[security.content_start as usize..];
    assert_eq!(
        le::read_u32(security_content, 0x1C).unwrap(),
        0x40 + 6 * 0x20
    );
    let hash_at = 0x20 + 0x100 + 0x40;
    assert_eq!(
        &security_content[hash_at..hash_at + 0x20],
        Sha256::digest(&gpt).as_slice()
    );
    assert_eq!(
        &security_content[hash_at + 0x20..hash_at + 0x40],
        &payloads[0].chunk_hashes[0]
    );

    // The partition table chunk alone, then two chunks per payload.
    assert_eq!(
        commands[index],
        &Command::SendFfuPayloadV1 {
            data: PayloadData::Bytes(gpt.clone()),
            progress: 0,
            chunks_done: 1
        }
    );
    assert_eq!(
        phase
            .steps
            .iter()
            .filter(|s| **s == Step::FlashStarted)
            .count(),
        1
    );
    let payload_sends: Vec<(usize, i32, u32)> = commands[index + 1..]
        .iter()
        .map(|command| match command {
            Command::SendFfuPayloadV2 {
                data,
                progress,
                chunks_done,
            } => (data.len() / CHUNK as usize, *progress, *chunks_done),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(payload_sends, vec![(2, 40, 3), (2, 80, 5), (1, 100, 6)]);
    let Command::SendFfuPayloadV2 { data: first, .. } = commands[index + 1] else {
        unreachable!()
    };
    assert_eq!(
        first.assemble(&parts).unwrap(),
        &bytes[..2 * CHUNK as usize]
    );
    assert!(attempt.phase().is_err());
}

#[test]
fn older_flash_apps_get_one_chunk_per_v1_payload() {
    let ffu = reference(0x100);
    let bytes = data(3);
    let parts = [FlashPart::new(0, &bytes)];
    let payloads = payloads_for(&parts, CHUNK);
    let gpt = gpt_chunk();
    let phone = info(0x100000, 34);
    let input = OlderInput {
        ffu: &ffu,
        gpt_chunk: &gpt,
        payloads: &payloads,
        info: &phone,
        perform_full_flash_first: false,
        skip_write: true,
        clear_flashing_status_at_end: false,
        show_progress: false,
    };
    let mut attempt = ExploitAttempt::new(input, &settings(0x800, false)).unwrap();
    let phase = attempt.phase().unwrap();
    let commands = sends(&phase);
    // No gap fill for a fill of a page or less.
    assert!(matches!(
        commands[0],
        Command::SendFfuHeaderV1 { options: 9, .. }
    ));
    let payload_commands: Vec<_> = commands
        .iter()
        .filter(|command| {
            matches!(
                command,
                Command::SendFfuPayloadV1 { .. } | Command::SendFfuPayloadV2 { .. }
            )
        })
        .collect();
    assert_eq!(payload_commands.len(), 4);
    assert!(payload_commands.iter().all(|command| matches!(
        command,
        Command::SendFfuPayloadV1 { progress: 0, data, .. } if data.len() == CHUNK as usize
    )));
    // The image header is modelled in memory between the other two.
    let (security, image, store, _) = attempt.allocations();
    let memory = attempt.memory();
    let image = memory.allocation(image.unwrap());
    assert!(memory.allocation(store).total_start < image.total_start);
    assert!(image.total_start < memory.allocation(security).total_start);
    // The flashing status must stay: one descriptor more than is sent.
    let store_content = &memory.buffer()[memory.allocation(store).content_start as usize..];
    assert_eq!(le::read_u32(store_content, 0xD0).unwrap(), 5);

    let hard_exit = attempt.hard_exit().unwrap();
    assert!(matches!(hard_exit[0], Command::SendFfuHeaderV1 { .. }));
    assert_eq!(
        le::read_u32(
            attempt.memory().buffer(),
            attempt.memory().allocation(security).head_start as usize + 4
        )
        .unwrap(),
        0
    );
    assert!(attempt.hard_exit().is_err());
}

#[test]
fn full_headers_split_the_flash_into_phases() {
    // Room for 13 hashes: 0x4000 - (0x20 + 0x3E00) - 2 * 0x20 = 0x1A0.
    let ffu = reference(0x3E00);
    let bytes = data(30);
    let parts = [FlashPart::new(0, &bytes)];
    let payloads = payloads_for(&parts, CHUNK);
    let gpt = gpt_chunk();
    let phone = info(4 * CHUNK, 41);
    let input = OlderInput {
        ffu: &ffu,
        gpt_chunk: &gpt,
        payloads: &payloads,
        info: &phone,
        perform_full_flash_first: false,
        skip_write: false,
        clear_flashing_status_at_end: true,
        show_progress: true,
    };
    let mut attempt = ExploitAttempt::new(input, &settings(0x18000, true)).unwrap();

    let first = attempt.phase().unwrap();
    assert_eq!(
        (first.index, first.first_payload, first.payload_count),
        (0, 0, 12)
    );
    assert_eq!(first.end, PhaseEnd::MorePhases);
    let last_size = attempt.last_header_v2_size();

    let second = attempt.phase().unwrap();
    assert_eq!(
        (second.index, second.first_payload, second.payload_count),
        (1, 12, 13)
    );
    let commands = sends(&second);
    // A phase after the first resets the header buffer of the flash app first.
    assert_eq!(
        commands[0],
        &Command::SendFfuHeaderV2 {
            total_header_length: last_size + 1,
            offset: 0,
            data: vec![0],
            options: flash_options::SKIP_SIGNATURE_CHECK
        }
    );
    assert!(!second.steps.contains(&Step::FlashStarted));
    // In later phases every payload goes alone.
    let payload_lengths: Vec<usize> = commands
        .iter()
        .filter_map(|command| match command {
            Command::SendFfuPayloadV2 { data, .. } => Some(data.len()),
            _ => None,
        })
        .collect();
    assert_eq!(payload_lengths, vec![CHUNK as usize; 13]);

    let third = attempt.phase().unwrap();
    assert_eq!((third.first_payload, third.payload_count), (25, 5));
    assert_eq!(third.end, PhaseEnd::Finished);
    let Some(Command::SendFfuPayloadV2 {
        progress,
        chunks_done,
        ..
    }) = sends(&third).last().copied()
    else {
        panic!("no payload")
    };
    assert_eq!((*progress, *chunks_done), (100, 31));
}

#[test]
fn a_phase_without_room_fails_instead_of_looping() {
    // Room for one hash only, which the partition table chunk takes.
    let ffu = reference(0x3F80);
    let bytes = data(2);
    let parts = [FlashPart::new(0, &bytes)];
    let payloads = payloads_for(&parts, CHUNK);
    let gpt = gpt_chunk();
    let phone = info(CHUNK, 41);
    let input = OlderInput {
        ffu: &ffu,
        gpt_chunk: &gpt,
        payloads: &payloads,
        info: &phone,
        perform_full_flash_first: false,
        skip_write: false,
        clear_flashing_status_at_end: true,
        show_progress: true,
    };
    let mut attempt = ExploitAttempt::new(input, &settings(0x18000, true)).unwrap();
    // 0x4000 - (0x20 + 0x3F80) - 0x40 = 0x20: the partition table chunk and
    // nothing else.
    let first = attempt.phase().unwrap();
    assert_eq!(
        (first.payload_count, first.end.clone()),
        (0, PhaseEnd::MorePhases)
    );
    // Without the partition table chunk there is room for one payload.
    let second = attempt.phase().unwrap();
    assert_eq!(second.payload_count, 1);

    // Room for half a hash: no phase can take a payload.
    let ffu = reference(0x3F90);
    let input = OlderInput { ffu: &ffu, ..input };
    let mut attempt = ExploitAttempt::new(input, &settings(0x18000, true)).unwrap();
    assert_eq!(attempt.phase().unwrap().end, PhaseEnd::MorePhases);
    let stuck = attempt.phase().unwrap();
    assert_eq!(stuck.end, PhaseEnd::Fails(Error::NoRoomForPayload(0)));
    assert!(!stuck.steps.is_empty());
    assert!(attempt.phase().is_err());
}

#[test]
fn full_flash_sends_the_image_in_write_buffer_pieces() {
    let ffu = reference(0x100);
    let gpt = gpt_chunk();
    let phone = info(2 * CHUNK, 41);
    let input = OlderInput {
        ffu: &ffu,
        gpt_chunk: &gpt,
        payloads: &[],
        info: &phone,
        perform_full_flash_first: true,
        skip_write: false,
        clear_flashing_status_at_end: true,
        show_progress: true,
    };
    let mut attempt = ExploitAttempt::new(input, &settings(0x18000, true)).unwrap();
    let phase = attempt.phase().unwrap();
    let full: Vec<(u64, u32, i32)> = sends(&phase)
        .iter()
        .filter_map(|command| match command {
            Command::SendFullFlashPayload {
                file_offset,
                length,
                progress,
            } => Some((*file_offset, *length, *progress)),
            _ => None,
        })
        .collect();
    // Three chunks after three chunks of headers; progress counts one ahead.
    assert_eq!(full, vec![(0xC000, 0x8000, 100), (0x14000, 0x4000, 133)]);
    // The descriptors and hashes go after those of the image.
    let memory = attempt.memory();
    let (_, _, store, _) = attempt.allocations();
    let store_content = &memory.buffer()[memory.allocation(store).content_start as usize..];
    assert_eq!(le::read_u32(store_content, 0xD0).unwrap(), 2);
    assert_eq!(le::read_u32(store_content, 0xD4).unwrap(), 0x20);
    assert_eq!(le::read_u32(store_content, 0xF8 + 0x10).unwrap(), 1);
}

#[test]
fn checks_of_reference_and_phone() {
    let mut ffu = reference(0x100);
    assert_eq!(check_reference(&ffu, true), Ok(()));
    ffu.is_partial = true;
    assert_eq!(check_reference(&ffu, false), Ok(()));
    assert_eq!(check_reference(&ffu, true), Err(Error::PartialFfu));
    le::write_u32(&mut ffu.store_header, 0, 1).unwrap();
    assert_eq!(check_reference(&ffu, false), Err(Error::NotFullFlash(1)));
    let mut phone = info(CHUNK, 41);
    assert_eq!(check_phone(&phone), Ok(()));
    phone.flash_app_protocol_version_major = 1;
    assert_eq!(check_phone(&phone), Err(Error::FlashProtocolTooOld(1)));
    phone.secure_ffu_supported_protocol_mask = 3;
    assert_eq!(check_phone(&phone), Err(Error::ProtocolSyncV2NotSupported));
    assert_eq!(options(true, &phone), 9);
    phone.is_bootloader_secure = true;
    assert_eq!(options(false, &phone), 0);
}
