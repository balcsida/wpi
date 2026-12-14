//! The real client against a server on the loopback: complete downloads,
//! resuming, faults, and the requests themselves.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use support::{Fault, Server, Target, pattern};
use wpi_lumiadb::Error;
use wpi_lumiadb::catalog::USER_AGENT;
use wpi_lumiadb::download::{
    self, MAP_EXTENSION, Options, Outcome, PART_EXTENSION, Phase, SEGMENT_SIZE,
};
use wpi_lumiadb::http::{self, Limits, UreqClient};
use wpi_lumiadb::remote::RemoteFile;

/// A file of three segments, the last one short.
fn three_segments() -> Vec<u8> {
    pattern((2 * SEGMENT_SIZE + 12_345) as usize)
}

fn gets(server: &Server) -> Vec<(u64, Option<u64>)> {
    let mut ranges: Vec<_> = server
        .requests()
        .iter()
        .filter(|r| r.method == "GET")
        .filter_map(|r| r.range)
        .collect();
    ranges.sort();
    ranges
}

#[test]
fn downloads_in_segments_and_sends_the_user_agent() {
    let server = Server::start();
    let data = three_segments();
    server.add_bytes("RM-0001/big.bin", data.clone());
    let folder = tempfile::tempdir().unwrap();
    let client = UreqClient::new();

    let reports = std::sync::Mutex::new(Vec::new());
    let progress = |phase: Phase, done: u64, total: u64| {
        reports.lock().unwrap().push((phase, done, total));
    };
    let options = Options {
        progress: Some(&progress),
        ..Options::default()
    };
    let outcome = download::download(
        &client,
        &server.url("RM-0001/big.bin"),
        folder.path(),
        &options,
    )
    .unwrap();
    let Outcome::Completed(path) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(path, folder.path().join("big.bin"));
    assert!(std::fs::read(&path).unwrap() == data);
    assert!(
        !folder
            .path()
            .join(format!("big.bin{PART_EXTENSION}"))
            .exists()
    );
    assert!(
        !folder
            .path()
            .join(format!("big.bin{PART_EXTENSION}{MAP_EXTENSION}"))
            .exists()
    );

    let size = data.len() as u64;
    assert_eq!(
        gets(&server),
        [
            (0, Some(SEGMENT_SIZE - 1)),
            (SEGMENT_SIZE, Some(2 * SEGMENT_SIZE - 1)),
            (2 * SEGMENT_SIZE, Some(size - 1)),
        ]
    );
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "HEAD").count(), 1);
    for request in &requests {
        assert_eq!(request.user_agent.as_deref(), Some(USER_AGENT));
    }
    let reports = reports.into_inner().unwrap();
    assert_eq!(reports.first(), Some(&(Phase::Downloading, 0, size)));
    assert_eq!(reports.last(), Some(&(Phase::Downloading, size, size)));

    // Done is done: nothing more is asked of the server.
    server.clear_requests();
    let again = download::download(
        &client,
        &server.url("RM-0001/big.bin"),
        folder.path(),
        &Options::default(),
    )
    .unwrap();
    assert!(matches!(again, Outcome::Completed(_)));
    assert!(server.requests().is_empty());
}

#[test]
fn a_failed_segment_is_the_only_one_fetched_again() {
    let server = Server::start();
    let data = three_segments();
    server.add_bytes("f.bin", data.clone());
    let folder = tempfile::tempdir().unwrap();
    let client = UreqClient::new();
    let url = server.url("f.bin");

    // The middle segment fails six times in a row: once more than it is
    // tried again. The first one is cut off once and goes on where it was.
    for _ in 0..6 {
        server.fault(Target::RangeFrom(SEGMENT_SIZE), Fault::Status(500));
    }
    server.fault(Target::RangeFrom(0), Fault::CutAfter(100_000));
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    let Outcome::Failed(error) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        matches!(error, Error::WrongRange { status: 500 }),
        "{error}"
    );
    assert_eq!(server.faults_left(), 0);
    assert!(gets(&server).contains(&(100_000, Some(SEGMENT_SIZE - 1))));

    let part = folder.path().join(format!("f.bin{PART_EXTENSION}"));
    let map = folder
        .path()
        .join(format!("f.bin{PART_EXTENSION}{MAP_EXTENSION}"));
    assert_eq!(std::fs::metadata(&part).unwrap().len(), data.len() as u64);
    let listed = std::fs::read_to_string(&map).unwrap();
    assert!(
        listed.contains("\n0;\n") && listed.contains("\n2;\n"),
        "{listed}"
    );
    assert!(!listed.contains("\n1;\n"), "{listed}");

    server.clear_requests();
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
    assert_eq!(gets(&server), [(SEGMENT_SIZE, Some(2 * SEGMENT_SIZE - 1))]);
    assert!(std::fs::read(folder.path().join("f.bin")).unwrap() == data);
    assert!(!map.exists());
}

#[test]
fn a_stopped_download_goes_on_where_it_stopped() {
    let server = Server::start();
    let data = three_segments();
    server.add_bytes("s.bin", data.clone());
    let folder = tempfile::tempdir().unwrap();
    let client = UreqClient::new();
    let url = server.url("s.bin");

    // The last segment is asked to wait; the stop comes once the other two
    // are listed in the map.
    server.fault(Target::RangeFrom(2 * SEGMENT_SIZE), Fault::RetryAfter(30));
    let cancel = AtomicBool::new(false);
    let map = folder
        .path()
        .join(format!("s.bin{PART_EXTENSION}{MAP_EXTENSION}"));
    let started = Instant::now();
    let error = std::thread::scope(|scope| {
        scope.spawn(|| {
            while started.elapsed() < Duration::from_secs(25) {
                let listed = std::fs::read_to_string(&map).unwrap_or_default();
                if listed.contains("\n0;\n") && listed.contains("\n1;\n") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            cancel.store(true, Ordering::SeqCst);
        });
        let options = Options {
            cancel: Some(&cancel),
            ..Options::default()
        };
        download::download(&client, &url, folder.path(), &options).unwrap_err()
    });
    assert!(matches!(error, Error::Cancelled), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "the wait was cut short"
    );
    assert!(
        folder
            .path()
            .join(format!("s.bin{PART_EXTENSION}"))
            .exists()
    );
    assert!(!folder.path().join("s.bin").exists());

    server.clear_requests();
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
    assert!(std::fs::read(folder.path().join("s.bin")).unwrap() == data);
    assert_eq!(
        gets(&server),
        [(2 * SEGMENT_SIZE, Some(data.len() as u64 - 1))]
    );
}

#[test]
fn a_range_that_was_not_asked_for_is_refused() {
    let server = Server::start();
    let data = pattern(300_000);
    server.add_bytes("r.bin", data.clone());
    let client = UreqClient::new();
    let url = server.url("r.bin");

    // A whole file instead of the range is not taken, but tried again.
    let folder = tempfile::tempdir().unwrap();
    server.fault(Target::AnyGet, Fault::Full);
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
    assert!(std::fs::read(folder.path().join("r.bin")).unwrap() == data);
    assert_eq!(gets(&server), [(0, Some(299_999)), (0, Some(299_999))]);

    // A range that starts elsewhere, every time.
    let folder = tempfile::tempdir().unwrap();
    for _ in 0..6 {
        server.fault(Target::AnyGet, Fault::ShiftRange(1));
    }
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    let Outcome::Failed(error) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        matches!(error, Error::WrongRange { status: 206 }),
        "{error}"
    );
    assert!(!folder.path().join("r.bin").exists());
}

#[test]
fn a_file_that_is_not_there_has_expired() {
    let server = Server::start();
    let client = UreqClient::new();
    let folder = tempfile::tempdir().unwrap();
    let outcome = download::download(
        &client,
        &server.url("missing.ffu"),
        folder.path(),
        &Options::default(),
    )
    .unwrap();
    assert!(matches!(outcome, Outcome::Expired), "{outcome:?}");

    // Also when it goes away during the download.
    server.add_bytes("gone.bin", pattern(1000));
    server.fault(Target::AnyGet, Fault::Status(404));
    let outcome = download::download(
        &client,
        &server.url("gone.bin"),
        folder.path(),
        &Options::default(),
    )
    .unwrap();
    assert!(matches!(outcome, Outcome::Expired), "{outcome:?}");
}

#[test]
fn retry_after_is_waited_for() {
    let server = Server::start();
    server.add_bytes("database.json", b"[]".to_vec());
    let client = UreqClient::new();
    let url = server.url("database.json");

    server.fault(Target::AnyGet, Fault::RetryAfter(1));
    let started = Instant::now();
    let text = http::get_text(
        &client,
        &url,
        Limits::whole(Duration::from_secs(60)),
        100,
        None,
    )
    .unwrap();
    assert_eq!(text, "[]");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(server.requests().len(), 2);

    // Not longer than the cap, and not more than twice.
    server.clear_requests();
    server.fault(Target::AnyGet, Fault::RetryAfter(3600));
    let error = http::get_text(&client, &url, Limits::default(), 100, None).unwrap_err();
    assert!(
        matches!(error, Error::Status { status: 503, .. }),
        "{error}"
    );
    assert_eq!(server.requests().len(), 1);

    server.clear_requests();
    for _ in 0..3 {
        server.fault(Target::AnyHead, Fault::RetryAfter(0));
    }
    let head = http::head(&client, &url, Limits::default(), None).unwrap();
    assert_eq!(head.status, 503);
    assert_eq!(server.requests().len(), 3);

    // A segment that is asked to wait gets it after the wait.
    let folder = tempfile::tempdir().unwrap();
    server.fault(Target::AnyGet, Fault::RetryAfter(1));
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
}

#[test]
fn a_server_without_ranges_gets_the_file_front_to_back() {
    let server = Server::start();
    server.without_ranges();
    let data = pattern(500_000);
    server.add_bytes("whole.bin", data.clone());
    let client = UreqClient::new();
    let folder = tempfile::tempdir().unwrap();
    let url = server.url("whole.bin");

    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
    assert!(std::fs::read(folder.path().join("whole.bin")).unwrap() == data);
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        (requests[1].method.as_str(), requests[1].range),
        ("GET", None)
    );

    // A partial download needs ranges.
    let error = RemoteFile::open(&client, &url, None).unwrap_err();
    assert!(matches!(error, Error::RangesNotSupported), "{error}");
}

#[test]
fn an_ffu_that_does_not_check_out_is_damaged() {
    let server = Server::start();
    server.add_bytes("not-an-image.ffu", pattern(100_000));
    let client = UreqClient::new();
    let folder = tempfile::tempdir().unwrap();
    let error = download::download(
        &client,
        &server.url("not-an-image.ffu"),
        folder.path(),
        &Options::default(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, Error::Damaged { file } if file == "not-an-image.ffu"),
        "{error}"
    );
    // It all goes, so that the next attempt starts over.
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);

    // Without the check it is taken.
    let options = Options {
        verify_ffu: false,
        ..Options::default()
    };
    let outcome = download::download(
        &client,
        &server.url("not-an-image.ffu"),
        folder.path(),
        &options,
    )
    .unwrap();
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
}

#[test]
fn the_catalog_comes_over_the_client() {
    let server = Server::start();
    server.add_bytes(
        "database.json",
        br#"[{"hardwareModel":"RM-0001","firmwares":[{"ffuFilename":"a.ffu","firmware":"1"}]}]"#
            .to_vec(),
    );
    let hosts = wpi_lumiadb::catalog::Hosts {
        catalog: server.url("database.json"),
        download: server.base().to_owned(),
        mirror: server.url("mirror/"),
    };
    let client = UreqClient::new();
    let cache = wpi_lumiadb::catalog::CatalogCache::new();
    let devices = cache.get(&client, &hosts).unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(
        hosts
            .ffu_url(&devices[0], &devices[0].firmwares[0])
            .unwrap(),
        server.url("RM-0001/a.ffu")
    );
    // Asked for once.
    cache.get(&client, &hosts).unwrap();
    assert_eq!(server.requests().len(), 1);

    let missing = wpi_lumiadb::catalog::Hosts {
        catalog: server.url("nothing.json"),
        ..hosts
    };
    assert!(
        wpi_lumiadb::catalog::fetch_catalog(&client, &missing)
            .unwrap_err()
            .is_not_found()
    );
}

#[test]
fn an_unreachable_server_is_reported() {
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}/x.bin");
    let client = UreqClient::new();
    let error = http::head(&client, &url, Limits::whole(Duration::from_secs(5)), None).unwrap_err();
    assert!(matches!(error, Error::Unreachable { .. }), "{error}");
    let folder = tempfile::tempdir().unwrap();
    let outcome = download::download(&client, &url, folder.path(), &Options::default()).unwrap();
    assert!(
        matches!(outcome, Outcome::Failed(Error::Unreachable { .. })),
        "{outcome:?}"
    );
}
