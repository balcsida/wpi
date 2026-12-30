//! What Windows does with the volumes of a disk that is written, on a virtual
//! disk that the test makes. Run it as administrator:
//!
//! `cargo test --locked -p wpi-storage --test windows_volumes -- --ignored --nocapture`

#![cfg(windows)]

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wpi_storage::{Access, Candidate, DiskOpener, Error, SECTOR_SIZE, SectorDisk, SystemDisks};

/// The volumes of the virtual disk, each mounted in a folder of its name.
const VOLUMES: [&str; 2] = ["fat", "ntfs"];

/// The virtual disk. It is detached when this is dropped, before its folder
/// is deleted.
struct VirtualDisk(tempfile::TempDir);

impl VirtualDisk {
    fn new() -> Self {
        // First, so that a failure of the steps below detaches the disk too.
        let disk = VirtualDisk(tempfile::tempdir().unwrap());
        for volume in VOLUMES {
            fs::create_dir(disk.folder(volume)).unwrap();
        }
        let script = format!(
            "create vdisk file=\"{image}\" maximum=200 type=expandable\n\
             select vdisk file=\"{image}\"\n\
             attach vdisk\n\
             convert gpt\n\
             create partition primary size=64\n\
             format quick fs=fat\n\
             assign mount=\"{fat}\"\n\
             create partition primary\n\
             format quick fs=ntfs\n\
             assign mount=\"{ntfs}\"\n",
            image = disk.image().display(),
            fat = disk.folder("fat").display(),
            ntfs = disk.folder("ntfs").display(),
        );
        said(&disk.diskpart(&script));
        disk
    }

    fn image(&self) -> PathBuf {
        self.0.path().join("disk.vhd")
    }

    fn folder(&self, volume: &str) -> PathBuf {
        self.0.path().join(volume)
    }

    /// Runs a script, which ends at its first command that fails.
    fn diskpart(&self, script: &str) -> Output {
        let file = self.0.path().join("diskpart.txt");
        fs::write(&file, script).unwrap();
        Command::new("diskpart")
            .arg("/s")
            .arg(file)
            .output()
            .unwrap()
    }

    /// The physical drive of the image. Windows is asked with the path of the
    /// image; `detail vdisk` of diskpart answers in the language of Windows.
    fn physical_drive(&self) -> PathBuf {
        let output = Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg("(Get-DiskImage -ImagePath $env:WPI_TEST_IMAGE).DevicePath")
            .env("WPI_TEST_IMAGE", self.image())
            .output()
            .unwrap();
        let path = said(&output).trim().to_owned();
        assert!(path.starts_with(r"\\.\PhysicalDrive"), "{path:?}");
        path.into()
    }
}

impl Drop for VirtualDisk {
    fn drop(&mut self) {
        let image = self.image();
        if !image.exists() {
            return;
        }
        let script = format!("select vdisk file=\"{}\"\ndetach vdisk\n", image.display());
        let output = self.diskpart(&script);
        println!("{}", String::from_utf8_lossy(&output.stdout));
    }
}

/// The output of a program that has to succeed.
fn said(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}{errors}");
    text
}

/// The content of a file of 32 sectors, each different from all others.
fn content(name: &str) -> Vec<u8> {
    (0..32)
        .flat_map(|sector| {
            let mut bytes = format!("wpi {name} {sector} ").into_bytes();
            bytes.resize(SECTOR_SIZE, b'.');
            bytes
        })
        .collect()
}

/// Where `content` is on the disk. Nothing is written to a disk on which the
/// file of the test is not found.
fn sector_of(disk: &mut impl SectorDisk, content: &[u8]) -> u64 {
    const STEP: u64 = 0x800;
    let mut buffer = vec![0u8; STEP as usize * SECTOR_SIZE];
    // The image has 200 MiB.
    for first_sector in (0..200 * STEP).step_by(STEP as usize) {
        disk.read_sectors(first_sector, &mut buffer).unwrap();
        let found = buffer
            .chunks(SECTOR_SIZE)
            .position(|sector| sector == &content[..SECTOR_SIZE]);
        if let Some(index) = found {
            let start = first_sector + index as u64;
            let mut whole = vec![0u8; content.len()];
            disk.read_sectors(start, &mut whole).unwrap();
            assert!(whole == content, "the file is in pieces");
            return start;
        }
    }
    panic!("the file is not on the disk");
}

fn write_through(path: &Path, content: &[u8]) {
    let mut file = File::create(path).unwrap();
    file.write_all(content).unwrap();
    file.sync_all().unwrap();
}

#[test]
#[ignore = "needs Windows and an administrator, and makes a virtual disk"]
fn mounted_volumes_are_written_only_while_they_are_locked() {
    let disk = VirtualDisk::new();
    let opener = SystemDisks::new();
    let candidate = Candidate::new(disk.physical_drive());
    println!("The virtual disk is {}", candidate.path.display());

    let files = VOLUMES.map(|volume| disk.folder(volume).join("file.bin"));
    let mut reader = opener.open(&candidate, Access::Read).unwrap();
    let places = [0, 1].map(|index| {
        let old = content(&format!("old {}", VOLUMES[index]));
        write_through(&files[index], &old);
        sector_of(&mut reader, &old)
    });
    drop(reader);

    let mut raw = opener.open(&candidate, Access::ReadWrite).unwrap();
    for place in places {
        let error = raw.write_sectors(place, &content("refused")).unwrap_err();
        assert!(
            matches!(&error, Error::Io { source, .. } if source.raw_os_error() == Some(5)),
            "{error}"
        );
    }
    drop(raw);

    for (name, in_use) in [("free", false), ("in use", true)] {
        let new = content(name);
        let users = in_use.then(|| files.each_ref().map(|file| File::open(file).unwrap()));

        let mut raw = opener.open(&candidate, Access::ReadWrite).unwrap();
        opener.lock_volumes(&mut raw).unwrap();
        for (file, place) in files.iter().zip(places) {
            // A program that comes by must not get the volume mounted again.
            assert!(fs::read(file).is_err(), "{name}: {}", file.display());
            raw.write_sectors(place, &new).unwrap();
        }
        raw.flush().unwrap();
        drop(raw);
        drop(users);

        for file in &files {
            assert!(fs::read(file).unwrap() == new, "{name}: {}", file.display());
            write_through(&file.with_file_name(name), &new);
        }
        println!("{name}: written and mounted again");
    }
}
