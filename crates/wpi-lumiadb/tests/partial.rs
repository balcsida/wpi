//! Reading a file on the loopback server by position, and partial FFU
//! downloads.
//!
//! The partial download of a real image runs when `WPI_TEST_FFU` names a
//! complete FFU image; it is served from disk and only read. When
//! `WPI_TEST_FFU_REFERENCE` names the partial FFU that the original made of
//! the same image, the result has to be the same bytes.

mod support;

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use support::{Content, Fault, Server, Target, pattern};
use wpi_ffu::Ffu;
use wpi_lumiadb::Error;
use wpi_lumiadb::download;
use wpi_lumiadb::http::UreqClient;
use wpi_lumiadb::partial;
use wpi_lumiadb::remote::{BLOCK_SIZE, BLOCKS_PER_REQUEST, RemoteFile};

#[test]
fn reads_by_position_and_fetches_each_block_once() {
    let server = Server::start();
    let data = pattern((20 * BLOCK_SIZE + 777) as usize);
    server.add_bytes("file.bin", data.clone());
    let client = UreqClient::new();
    let remote = RemoteFile::open(&client, &server.url("file.bin"), None).unwrap();
    assert_eq!(remote.len(), data.len() as u64);

    // Blocks that follow each other go into requests of up to eight.
    remote.fetch(&[(0, 10 * BLOCK_SIZE)], None).unwrap();
    assert_eq!(remote.requests(), 2);
    let ranges: Vec<_> = server.requests().iter().filter_map(|r| r.range).collect();
    assert!(ranges.contains(&(0, Some(BLOCKS_PER_REQUEST * BLOCK_SIZE - 1))));
    assert!(ranges.contains(&(8 * BLOCK_SIZE, Some(10 * BLOCK_SIZE - 1))));

    // What is there is not fetched again; the short last block is.
    let start = BLOCK_SIZE - 3;
    assert_eq!(
        remote.read(start, 10).unwrap(),
        data[start as usize..start as usize + 10]
    );
    assert_eq!(remote.requests(), 2);
    let end = data.len() as u64;
    assert_eq!(remote.read(end - 5, 5).unwrap(), data[data.len() - 5..]);
    assert_eq!(remote.requests(), 3);
    assert!(remote.read(end - 5, 6).is_err());

    let mut stream = remote.stream();
    stream.seek(SeekFrom::Start(9 * BLOCK_SIZE + 1)).unwrap();
    let mut buf = vec![0u8; 2 * BLOCK_SIZE as usize];
    stream.read_exact(&mut buf).unwrap();
    let from = (9 * BLOCK_SIZE + 1) as usize;
    assert!(buf == data[from..from + buf.len()]);
    assert_eq!(stream.seek(SeekFrom::End(0)).unwrap(), end);
    assert_eq!(stream.read(&mut buf).unwrap(), 0);
    assert_eq!(
        remote.bytes_fetched(),
        server.body_bytes(),
        "every byte that was sent was kept"
    );
}

#[test]
fn a_cut_off_request_goes_on_and_a_wrong_range_is_refused() {
    let server = Server::start();
    let data = pattern((3 * BLOCK_SIZE) as usize);
    server.add_bytes("file.bin", data.clone());
    let client = UreqClient::new();
    let remote = RemoteFile::open(&client, &server.url("file.bin"), None).unwrap();

    server.fault(Target::AnyGet, Fault::CutAfter(1000));
    assert!(remote.read(0, 3 * BLOCK_SIZE).unwrap() == data);
    let ranges: Vec<_> = server.requests().iter().filter_map(|r| r.range).collect();
    assert_eq!(
        ranges,
        [
            (0, Some(3 * BLOCK_SIZE - 1)),
            (1000, Some(3 * BLOCK_SIZE - 1))
        ]
    );

    let other = RemoteFile::open(&client, &server.url("file.bin"), None).unwrap();
    for _ in 0..4 {
        server.fault(Target::AnyGet, Fault::Full);
    }
    let error = other.read(0, 10).unwrap_err();
    assert!(
        matches!(error, Error::WrongRange { status: 200 }),
        "{error}"
    );
    assert_eq!(server.faults_left(), 0);

    let error = RemoteFile::open(&client, &server.url("missing.bin"), None).unwrap_err();
    assert!(error.is_not_found(), "{error}");
}

#[test]
fn a_file_that_is_not_an_ffu_is_not_downloaded_in_part() {
    let server = Server::start();
    server.add_bytes("RM-0001/x.ffu", pattern(6 * BLOCK_SIZE as usize));
    let client = UreqClient::new();
    let folder = tempfile::tempdir().unwrap();
    let error = partial::download(
        &client,
        &server.url("RM-0001/x.ffu"),
        folder.path(),
        None,
        None,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Ffu(wpi_ffu::Error::NotAnFfu)),
        "{error}"
    );
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    assert_eq!(
        partial::target_path("https://h/RM-1077/a.b.ffu", folder.path()).unwrap(),
        folder.path().join("a.b.ffupart")
    );
}

fn test_ffu() -> Option<PathBuf> {
    match std::env::var_os("WPI_TEST_FFU") {
        Some(path) => Some(PathBuf::from(path)),
        None => {
            eprintln!("WPI_TEST_FFU is not set; skipping the test with a real FFU image");
            None
        }
    }
}

#[test]
fn downloads_the_needed_part_of_a_real_image() {
    let Some(complete) = test_ffu() else {
        return;
    };
    let name = complete.file_name().unwrap().to_str().unwrap().to_owned();
    let size = std::fs::metadata(&complete).unwrap().len();
    let server = Server::start();
    server.add(&format!("RM-0000/{name}"), Content::File(complete.clone()));
    let url = server.url(&format!("RM-0000/{name}"));
    let client = UreqClient::new();
    let folder = tempfile::tempdir().unwrap();

    let last = std::sync::Mutex::new((0, 0));
    let progress = |done: u64, total: u64| *last.lock().unwrap() = (done, total);
    let done = partial::download(&client, &url, folder.path(), Some(&progress), None).unwrap();
    assert!(!done.reused);
    assert_eq!(done.complete_size, size);
    let (reported, total) = *last.lock().unwrap();
    assert_eq!((reported, total), (done.kept, done.kept));
    let sent = server.body_bytes();
    eprintln!(
        "kept {} MB of {} MB; {} MB sent in {} requests",
        done.kept >> 20,
        size >> 20,
        sent >> 20,
        done.requests
    );
    assert!(
        sent < size / 20,
        "far less than the whole file is sent: {sent}"
    );
    assert_eq!(done.fetched, sent);

    let mut original = Ffu::open(&complete).unwrap();
    let mut partial_ffu = Ffu::open(&done.path).unwrap();
    assert!(partial_ffu.is_partial());
    assert!(!original.is_partial());
    assert_eq!(partial_ffu.total_size(), size);
    assert_eq!(partial_ffu.platform_id(), original.platform_id());
    assert_eq!(
        partial_ffu.os_version().unwrap(),
        original.os_version().unwrap()
    );
    assert_eq!(
        partial_ffu.firmware_version().unwrap(),
        original.firmware_version().unwrap()
    );
    assert!(matches!(
        partial_ffu.get_partition("MainOS"),
        Err(wpi_ffu::Error::PartialImage)
    ));

    if let Some(reference) = std::env::var_os("WPI_TEST_FFU_REFERENCE") {
        assert!(
            std::fs::read(&done.path).unwrap() == std::fs::read(reference).unwrap(),
            "the same bytes as the partial FFU of the original"
        );
    }

    // There already: taken as it is.
    server.clear_requests();
    let again = partial::download(&client, &url, folder.path(), None, None).unwrap();
    assert!(again.reused);
    assert_eq!(again.path, done.path);
    assert!(server.requests().is_empty());

    // A byte that arrives wrong is found by the hashes. The end of the
    // store header is padding that only the hash covers.
    let elsewhere = tempfile::tempdir().unwrap();
    server.corrupt_at(original.header_size() - 1);
    let error = partial::download(&client, &url, elsewhere.path(), None, None).unwrap_err();
    assert!(
        matches!(&error, Error::Damaged { file } if *file == name),
        "{error}"
    );
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
}

#[test]
fn a_real_image_checks_out_against_its_own_hashes() {
    let Some(complete) = test_ffu() else {
        return;
    };
    assert!(download::verify_ffu(&complete, None, None).unwrap());
}
