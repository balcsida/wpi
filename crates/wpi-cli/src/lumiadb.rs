//! Downloads from LumiaDB (<https://lumiadb.com>), which keeps the Lumia
//! firmware that Microsoft no longer hosts.
//!
//! The help text of the original lists `-DownloadFFU`, `-DownloadEmergency`
//! and `-DownloadAll`, each also by product type and by product code, but
//! its command line does not carry them out; its downloads screen does.
//! These commands do what that screen does, with its texts, and take the
//! names of the help text as aliases. The variants by operator code are not
//! ported: the LumiaDB catalog has no operator field.
//!
//! Files go to the download folder of the settings, in a folder named after
//! the product type, as in the original; `--folder` names another folder.
//! A complete download that is stopped (Ctrl+C) keeps its part file and the
//! map of what is there, and the same command goes on from there.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use wpi_lumiadb::catalog::{self, Device, Hosts};
use wpi_lumiadb::download::{self, Options, Outcome, Phase};
use wpi_lumiadb::http::{self, HttpClient, Limits, UreqClient};
use wpi_lumiadb::search::{self, FoundFile, FoundKind, Search};
use wpi_lumiadb::{donor, partial, store};
use wpi_repo::settings::FileSettings;
use wpi_repo::{Locations, Repository};

use crate::CliResult;
use crate::phone::{self, PhoneArgs};

const DOWNLOAD_HELP: &str = "Without --product-type and --product-code they are read from the phone that is plugged in. \
Files go to the download folder of the settings (on Windows C:\\ProgramData\\WPinternals\\Repository unless another \
was chosen), in a folder named after the product type. A complete download that is stopped, also with Ctrl+C, \
goes on where it stopped when the command is run again.";

const DONOR_HELP: &str = "No phone is needed. Up to 5 images are tried, the most likely first, each from the \
LumiaDB mirror first and from its download host when the mirror does not have it. An image whose OS version does \
not fit is deleted again. The one that fits goes to the download folder of the settings (on Windows \
C:\\ProgramData\\WPinternals\\Repository unless another was chosen), in a folder named after its product type.";

/// Which phone the files are for.
#[derive(clap::Args)]
pub(crate) struct Which {
    /// Product type of the phone, such as RM-1085
    #[arg(long, value_name = "TYPE")]
    product_type: Option<String>,
    /// Product code of the phone, such as 059X4T0
    #[arg(long, value_name = "CODE")]
    product_code: Option<String>,
    #[command(flatten)]
    phone: PhoneArgs,
}

/// The commands of this module.
#[derive(clap::Subcommand)]
pub(crate) enum LumiaDbCommand {
    /// List what LumiaDB has for a phone type: FFU images newest first, the emergency files and the
    /// engineering SBL3
    #[command(name = "lumiadb-search", after_help = DOWNLOAD_HELP)]
    LumiaDbSearch {
        #[command(flatten)]
        which: Which,
    },

    /// Download the newest FFU image for the product code, or the one named, from LumiaDB and add
    /// it to the repository
    #[command(
        name = "download-ffu",
        aliases = ["downloadffu", "downloadffubyproducttype", "downloadffubyproductcode"],
        after_help = DOWNLOAD_HELP
    )]
    DownloadFfu {
        #[command(flatten)]
        which: Which,
        /// The FFU image to download, by its file name as lumiadb-search lists it
        #[arg(long, value_name = "NAME")]
        file: Option<String>,
        /// Only the part that unlocking and mass storage mode need (about 20 to 30 MB instead of
        /// 2 GB), stored as a partial FFU. It cannot be flashed as a whole
        #[arg(long)]
        partial: bool,
        /// Folder to save to, instead of the download folder
        #[arg(long, value_name = "DIR")]
        folder: Option<PathBuf>,
    },

    /// Download the emergency files of a phone type from LumiaDB, unpack them and add them to the
    /// repository
    #[command(
        name = "download-emergency",
        aliases = ["downloademergency", "downloademergencybyproducttype"],
        after_help = DOWNLOAD_HELP
    )]
    DownloadEmergency {
        /// Product type of the phone, such as RM-1085
        #[arg(long, value_name = "TYPE")]
        product_type: Option<String>,
        #[command(flatten)]
        phone: PhoneArgs,
        /// Folder to save to, instead of the download folder
        #[arg(long, value_name = "DIR")]
        folder: Option<PathBuf>,
    },

    /// Download the emergency files and, with a product code, the newest FFU image for it, and
    /// add them to the repository
    #[command(
        name = "download-all",
        aliases = ["downloadall", "downloadallbyproducttype", "downloadallbyproductcode"],
        after_help = DOWNLOAD_HELP
    )]
    DownloadAll {
        #[command(flatten)]
        which: Which,
        /// Of the FFU image only the part that unlocking and mass storage mode need
        #[arg(long)]
        partial: bool,
        /// Folder to save to, instead of the download folder
        #[arg(long, value_name = "DIR")]
        folder: Option<PathBuf>,
    },

    /// Find an FFU image with an OS version that the unlock patches take, download the part of it
    /// that the unlock needs and add it to the repository. It can be for another phone type
    #[command(name = "download-donor-ffu", after_help = DONOR_HELP)]
    DownloadDonorFfu {
        /// Download folder to use instead of the one of the settings; a folder per product type
        /// is made in it
        #[arg(long, value_name = "DIR")]
        folder: Option<PathBuf>,
    },
}

/// What every command needs.
struct Context {
    client: UreqClient,
    hosts: Hosts,
    locations: Locations,
}

impl Context {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Context {
            client: UreqClient::new(),
            hosts: Hosts::default(),
            locations: Locations::find()?,
        })
    }

    fn catalog(&self) -> Result<Vec<Device>, Box<dyn std::error::Error>> {
        println!("Searching LumiaDB...");
        catalog::fetch_catalog(&self.client, &self.hosts)
            .map_err(|error| search::unreachable_text(&error).into())
    }

    /// The download folder of the settings.
    fn download_folder(&self) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let settings = FileSettings::new(&self.locations.settings_file);
        Ok(store::download_folder(&settings, &self.locations)?)
    }

    /// `folder`, or the folder of the product type in the download folder.
    fn folder(
        &self,
        folder: Option<PathBuf>,
        product_type: &str,
    ) -> Result<PathBuf, Box<dyn std::error::Error>> {
        match folder {
            Some(folder) => Ok(folder),
            None => Ok(store::product_folder(
                &self.download_folder()?,
                product_type,
            )?),
        }
    }

    fn repository(&self) -> Result<Repository, Box<dyn std::error::Error>> {
        Ok(Repository::open(&self.locations.config_file)?)
    }
}

/// The product type and code that were given, or those of the phone.
fn identify(
    product_type: Option<String>,
    product_code: Option<String>,
    phone_args: &PhoneArgs,
) -> Result<(Option<String>, Option<String>), Box<dyn std::error::Error>> {
    if product_type.is_some() || product_code.is_some() {
        return Ok((product_type, product_code));
    }
    println!("Reading the product type and the product code from the phone...");
    let (product_type, product_code) = phone::product_of_phone(phone_args)?;
    println!(
        "Product type: {}, product code: {}",
        product_type.as_deref().unwrap_or("unknown"),
        product_code.as_deref().unwrap_or("unknown")
    );
    Ok((product_type, product_code))
}

/// The product type that was given, or the one whose packages have the
/// product code.
fn product_type_of(
    devices: &[Device],
    product_type: Option<String>,
    product_code: Option<&str>,
) -> Option<String> {
    product_type.or_else(|| {
        product_code
            .and_then(|code| catalog::find_device_by_product_code(devices, code))
            .map(|device| device.hardware_model.clone())
    })
}

/// A size as the list of the original shows it.
fn size_text(size: u64) -> String {
    if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{} KB", (size as f64 / 1024.0).round_ties_even())
    } else {
        format!("{} MB", (size as f64 / 1024.0 / 1024.0).round_ties_even())
    }
}

fn megabytes(bytes: u64) -> u64 {
    bytes / 1024 / 1024
}

/// Shows the progress of one download on one line.
struct Meter {
    label: String,
    last: Mutex<Option<(u64, u64)>>,
}

impl Meter {
    fn new(label: impl Into<String>) -> Self {
        Meter {
            label: label.into(),
            last: Mutex::new(None),
        }
    }

    fn show(&self, verb: &str, done: u64, total: u64) {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let shown = (megabytes(done), megabytes(total));
        if *last == Some(shown) {
            return;
        }
        *last = Some(shown);
        let percent = (done * 100).checked_div(total).unwrap_or(0);
        if total > 0 {
            print!(
                "\r{verb} {}: {} of {} MB ({percent}%)   ",
                self.label, shown.0, shown.1
            );
        } else {
            print!("\r{verb} {}: {} MB   ", self.label, shown.0);
        }
        // Nothing can be done about a console that does not take output.
        let _ = std::io::stdout().flush();
    }

    fn end(&self) {
        let shown = self
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if shown.is_some() {
            println!();
        }
    }
}

/// Downloads a complete file. Returns its path.
fn download_complete(
    client: &dyn HttpClient,
    url: &str,
    folder: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let name = wpi_lumiadb::file_name_from_url(url)?;
    println!("Downloading {name} to {}", folder.display());
    let meter = Meter::new(&name);
    let progress = |phase: Phase, done: u64, total: u64| {
        let verb = match phase {
            Phase::Downloading => "Downloading",
            Phase::Verifying => "Checking",
        };
        meter.show(verb, done, total);
    };
    let options = Options {
        progress: Some(&progress),
        ..Options::default()
    };
    let outcome = download::download(client, url, folder, &options);
    meter.end();
    match outcome? {
        Outcome::Completed(path) => Ok(path),
        Outcome::Expired => Err(download::expired_text(&name).into()),
        Outcome::Failed(error) => Err(format!("{} ({error})", download::failed_text(&name)).into()),
    }
}

/// Downloads an FFU image, complete or in part, and adds it to the
/// repository.
fn download_ffu_file(context: &Context, url: &str, folder: &Path, partial: bool) -> CliResult {
    let path = if partial {
        let name = wpi_lumiadb::file_name_from_url(url)?;
        println!(
            "Downloading the needed part of {name} to {}",
            folder.display()
        );
        let meter = Meter::new(&name);
        let progress =
            |done: u64, total: u64| meter.show("Downloading the needed part of", done, total);
        let result = partial::download(&context.client, url, folder, Some(&progress), None);
        meter.end();
        let done = result.map_err(|error| {
            format!("Error: The needed part of \"{name}\" could not be downloaded. {error}")
        })?;
        if done.reused {
            println!("The partial FFU is there already: {}", done.path.display());
        } else {
            println!(
                "Downloaded {} MB of {} MB in {} requests: {}",
                megabytes(done.kept),
                megabytes(done.complete_size),
                done.requests,
                done.path.display()
            );
        }
        done.path
    } else {
        download_complete(&context.client, url, folder)?
    };

    let mut repository = context.repository()?;
    match store::ffu_downloaded(&mut repository, &path) {
        Ok(text) => {
            println!("{text}");
            Ok(())
        }
        Err(error) => {
            println!("{}", store::ffu_not_added_text(&path));
            Err(error.into())
        }
    }
}

/// Downloads the emergency zip, unpacks it and imports its folder.
fn download_emergency_file(context: &Context, url: &str, folder: &Path) -> CliResult {
    let zip = download_complete(&context.client, url, folder)?;
    let mut repository = context.repository()?;
    match store::emergency_downloaded(&mut repository, &zip) {
        Ok(import) => {
            for line in import.messages() {
                println!("{line}");
            }
            println!("{import}");
            Ok(())
        }
        Err(error) => {
            println!("{}", store::EMERGENCY_UNPACK_FAILED_TEXT);
            Err(error.into())
        }
    }
}

/// Saves the engineering SBL3. There is no repository for it.
fn download_sbl3_file(context: &Context, url: &str, folder: &Path) -> CliResult {
    let path = download_complete(&context.client, url, folder)?;
    println!("{}", store::sbl3_downloaded_text(&path));
    Ok(())
}

fn print_search(context: &Context, search: &Search) {
    let product_type = search.product_type.as_deref().unwrap_or_default();
    let sizes = search.should_look_up_sizes();
    let size_of = |file: &FoundFile| {
        if !sizes {
            return String::new();
        }
        http::head(
            &context.client,
            &file.url,
            Limits::whole(Duration::from_secs(30)),
            None,
        )
        .ok()
        .filter(|head| http::is_success(head.status))
        .and_then(|head| head.content_length)
        .map(|size| format!(", {}", size_text(size)))
        .unwrap_or_default()
    };

    let ffus: Vec<&FoundFile> = search.of_kind(FoundKind::Ffu).collect();
    if !ffus.is_empty() {
        if search.is_other_variant {
            println!(
                "FFU images of the other variants of {product_type}, the most general one first:"
            );
        } else {
            println!("FFU images for {product_type}, newest first:");
        }
        for file in ffus {
            println!("  {}", file.name);
            if let Some(firmware) = &file.firmware {
                let mut details = Vec::new();
                if let Some(version) = &firmware.firmware {
                    details.push(format!("firmware {version}"));
                }
                if let Some(code) = &firmware.product_code {
                    details.push(format!("product code {code}"));
                }
                if let Some(title) = &firmware.package_title {
                    details.push(title.clone());
                }
                println!("      {}{}", details.join(", "), size_of(file));
            }
        }
    }
    for (kind, heading) in [
        (FoundKind::Emergency, "Emergency files:"),
        (FoundKind::Sbl3, "Engineering SBL3:"),
    ] {
        let files: Vec<&FoundFile> = search.of_kind(kind).collect();
        if !files.is_empty() {
            println!("{heading}");
            for file in files {
                println!("  {}{}", file.name, size_of(file));
                println!("      {}", file.url);
            }
        }
    }
    if search.of_kind(FoundKind::Emergency).next().is_none() && search.device.is_some() {
        println!("LumiaDB lists no emergency files for {product_type}.");
    }
    if let Some(status) = &search.status {
        println!("{status}");
    }
}

/// Runs a command of this module.
pub(crate) fn run(command: LumiaDbCommand) -> CliResult {
    let context = Context::new()?;
    match command {
        LumiaDbCommand::LumiaDbSearch { which } => {
            let (product_type, product_code) =
                identify(which.product_type, which.product_code, &which.phone)?;
            let devices = context.catalog()?;
            let product_type = product_type_of(&devices, product_type, product_code.as_deref());
            let search = search::find_files(
                &devices,
                &context.hosts,
                product_type.as_deref(),
                product_code.as_deref(),
            );
            print_search(&context, &search);
            Ok(())
        }

        LumiaDbCommand::DownloadFfu {
            which,
            file,
            partial,
            folder,
        } => {
            let (product_type, product_code) =
                identify(which.product_type, which.product_code, &which.phone)?;
            let devices = context.catalog()?;
            let product_type = product_type_of(&devices, product_type, product_code.as_deref());
            let search = search::find_files(
                &devices,
                &context.hosts,
                product_type.as_deref(),
                product_code.as_deref(),
            );
            let Some(device) = &search.device else {
                return Err(search.status.unwrap_or_default().into());
            };
            let product_type = &device.hardware_model;

            let url = match &file {
                Some(file) => catalog::find_firmwares(device, None)
                    .into_iter()
                    .find(|firmware| {
                        firmware
                            .ffu_file_name
                            .as_deref()
                            .is_some_and(|name| name.eq_ignore_ascii_case(file.trim()))
                    })
                    .and_then(|firmware| context.hosts.ffu_url(device, firmware))
                    .ok_or_else(|| {
                        format!("LumiaDB has no FFU named {file} for {product_type}.")
                    })?,
                None => {
                    let Some(found) = search.of_kind(FoundKind::Ffu).next() else {
                        return Err(search.status.unwrap_or_default().into());
                    };
                    let chosen = search::choose_download_all(&search, product_code.as_deref());
                    if search.is_other_variant
                        && let Some(status) = &chosen.status
                    {
                        println!("{status}");
                    } else if product_code.is_none() {
                        println!(
                            "No product code given: taking the newest FFU of {product_type}: {}",
                            found.name
                        );
                    }
                    found.url.clone()
                }
            };
            let folder = context.folder(folder, product_type)?;
            download_ffu_file(&context, &url, &folder, partial)
        }

        LumiaDbCommand::DownloadEmergency {
            product_type,
            phone,
            folder,
        } => {
            let (product_type, _) = identify(product_type, None, &phone)?;
            let devices = context.catalog()?;
            let search =
                search::find_files(&devices, &context.hosts, product_type.as_deref(), None);
            let Some(device) = &search.device else {
                return Err(search.status.unwrap_or_default().into());
            };
            let Some(found) = search.of_kind(FoundKind::Emergency).next() else {
                return Err(format!(
                    "LumiaDB lists no emergency files for {}.",
                    device.hardware_model
                )
                .into());
            };
            let folder = context.folder(folder, &device.hardware_model)?;
            download_emergency_file(&context, &found.url, &folder)
        }

        LumiaDbCommand::DownloadAll {
            which,
            partial,
            folder,
        } => {
            let (product_type, product_code) =
                identify(which.product_type, which.product_code, &which.phone)?;
            let devices = context.catalog()?;
            let product_type = product_type_of(&devices, product_type, product_code.as_deref());
            let search = search::find_files(
                &devices,
                &context.hosts,
                product_type.as_deref(),
                product_code.as_deref(),
            );
            let chosen = search::choose_download_all(&search, product_code.as_deref());
            if let Some(status) = &chosen.status {
                println!("{status}");
            }
            let Some(device) = &search.device else {
                return Err("nothing was downloaded".into());
            };
            if chosen.files.is_empty() {
                return Err("LumiaDB has nothing to download for this phone".into());
            }
            if search.of_kind(FoundKind::Emergency).next().is_none() {
                println!(
                    "LumiaDB lists no emergency files for {}.",
                    device.hardware_model
                );
            }
            let folder = context.folder(folder, &device.hardware_model)?;
            let mut failed = 0;
            for file in &chosen.files {
                let result = match file.kind {
                    FoundKind::Ffu => download_ffu_file(&context, &file.url, &folder, partial),
                    FoundKind::Emergency => download_emergency_file(&context, &file.url, &folder),
                    FoundKind::Sbl3 => download_sbl3_file(&context, &file.url, &folder),
                };
                if let Err(error) = result {
                    eprintln!("Error: {error}");
                    failed += 1;
                }
            }
            if failed > 0 {
                Err(format!("{failed} of {} downloads failed", chosen.files.len()).into())
            } else {
                Ok(())
            }
        }

        LumiaDbCommand::DownloadDonorFfu { folder } => {
            let devices = context.catalog()?;
            let folder = match folder {
                Some(folder) => folder,
                None => context.download_folder()?,
            };
            // The unlock takes SecureBootHack-V2-EFIESP on phones with
            // Bootloader Spec B and -V1.1- on the others. An image that both
            // take serves either phone.
            let engine = wpi_imagepatch::default_engine()?;
            let is_supported = |os_version: &str| {
                [
                    wpi_imagepatch::SECURE_BOOT_HACK_V2_EFIESP,
                    wpi_imagepatch::SECURE_BOOT_HACK_V1_1_EFIESP,
                ]
                .iter()
                .all(|definition| {
                    wpi_imagepatch::supports_os_version(&engine, definition, os_version)
                        .unwrap_or(false)
                })
            };
            let meter = Mutex::new(None::<Meter>);
            let report = |report: donor::Report<'_>| {
                let mut meter = meter
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match report {
                    donor::Report::Downloading {
                        name,
                        progress: Some((done, total)),
                    } => meter.get_or_insert_with(|| Meter::new(name)).show(
                        "Downloading the needed part of",
                        done,
                        total,
                    ),
                    other => {
                        if let Some(meter) = meter.take() {
                            meter.end();
                        }
                        println!("{other}");
                    }
                }
            };
            let found = donor::find(
                &context.client,
                &context.hosts,
                &devices,
                &is_supported,
                &folder,
                &report,
                None,
            );
            if let Some(meter) = meter
                .into_inner()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
            {
                meter.end();
            }
            match found {
                Ok(Some(path)) => {
                    let mut repository = context.repository()?;
                    match store::ffu_downloaded(&mut repository, &path) {
                        Ok(text) => {
                            println!("{text}");
                            Ok(())
                        }
                        Err(error) => {
                            println!("{}", store::ffu_not_added_text(&path));
                            Err(error.into())
                        }
                    }
                }
                Ok(None) => Err(donor::NONE_FOUND_TEXT.into()),
                Err(error) => Err(donor::failed_text(&error).into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_shown_as_in_the_original() {
        assert_eq!(size_text(0), "0 B");
        assert_eq!(size_text(1023), "1023 B");
        assert_eq!(size_text(1536), "2 KB");
        assert_eq!(size_text(2560), "2 KB");
        assert_eq!(size_text(1_852_440_576), "1767 MB");
    }

    #[test]
    fn a_product_code_finds_its_type() {
        let devices = catalog::parse_catalog(
            r#"[{"hardwareModel":"RM-1","firmwares":[{"productCode":"059A","ffuFilename":"a.ffu"}]}]"#,
        )
        .unwrap();
        assert_eq!(
            product_type_of(&devices, None, Some("059a")).as_deref(),
            Some("RM-1")
        );
        assert_eq!(
            product_type_of(&devices, Some("RM-2".to_owned()), Some("059A")).as_deref(),
            Some("RM-2")
        );
        assert_eq!(product_type_of(&devices, None, Some("x")), None);
        assert_eq!(product_type_of(&devices, None, None), None);
    }
}
