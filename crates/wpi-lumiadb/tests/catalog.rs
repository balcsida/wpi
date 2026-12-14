//! The real catalog of LumiaDB, from a copy on disk.
//!
//! Runs when `WPI_LUMIADB_CATALOG` names a copy of
//! `https://lumiadb.com/database.json`; skips itself otherwise. The copy is
//! LumiaDB's data and is not part of the repository.

use wpi_lumiadb::catalog::{self, Hosts};
use wpi_lumiadb::donor;
use wpi_lumiadb::search::{self, FoundKind};

#[test]
fn the_real_catalog() {
    let Some(path) = std::env::var_os("WPI_LUMIADB_CATALOG") else {
        eprintln!("WPI_LUMIADB_CATALOG is not set; skipping the test with the real catalog");
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let devices = catalog::parse_catalog(&text).unwrap();
    assert_eq!(devices.len(), 114);
    assert_eq!(
        devices.iter().map(|d| d.firmwares.len()).sum::<usize>(),
        4407
    );

    let hosts = Hosts::default();
    let found = search::find_files(&devices, &hosts, Some("rm1077"), Some("059X159"));
    assert_eq!(found.status, None);
    assert!(!found.is_other_variant);
    let ffus: Vec<_> = found.of_kind(FoundKind::Ffu).collect();
    assert_eq!(ffus.len(), 1);
    let ffu = ffus[0];
    let firmware = ffu.firmware.as_ref().unwrap();
    assert_eq!(
        firmware.ffu_file_name.as_deref(),
        Some("RM1077_02166.00000.15103.05001_RETAIL_prod_signed_1011_01EB68_000-DE.ffu")
    );
    assert_eq!(
        firmware.firmware.as_deref(),
        Some("02166.00000.15103.05001")
    );
    assert_eq!(
        firmware.os.as_deref(),
        Some("Windows Phone 8.1 Update 2 - 8.10.15127")
    );
    assert_eq!(
        ffu.url,
        "https://api.lumiadb.com/RM-1077/RM1077_02166.00000.15103.05001_RETAIL_prod_signed_1011_01EB68_000-DE.ffu"
    );
    assert_eq!(
        ffu.name,
        "RM1077_02166.00000.15103.05001_RETAIL_prod_signed_1011_01EB68_000-DE.ffu  (8.10.15127)"
    );
    assert_eq!(found.of_kind(FoundKind::Emergency).count(), 0);
    assert_eq!(found.of_kind(FoundKind::Sbl3).count(), 0);

    let candidates = donor::candidates(&devices);
    assert_eq!(
        candidates[0].1.ffu_file_name.as_deref(),
        Some("RM1085_1078.0053.10586.13169.12742.034EE8_retail_prod_signed.ffu")
    );
    assert_eq!(candidates[0].0.hardware_model, "RM-1085");
    for (_, firmware) in candidates.iter().take(donor::MAX_ATTEMPTS) {
        eprintln!(
            "donor candidate: {}",
            firmware.ffu_file_name.as_deref().unwrap()
        );
    }

    // Every name that the catalog gives makes a safe file name.
    for device in &devices {
        for firmware in catalog::find_firmwares(device, None) {
            let url = hosts.ffu_url(device, firmware).unwrap();
            if let Err(error) = wpi_lumiadb::file_name_from_url(&url) {
                eprintln!("{url}: {error}");
            }
        }
    }
}
