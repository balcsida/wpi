//! The firmware downloads of the Download page: looking a phone up on
//! LumiaDB (<https://lumiadb.com>) and downloading what it has for it.
//!
//! Ported from the download parts of `ViewModels\DownloadsViewModel.cs` of
//! the WPinternals fork that added LumiaDB; the work itself is done by
//! `wpi-lumiadb`.
//!
//! - [`LumiadbForm`] is what the page shows. It changes through
//!   [`LumiadbCommand`]s of the user and [`LumiadbEvent`]s of the downloads.
//! - [`Downloads`] is the part of the [`Environment`] that says where the
//!   files come from and where they go. Only [`Downloads::system`] reaches
//!   the internet; the demo and the tests get a client of their own.
//! - [`Downloader`] answers the [`LumiadbRequest`]s. A download can take an
//!   hour and a phone must not wait for it, so it does not run on the phone
//!   thread: searches get a thread each, and the downloads share one, on
//!   which they run one after the other (the library already opens four
//!   connections for a file).
//!
//! Unlike the original, the page never switches the phone to another mode
//! to learn its product type and code: it takes what the Info page already
//! read, and the user can type the rest.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use wpi_lumiadb::catalog::{self, CatalogCache, Hosts};
use wpi_lumiadb::download::{self, Options, Outcome, Phase};
use wpi_lumiadb::http::{self, ByteRange, Head, HttpClient, Limits, Response, UreqClient};
use wpi_lumiadb::search::{self, FoundFile, FoundKind, Search};
use wpi_lumiadb::{Error, donor, partial, store};
use wpi_repo::emergency::EmergencyImport;
use wpi_repo::settings::{FileSettings, MemorySettings, SettingsStore, shares_flash_results};
use wpi_repo::shared::HttpExchange;
use wpi_unlock::SharedSettings;

use super::env::Environment;
use super::event::{Event, Severity};
use super::ffu::human_size;
use super::operation::{Request, Sink};
use super::platform;
use super::state::AppState;

/// What the page says while a search runs, as the original does.
pub const SEARCHING: &str = "Searching LumiaDB...";

/// What the page says when "Download selected" has nothing to download.
pub const NOTHING_SELECTED: &str = "Tick the files to download first.";

/// The product type in the name a phone gives over USB, such as `RM-1077`
/// in `Lumia 640 Dual SIM (RM-1077)`: text in brackets that is `RM-`
/// followed by three or four digits. `None` for a name without one.
pub fn product_type_in_name(name: &str) -> Option<String> {
    name.split('(').skip(1).find_map(|rest| {
        let (inside, _) = rest.split_once(')')?;
        let product_type = catalog::normalize_product_type(inside)?;
        let digits = product_type.strip_prefix("RM-")?;
        ((3..=4).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .then_some(product_type)
    })
}

/// A file that a search found, as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundRow {
    /// The file.
    pub file: FoundFile,
    /// Whether it is ticked for "Download selected".
    pub selected: bool,
    /// Its size, once the server told it. Only a short list is asked for.
    pub size: Option<u64>,
}

/// How far a download is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadState {
    /// Another download runs first.
    Waiting,
    /// The file is being fetched.
    Downloading,
    /// A complete FFU image is checked against its own checksums.
    Checking,
    /// The file is there, with what was done with it.
    Done(String),
    /// It did not work, with the reason and what to do.
    Failed(String),
    /// The user stopped it. What arrived is kept.
    Stopped,
}

impl DownloadState {
    /// Whether the download still waits or runs.
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            DownloadState::Waiting | DownloadState::Downloading | DownloadState::Checking
        )
    }

    /// The state in one word.
    pub fn name(&self) -> &'static str {
        match self {
            DownloadState::Waiting => "Waiting",
            DownloadState::Downloading => "Downloading",
            DownloadState::Checking => "Checking",
            DownloadState::Done(_) => "Done",
            DownloadState::Failed(_) => "Failed",
            DownloadState::Stopped => "Stopped",
        }
    }
}

/// One download, as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRow {
    /// What the [`Downloader`] knows it by.
    pub id: u64,
    /// What the file is.
    pub kind: FoundKind,
    /// The name of the file.
    pub name: String,
    /// Where it comes from.
    pub url: String,
    /// The folder it goes to.
    pub folder: PathBuf,
    /// Whether only the part of the FFU image that unlocking and mass
    /// storage mode need is fetched.
    pub partial: bool,
    /// How far it is.
    pub state: DownloadState,
    /// The bytes that are there, or that were checked.
    pub done: u64,
    /// The bytes in all; 0 while that is not known.
    pub total: u64,
    /// Bytes per second, while downloading and once it can be told.
    pub speed: Option<u64>,
    /// Whether the user asked to stop and the download has not noticed yet.
    pub stopping: bool,
}

impl DownloadRow {
    /// How much is done, from 0 to 1, when the total is known.
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32)
    }

    /// The bytes done of the total and the speed, such as
    /// `12.3 MB of 1.4 GB, 2.1 MB/s`; the size alone when all of it is
    /// there. Empty when nothing is known yet.
    pub fn progress_text(&self) -> String {
        let mut text = match (self.done, self.total) {
            (0, 0) => String::new(),
            (done, 0) => human_size(done),
            (done, total) if done >= total => human_size(total),
            (done, total) => format!("{} of {}", human_size(done), human_size(total)),
        };
        if let Some(speed) = self.speed
            && self.state == DownloadState::Downloading
        {
            if !text.is_empty() {
                text.push_str(", ");
            }
            text.push_str(&format!("{}/s", human_size(speed)));
        }
        text
    }
}

/// How far the search for a donor FFU on LumiaDB is (see
/// [`wpi_lumiadb::donor`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DonorSearch {
    /// None was asked for.
    #[default]
    Idle,
    /// The list of LumiaDB is read and the images are put in order.
    Looking,
    /// The needed part of an image is fetched, to read its OS version.
    Downloading {
        /// The name of the image.
        name: String,
        /// Bytes that are there.
        done: u64,
        /// Bytes in all; 0 while that is not known.
        total: u64,
    },
    /// An image with a supported OS version is there and in the repository.
    Found(PathBuf),
    /// None was found, or the search failed: why, and what to do.
    Failed(String),
}

impl DonorSearch {
    /// Whether the search runs.
    pub fn is_active(&self) -> bool {
        matches!(self, DonorSearch::Looking | DonorSearch::Downloading { .. })
    }

    /// How much of the image that is fetched is there, from 0 to 1.
    pub fn fraction(&self) -> Option<f32> {
        match self {
            DonorSearch::Downloading { done, total, .. } if *total > 0 => {
                Some((*done as f64 / *total as f64).clamp(0.0, 1.0) as f32)
            }
            _ => None,
        }
    }

    /// What the page writes about the search, as the original does; `None`
    /// before one was asked for.
    pub fn text(&self) -> Option<String> {
        match self {
            DonorSearch::Idle => None,
            DonorSearch::Looking => Some(donor::Report::Looking.to_string()),
            DonorSearch::Downloading { name, done, total } => Some(
                donor::Report::Downloading {
                    name,
                    progress: (*total > 0).then_some((*done, *total)),
                }
                .to_string(),
            ),
            DonorSearch::Found(path) => Some(store::ffu_added_text(path)),
            DonorSearch::Failed(text) => Some(text.clone()),
        }
    }
}

/// What the firmware part of the Download page holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LumiadbForm {
    /// The product type, such as `RM-1077`.
    pub product_type: String,
    /// The product code, such as `059X159`.
    pub product_code: String,
    /// Whether an FFU image is only downloaded in part. On at the start, as
    /// in the original.
    pub partial: bool,
    /// The download folder, once the downloads told it.
    pub folder: Option<PathBuf>,
    /// Whether how custom flashes go is shared. On until the user turns it
    /// off.
    pub share: bool,
    /// Whether a search runs.
    pub searching: bool,
    /// What the last search said, if anything.
    pub status: Option<String>,
    /// What the last search found: the FFU images, then the emergency
    /// files, then the engineering SBL3.
    pub found: Vec<FoundRow>,
    /// The downloads, oldest first.
    pub downloads: Vec<DownloadRow>,
    /// The search for a donor FFU.
    pub donor: DonorSearch,
    /// The product type that `found` belongs to, which names its folder.
    found_type: Option<String>,
    /// The user typed the product type, so the phone does not overwrite it.
    typed_type: bool,
    /// The same for the product code.
    typed_code: bool,
    /// Counts the searches, to tell the answer of the last one from late
    /// answers of earlier ones.
    serial: u64,
}

impl Default for LumiadbForm {
    fn default() -> Self {
        LumiadbForm {
            product_type: String::new(),
            product_code: String::new(),
            partial: true,
            folder: None,
            share: true,
            searching: false,
            status: None,
            found: Vec::new(),
            downloads: Vec::new(),
            donor: DonorSearch::Idle,
            found_type: None,
            typed_type: false,
            typed_code: false,
            serial: 0,
        }
    }
}

impl LumiadbForm {
    /// Whether a search or a download waits or runs, so that the window
    /// keeps drawing.
    pub fn is_active(&self) -> bool {
        self.searching
            || self.donor.is_active()
            || self.downloads.iter().any(|row| row.state.is_active())
    }

    /// The first download of this kind that waits or runs.
    pub fn active_download(&self, kind: FoundKind) -> Option<&DownloadRow> {
        self.downloads
            .iter()
            .find(|row| row.kind == kind && row.state.is_active())
    }

    /// The last download of this kind that failed, while none of the kind
    /// waits or runs.
    pub fn failed_download(&self, kind: FoundKind) -> Option<&DownloadRow> {
        if self.active_download(kind).is_some() {
            return None;
        }
        self.downloads
            .iter()
            .rev()
            .find(|row| row.kind == kind)
            .filter(|row| matches!(row.state, DownloadState::Failed(_)))
    }

    /// Whether a found file is ticked.
    pub fn any_selected(&self) -> bool {
        self.found.iter().any(|row| row.selected)
    }

    /// Whether a download has ended, one way or the other.
    pub fn any_finished(&self) -> bool {
        self.downloads.iter().any(|row| !row.state.is_active())
    }

    /// Takes the product type and code that the phone reported, unless the
    /// user typed their own. A code that an earlier phone of another type
    /// reported is taken out: it is not the code of this phone. `true`
    /// when a field changed by it.
    pub(crate) fn fill_from_phone(
        &mut self,
        product_type: Option<&str>,
        product_code: Option<&str>,
    ) -> bool {
        fn given(text: Option<&str>) -> Option<&str> {
            text.map(str::trim).filter(|text| !text.is_empty())
        }
        let before = (self.product_type.clone(), self.product_code.clone());
        if !self.typed_type
            && let Some(product_type) = given(product_type)
        {
            if self.product_type != product_type && !self.typed_code {
                self.product_code.clear();
            }
            self.product_type = product_type.to_owned();
        }
        if !self.typed_code
            && let Some(product_code) = given(product_code)
        {
            self.product_code = product_code.to_owned();
        }
        before.0 != self.product_type || before.1 != self.product_code
    }

    fn row(&mut self, id: u64) -> Option<&mut DownloadRow> {
        self.downloads.iter_mut().find(|row| row.id == id)
    }

    /// Takes in what the downloads report.
    pub(crate) fn apply(&mut self, event: LumiadbEvent) {
        match event {
            LumiadbEvent::Folder(folder) => self.folder = Some(folder),
            LumiadbEvent::Share(share) => self.share = share,
            LumiadbEvent::Donor(search) => self.donor = search,
            LumiadbEvent::Found {
                serial,
                search,
                status,
            } => {
                if serial != self.serial {
                    return;
                }
                self.searching = false;
                self.status = status;
                // A search by product code alone found the type as well.
                if self.product_type.trim().is_empty()
                    && let Some(product_type) = &search.product_type
                {
                    self.product_type = product_type.clone();
                }
                self.found_type = search.product_type;
                self.found = search
                    .files
                    .into_iter()
                    .map(|file| FoundRow {
                        file,
                        selected: false,
                        size: None,
                    })
                    .collect();
            }
            LumiadbEvent::SearchFailed { serial, text } => {
                if serial == self.serial {
                    self.searching = false;
                    self.status = Some(text);
                }
            }
            LumiadbEvent::Size { serial, url, size } => {
                if serial == self.serial
                    && let Some(row) = self.found.iter_mut().find(|row| row.file.url == url)
                {
                    row.size = size;
                }
            }
            LumiadbEvent::Queued(row) => match self.row(row.id) {
                Some(known) => *known = *row,
                None => self.downloads.push(*row),
            },
            LumiadbEvent::State { id, state } => {
                if let Some(row) = self.row(id) {
                    if state == DownloadState::Waiting {
                        row.done = 0;
                        row.total = 0;
                    }
                    row.speed = None;
                    row.stopping = row.stopping && state.is_active();
                    row.state = state;
                }
            }
            LumiadbEvent::Saved { id, bytes } => {
                if let Some(row) = self.row(id) {
                    // From here on the row tells the size of the file, not
                    // how far the check of its checksums got.
                    row.done = bytes;
                    row.total = bytes;
                    row.speed = None;
                }
            }
            LumiadbEvent::Progress {
                id,
                checking,
                done,
                total,
                speed,
            } => {
                if let Some(row) = self.row(id)
                    && row.state.is_active()
                {
                    row.state = if checking {
                        DownloadState::Checking
                    } else {
                        DownloadState::Downloading
                    };
                    row.done = done;
                    row.total = total;
                    row.speed = speed;
                }
            }
        }
    }
}

/// What the user did on the firmware part of the Download page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LumiadbCommand {
    /// The product type was typed.
    SetProductType(String),
    /// The product code was typed.
    SetProductCode(String),
    /// Whether an FFU image is only downloaded in part.
    SetPartial(bool),
    /// Look the phone up.
    Search,
    /// Tick or untick the found file at this place in the list.
    Select(usize, bool),
    /// Download the ticked files.
    DownloadSelected,
    /// Look the phone up and download the newest FFU image for its product
    /// code and its emergency files.
    DownloadAll,
    /// Another download folder was chosen.
    ChooseFolder(PathBuf),
    /// Whether how custom flashes go is shared with other users.
    SetShare(bool),
    /// Stop a download.
    Stop(u64),
    /// Start a download that failed or was stopped again.
    Restart(u64),
    /// Take the downloads that have ended off the list.
    ClearFinished,
    /// What "Download all" does, with only the needed part of the FFU
    /// image: for the unlock and the restore, which need no more.
    DownloadForUnlock,
    /// Look on LumiaDB for a donor FFU whose OS version the unlock of a
    /// phone with (`true`) or without Bootloader Spec B supports, and
    /// download the needed part of it.
    FindDonor(bool),
}

/// What the page asks the [`Downloader`] for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LumiadbRequest {
    /// Look a phone up and tell what LumiaDB has for it.
    Search {
        /// Comes back with the answer.
        serial: u64,
        /// The product type as the user has it; may be empty.
        product_type: String,
        /// The product code; may be empty.
        product_code: String,
    },
    /// Look a phone up and download what "Download all" takes.
    All {
        /// Comes back with the answer.
        serial: u64,
        /// The product type as the user has it; may be empty.
        product_type: String,
        /// The product code; may be empty.
        product_code: String,
        /// Whether the FFU image is only downloaded in part.
        partial: bool,
    },
    /// Download these files of a search.
    Start {
        /// The files.
        files: Vec<FoundFile>,
        /// The product type of the search, which names the folder.
        product_type: String,
        /// Whether FFU images are only downloaded in part.
        partial: bool,
    },
    /// Start a download that failed or was stopped again.
    Restart(u64),
    /// Stop a download.
    Stop(u64),
    /// Forget downloads that have ended.
    Forget(Vec<u64>),
    /// Use another download folder from now on.
    SetFolder(PathBuf),
    /// Store whether flashing results are shared.
    SetShare(bool),
    /// Find a donor FFU and add it to the repository.
    Donor {
        /// Whether the phone has Bootloader Spec B, which decides the OS
        /// versions that fit.
        spec_b: bool,
    },
}

/// What the [`Downloader`] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LumiadbEvent {
    /// The download folder: at the start, and when it was changed.
    Folder(PathBuf),
    /// Whether flashing results are shared, as it is stored: at the start,
    /// and when it was changed.
    Share(bool),
    /// A search ended.
    Found {
        /// The serial of the request.
        serial: u64,
        /// What was found.
        search: Box<Search>,
        /// What to tell the user, if anything.
        status: Option<String>,
    },
    /// A search could not be done.
    SearchFailed {
        /// The serial of the request.
        serial: u64,
        /// Why, and what to do.
        text: String,
    },
    /// The size of a found file, or that the server did not tell it.
    Size {
        /// The serial of the search.
        serial: u64,
        /// The file.
        url: String,
        /// Its size.
        size: Option<u64>,
    },
    /// A download was put on the list.
    Queued(Box<DownloadRow>),
    /// A download went on to another state.
    State {
        /// The download.
        id: u64,
        /// Its state.
        state: DownloadState,
    },
    /// How far a download is.
    Progress {
        /// The download.
        id: u64,
        /// Whether the bytes are checked, not fetched.
        checking: bool,
        /// Bytes done.
        done: u64,
        /// Bytes in all; 0 while that is not known.
        total: u64,
        /// Bytes per second, once it can be told.
        speed: Option<u64>,
    },
    /// How far the search for a donor FFU is.
    Donor(DonorSearch),
    /// The file of a download is there. What is done with it comes next.
    Saved {
        /// The download.
        id: u64,
        /// The size of the file.
        bytes: u64,
    },
}

impl AppState {
    /// Takes in what the user did on the firmware part of the Download
    /// page. None of it waits for the operation on the phone that may run:
    /// a download has nothing to do with the phone.
    pub(crate) fn lumiadb_command(&mut self, command: LumiadbCommand) -> Option<Request> {
        let form = &mut self.lumiadb;
        let request = match command {
            LumiadbCommand::SetProductType(text) => {
                // An emptied field is filled in from the phone again.
                form.typed_type = !text.trim().is_empty();
                form.product_type = text;
                return None;
            }
            LumiadbCommand::SetProductCode(text) => {
                form.typed_code = !text.trim().is_empty();
                form.product_code = text;
                return None;
            }
            LumiadbCommand::SetPartial(partial) => {
                form.partial = partial;
                return None;
            }
            LumiadbCommand::Select(index, selected) => {
                if let Some(row) = form.found.get_mut(index) {
                    row.selected = selected;
                }
                return None;
            }
            command @ (LumiadbCommand::Search
            | LumiadbCommand::DownloadAll
            | LumiadbCommand::DownloadForUnlock) => {
                form.found.clear();
                form.found_type = None;
                if form.product_type.trim().is_empty() && form.product_code.trim().is_empty() {
                    // The words of the library for a search without a
                    // product type; the catalog is not needed to say them.
                    form.searching = false;
                    form.status = search::find_files(&[], &Hosts::default(), None, None).status;
                    return None;
                }
                form.serial += 1;
                form.searching = true;
                form.status = Some(SEARCHING.to_owned());
                let (serial, product_type, product_code) = (
                    form.serial,
                    form.product_type.clone(),
                    form.product_code.clone(),
                );
                match command {
                    LumiadbCommand::Search => LumiadbRequest::Search {
                        serial,
                        product_type,
                        product_code,
                    },
                    _ => LumiadbRequest::All {
                        serial,
                        product_type,
                        product_code,
                        partial: form.partial || command == LumiadbCommand::DownloadForUnlock,
                    },
                }
            }
            LumiadbCommand::DownloadSelected => {
                let files: Vec<FoundFile> = form
                    .found
                    .iter()
                    .filter(|row| row.selected)
                    .map(|row| row.file.clone())
                    .collect();
                let Some(product_type) = form.found_type.clone().filter(|_| !files.is_empty())
                else {
                    form.status = Some(NOTHING_SELECTED.to_owned());
                    return None;
                };
                // They are on the list of downloads now.
                for row in &mut form.found {
                    row.selected = false;
                }
                LumiadbRequest::Start {
                    files,
                    product_type,
                    partial: form.partial,
                }
            }
            LumiadbCommand::ChooseFolder(folder) => LumiadbRequest::SetFolder(folder),
            LumiadbCommand::SetShare(share) => {
                // Shown at once; the stored answer follows.
                form.share = share;
                LumiadbRequest::SetShare(share)
            }
            LumiadbCommand::FindDonor(spec_b) => {
                if form.donor.is_active() {
                    return None;
                }
                form.donor = DonorSearch::Looking;
                LumiadbRequest::Donor { spec_b }
            }
            LumiadbCommand::Stop(id) => {
                let row = form.row(id).filter(|row| row.state.is_active())?;
                row.stopping = true;
                LumiadbRequest::Stop(id)
            }
            LumiadbCommand::Restart(id) => {
                form.row(id).filter(|row| {
                    matches!(row.state, DownloadState::Failed(_) | DownloadState::Stopped)
                })?;
                LumiadbRequest::Restart(id)
            }
            LumiadbCommand::ClearFinished => {
                let ended: Vec<u64> = form
                    .downloads
                    .iter()
                    .filter(|row| !row.state.is_active())
                    .map(|row| row.id)
                    .collect();
                if ended.is_empty() {
                    return None;
                }
                form.downloads.retain(|row| row.state.is_active());
                LumiadbRequest::Forget(ended)
            }
        };
        Some(Request::Lumiadb(request))
    }
}

// ----------------------------------------------------------------------
// Where the files come from and where they go
// ----------------------------------------------------------------------

/// How many real HTTP clients this process has made.
static REAL_CLIENTS: AtomicUsize = AtomicUsize::new(0);

/// How many real HTTP clients this process has made. The demo and the tests
/// must never make one; this is how a test can tell.
pub fn real_clients_made() -> usize {
    REAL_CLIENTS.load(Ordering::SeqCst)
}

/// The client of the program on a real computer. It is made at the first
/// request, so that a run that never searches or downloads makes none.
#[derive(Default)]
struct RealClient(OnceLock<UreqClient>);

impl RealClient {
    fn client(&self) -> &UreqClient {
        self.0.get_or_init(|| {
            REAL_CLIENTS.fetch_add(1, Ordering::SeqCst);
            UreqClient::new()
        })
    }
}

impl HttpExchange for RealClient {
    fn exchange(
        &self,
        request: &wpi_repo::shared::HttpRequest,
    ) -> Result<wpi_repo::shared::HttpResponse, String> {
        self.client().exchange(request)
    }
}

impl HttpClient for RealClient {
    fn head(&self, url: &str, limits: Limits) -> wpi_lumiadb::Result<Head> {
        self.client().head(url, limits)
    }

    fn get(
        &self,
        url: &str,
        range: Option<ByteRange>,
        limits: Limits,
    ) -> wpi_lumiadb::Result<Response> {
        self.client().get(url, range, limits)
    }
}

/// A client for runs that have no network: every request fails as if the
/// server could not be reached.
struct NoNetwork;

impl NoNetwork {
    fn refuse<T>(url: &str) -> wpi_lumiadb::Result<T> {
        Err(Error::Unreachable {
            url: url.to_owned(),
            message: "this run of the program makes no network requests".to_owned(),
        })
    }
}

impl HttpClient for NoNetwork {
    fn head(&self, url: &str, _limits: Limits) -> wpi_lumiadb::Result<Head> {
        Self::refuse(url)
    }

    fn get(
        &self,
        url: &str,
        _range: Option<ByteRange>,
        _limits: Limits,
    ) -> wpi_lumiadb::Result<Response> {
        Self::refuse(url)
    }
}

/// Where the choice of the download folder is kept, and the folder that is
/// used while none was chosen.
struct Folders {
    store: SharedSettings,
    default: PathBuf,
}

/// Where the firmware comes from and where it goes: the HTTP client, the
/// addresses, the catalog once it was fetched, and the download folder.
/// Cloning shares all of it.
#[derive(Clone)]
pub struct Downloads {
    client: Arc<dyn HttpClient>,
    hosts: Hosts,
    catalog: Arc<CatalogCache>,
    folders: Arc<Folders>,
    /// How the shared profile service is reached. `None`: it is never
    /// asked and nothing is sent to it, whatever the user chose (the demo
    /// and the tests).
    service: Option<Arc<dyn HttpExchange + Send + Sync>>,
}

impl Downloads {
    /// LumiaDB over the internet, with the download folder of the settings
    /// of the user (see [`wpi_repo::Locations`]), which the original and
    /// the command line share. Nothing is opened or requested yet.
    pub fn system() -> Self {
        let (store, default): (Box<dyn SettingsStore + Send>, PathBuf) =
            match wpi_repo::Locations::find() {
                Ok(places) => (
                    Box::new(FileSettings::new(&places.settings_file)),
                    places.default_download_folder,
                ),
                // Without the places of the system the choice of the folder
                // lasts for this run.
                Err(_) => (
                    Box::new(MemorySettings::default()),
                    std::env::temp_dir().join("WPinternals").join("Repository"),
                ),
            };
        // One client for LumiaDB and for the shared profiles. It is made at
        // the first request to either.
        let client = Arc::new(RealClient::default());
        Downloads {
            client: client.clone(),
            hosts: Hosts::default(),
            catalog: Arc::default(),
            folders: Arc::new(Folders {
                store: Arc::new(Mutex::new(store)),
                default,
            }),
            service: Some(client),
        }
    }

    /// Downloads from `client`, which serves the addresses of `hosts`, to
    /// `folder`. The choice of another folder is kept in memory. For the
    /// demo and the tests.
    pub fn with(client: Arc<dyn HttpClient>, hosts: Hosts, folder: impl Into<PathBuf>) -> Self {
        Downloads {
            client,
            hosts,
            catalog: Arc::default(),
            folders: Arc::new(Folders {
                store: Arc::new(Mutex::new(Box::new(MemorySettings::default()))),
                default: folder.into(),
            }),
            service: None,
        }
    }

    /// The same downloads, with a way to the shared profile service: for a
    /// test that plays the service.
    pub fn with_service(mut self, service: Arc<dyn HttpExchange + Send + Sync>) -> Self {
        self.service = Some(service);
        self
    }

    /// How the shared profile service is reached, if it is.
    pub(crate) fn service(&self) -> Option<Arc<dyn HttpExchange + Send + Sync>> {
        self.service.clone()
    }

    /// Whether how custom flashes go is shared: on until the user turns it
    /// off. Settings that cannot be read may hold a no, so they count as one.
    pub fn share_flash_results(&self) -> bool {
        shares_flash_results(&**self.store()).unwrap_or(false)
    }

    /// Stores whether the user wants to share how custom flashes go.
    pub fn set_share_flash_results(&self, share: bool) -> Result<(), String> {
        self.store()
            .set_share_flash_results(Some(share))
            .map_err(|error| error.to_string())
    }

    /// No network at all: every search and download ends with the error of
    /// a server that cannot be reached, and nothing is written.
    pub fn offline() -> Self {
        Self::with(
            Arc::new(NoNetwork),
            Hosts::default(),
            std::env::temp_dir().join("wpi-gui-no-network"),
        )
    }

    fn client(&self) -> &dyn HttpClient {
        &*self.client
    }

    /// The addresses of the catalog and of the files.
    pub fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    pub(crate) fn settings(&self) -> SharedSettings {
        self.folders.store.clone()
    }

    pub(crate) fn store(&self) -> MutexGuard<'_, Box<dyn SettingsStore + Send>> {
        // A panic while the lock was held left the choice as it was.
        self.folders
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The download folder: the one that was chosen, or the default. Each
    /// product type gets a folder of its own in it.
    pub fn folder(&self) -> PathBuf {
        // Settings that cannot be read are settings without a choice.
        self.store()
            .download_folder()
            .ok()
            .flatten()
            .filter(|folder| !folder.is_empty())
            .map_or_else(|| self.folders.default.clone(), PathBuf::from)
    }

    /// Chooses another download folder and makes it. Returns the folder
    /// that is used from now on: when the chosen one cannot be made, that
    /// is the default, as in the original.
    pub fn choose_folder(&self, folder: &Path) -> Result<PathBuf, String> {
        let mut store = self.store();
        wpi_repo::settings::choose_download_folder(
            &mut **store,
            &folder.to_string_lossy(),
            &self.folders.default.to_string_lossy(),
        )
        .map(PathBuf::from)
        .map_err(|error| error.to_string())
    }
}

// ----------------------------------------------------------------------
// The downloads themselves
// ----------------------------------------------------------------------

/// How long the size of one found file may take to come.
const SIZE_TIMEOUT: Duration = Duration::from_secs(30);

/// The shortest time between two progress reports of a download. The
/// library reports a partial download at every read.
const REPORT_EVERY: Duration = Duration::from_millis(100);

/// The speed is the average over this long, so that it can be read.
const SPEED_WINDOW: Duration = Duration::from_secs(3);

/// Before this long has passed, a speed would be a guess.
const SPEED_AFTER: Duration = Duration::from_millis(400);

/// Where a job is on its way through the downloader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// On the queue of the download thread.
    Queued,
    /// Being downloaded.
    Running,
    /// Ended, or taken off the queue. It can be started again.
    Idle,
}

/// One file to download.
#[derive(Clone)]
struct Job {
    id: u64,
    kind: FoundKind,
    url: String,
    name: String,
    folder: PathBuf,
    partial: bool,
    /// Raised to stop this download. Every start gets a new one, so that a
    /// late look at an old flag cannot stop the new start.
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct Jobs {
    last_id: u64,
    list: Vec<(Job, Stage)>,
}

struct Shared {
    environment: Environment,
    sink: Sink,
    jobs: Mutex<Jobs>,
    /// The serial of the search that was asked for last. An older search
    /// stops asking for sizes.
    latest_search: AtomicU64,
}

/// Answers the [`LumiadbRequest`]s of the Download page, on threads of its
/// own, and reports with [`Event::Lumiadb`], log lines and, when a download
/// changed the repository, [`Event::Repository`].
///
/// Dropping it stops the downloads that run. What arrived of them stays on
/// disk, and the next start goes on from there.
pub struct Downloader {
    shared: Arc<Shared>,
    queue: Sender<u64>,
}

impl Downloader {
    /// Starts the download thread, which waits for work, and reports the
    /// download folder. Nothing is requested from any server yet.
    pub fn new(environment: &Environment, sink: Sink) -> Self {
        let shared = Arc::new(Shared {
            environment: environment.clone(),
            sink,
            jobs: Mutex::default(),
            latest_search: AtomicU64::new(0),
        });
        shared.emit(LumiadbEvent::Folder(shared.environment.downloads.folder()));
        let share = shared.environment.downloads.share_flash_results();
        shared.emit(LumiadbEvent::Share(share));
        // Some custom flashes start without a question, so it is said here.
        if share && shared.environment.downloads.service().is_some() {
            shared.log(Severity::Info, crate::content::SHARE_FLASH_RESULTS_NOTICE);
        }

        let (queue, waiting) = mpsc::channel::<u64>();
        let on_thread = Arc::clone(&shared);
        thread::Builder::new()
            .name("downloads".to_owned())
            .spawn(move || {
                // Ends when the downloader is dropped.
                while let Ok(id) = waiting.recv() {
                    on_thread.run(id);
                }
            })
            // As for the phone thread: without it there is no program.
            .expect("the download thread could not be started");
        Downloader { shared, queue }
    }

    /// Answers a request. Never waits for a server: what takes time runs on
    /// another thread.
    pub fn handle(&self, request: LumiadbRequest) {
        match request {
            LumiadbRequest::Search {
                serial,
                product_type,
                product_code,
            } => {
                self.shared.latest_search.store(serial, Ordering::SeqCst);
                let shared = Arc::clone(&self.shared);
                self.in_background(serial, move || {
                    shared.search(serial, &product_type, &product_code);
                });
            }
            LumiadbRequest::All {
                serial,
                product_type,
                product_code,
                partial,
            } => {
                self.shared.latest_search.store(serial, Ordering::SeqCst);
                let shared = Arc::clone(&self.shared);
                let queue = self.queue.clone();
                self.in_background(serial, move || {
                    shared.download_all(serial, &product_type, &product_code, partial, &queue);
                });
            }
            LumiadbRequest::Start {
                files,
                product_type,
                partial,
            } => {
                for file in &files {
                    self.shared
                        .enqueue(file, &product_type, partial, &self.queue);
                }
            }
            LumiadbRequest::Restart(id) => self.shared.restart(id, &self.queue),
            LumiadbRequest::Stop(id) => self.shared.stop(id),
            LumiadbRequest::Forget(ids) => self
                .shared
                .jobs()
                .list
                .retain(|(job, stage)| !(*stage == Stage::Idle && ids.contains(&job.id))),
            LumiadbRequest::SetFolder(folder) => self.shared.set_folder(&folder),
            LumiadbRequest::SetShare(share) => self.shared.set_share(share),
            LumiadbRequest::Donor { spec_b } => {
                let shared = Arc::clone(&self.shared);
                let spawned = thread::Builder::new()
                    .name("lumiadb donor".to_owned())
                    .spawn(move || shared.find_donor(spec_b));
                if let Err(error) = spawned {
                    self.shared.emit(LumiadbEvent::Donor(DonorSearch::Failed(
                        donor::failed_text(&error),
                    )));
                }
            }
        }
    }

    /// Runs a search on a thread of its own: the catalog can take a minute
    /// to arrive, and a download must not hold a search up.
    fn in_background(&self, serial: u64, work: impl FnOnce() + Send + 'static) {
        let spawned = thread::Builder::new()
            .name("lumiadb search".to_owned())
            .spawn(work);
        if let Err(error) = spawned {
            self.shared.emit(LumiadbEvent::SearchFailed {
                serial,
                text: format!("The search could not be started: {error}"),
            });
        }
    }
}

impl Drop for Downloader {
    fn drop(&mut self) {
        // The download thread ends after the download it is at, so that one
        // is told to stop. Its part file stays.
        for (job, _) in &self.shared.jobs().list {
            job.stop.store(true, Ordering::SeqCst);
        }
    }
}

impl Shared {
    fn emit(&self, event: LumiadbEvent) {
        (self.sink)(Event::Lumiadb(event));
    }

    fn log(&self, severity: Severity, line: impl Into<String>) {
        (self.sink)(Event::Log(severity, line.into()));
    }

    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        // A panic while the lock was held left a list that is still true.
        self.jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Looks the phone up in the catalog, which the first call downloads.
    /// `None` when the catalog could not be had; the page was told.
    fn look_up(&self, serial: u64, product_type: &str, product_code: &str) -> Option<Search> {
        let downloads = &self.environment.downloads;
        let devices = match downloads.catalog.get(downloads.client(), &downloads.hosts) {
            Ok(devices) => devices,
            Err(error) => {
                let text = catalog_failure_text(&error);
                self.log(Severity::Error, text.clone());
                self.emit(LumiadbEvent::SearchFailed { serial, text });
                return None;
            }
        };
        let given = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        let product_code = given(product_code);
        // A product code alone finds the phone type that has it, as on the
        // command line.
        let product_type = given(product_type).or_else(|| {
            product_code
                .as_deref()
                .and_then(|code| catalog::find_device_by_product_code(&devices, code))
                .map(|device| device.hardware_model.clone())
        });
        Some(search::find_files(
            &devices,
            &downloads.hosts,
            product_type.as_deref(),
            product_code.as_deref(),
        ))
    }

    fn search(&self, serial: u64, product_type: &str, product_code: &str) {
        let Some(found) = self.look_up(serial, product_type, product_code) else {
            return;
        };
        // A size is a request per file, so only a short list gets them.
        let sizes_of: Vec<String> = if found.should_look_up_sizes() {
            found.files.iter().map(|file| file.url.clone()).collect()
        } else {
            Vec::new()
        };
        self.emit(LumiadbEvent::Found {
            serial,
            status: found.status.clone(),
            search: Box::new(found),
        });
        for url in sizes_of {
            if self.latest_search.load(Ordering::SeqCst) != serial {
                return;
            }
            let size = http::head(
                self.environment.downloads.client(),
                &url,
                Limits::whole(SIZE_TIMEOUT),
                None,
            )
            .ok()
            .filter(|head| http::is_success(head.status))
            .and_then(|head| head.content_length);
            self.emit(LumiadbEvent::Size { serial, url, size });
        }
    }

    fn download_all(
        &self,
        serial: u64,
        product_type: &str,
        product_code: &str,
        partial: bool,
        queue: &Sender<u64>,
    ) {
        let Some(found) = self.look_up(serial, product_type, product_code) else {
            return;
        };
        let all = search::choose_download_all(&found, Some(product_code));
        let folder_of = found.product_type.clone().unwrap_or_default();
        self.emit(LumiadbEvent::Found {
            serial,
            status: all.status,
            search: Box::new(found),
        });
        for file in &all.files {
            self.enqueue(file, &folder_of, partial, queue);
        }
    }

    /// Looks for a donor FFU as `wpi download-donor-ffu` does, and adds the
    /// one it finds to the repository, as the original does.
    fn find_donor(&self, spec_b: bool) {
        let emit = |search: DonorSearch| self.emit(LumiadbEvent::Donor(search));
        let downloads = &self.environment.downloads;
        let devices = match downloads.catalog.get(downloads.client(), &downloads.hosts) {
            Ok(devices) => devices,
            Err(error) => {
                let text = catalog_failure_text(&error);
                self.log(Severity::Error, text.clone());
                return emit(DonorSearch::Failed(text));
            }
        };
        let engine = match wpi_imagepatch::default_engine() {
            Ok(engine) => engine,
            Err(error) => return emit(DonorSearch::Failed(donor::failed_text(&error))),
        };
        // The patch that the unlock of this phone puts on EFIESP decides
        // which OS versions fit, as in the original.
        let definition = wpi_imagepatch::unlock_definition(spec_b);
        let is_supported = |version: &str| {
            wpi_imagepatch::supports_os_version(&engine, definition, version).unwrap_or(false)
        };
        let reported = Mutex::new(None::<Instant>);
        let report = |report: donor::Report<'_>| match report {
            donor::Report::Looking => emit(DonorSearch::Looking),
            donor::Report::Downloading { name, progress } => {
                let (done, total) = progress.unwrap_or((0, 0));
                let now = Instant::now();
                let mut last = reported
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // The library reports at every read.
                if done > 0
                    && done < total
                    && last.is_some_and(|at| now.duration_since(at) < REPORT_EVERY)
                {
                    return;
                }
                *last = Some(now);
                emit(DonorSearch::Downloading {
                    name: name.to_owned(),
                    done,
                    total,
                });
            }
            other => self.log(Severity::Info, other.to_string()),
        };
        let found = donor::find(
            downloads.client(),
            &downloads.hosts,
            &devices,
            &is_supported,
            &downloads.folder(),
            &report,
            None,
        );
        match found {
            Ok(Some(path)) => match self.ffu_downloaded(&path) {
                DownloadState::Failed(text) => {
                    self.log(Severity::Error, text.clone());
                    emit(DonorSearch::Failed(text));
                }
                _ => emit(DonorSearch::Found(path)),
            },
            Ok(None) => {
                let text = donor::NONE_FOUND_TEXT.to_owned();
                self.log(Severity::Warning, text.clone());
                emit(DonorSearch::Failed(text));
            }
            Err(error) => {
                let text = donor::failed_text(&error);
                self.log(Severity::Error, text.clone());
                emit(DonorSearch::Failed(text));
            }
        }
    }

    /// Puts a file on the list of downloads and on the queue of the
    /// download thread. A file that is on the list already keeps its row.
    fn enqueue(&self, file: &FoundFile, product_type: &str, partial: bool, queue: &Sender<u64>) {
        let partial = partial && file.kind == FoundKind::Ffu;
        let placed = wpi_lumiadb::file_name_from_url(&file.url).and_then(|name| {
            let folder = store::product_folder(&self.environment.downloads.folder(), product_type)?;
            Ok((name, folder))
        });
        let row = |id: u64, name: String, folder: PathBuf, state: DownloadState| DownloadRow {
            id,
            kind: file.kind,
            name,
            url: file.url.clone(),
            folder,
            partial,
            state,
            done: 0,
            total: 0,
            speed: None,
            stopping: false,
        };

        let mut jobs = self.jobs();
        let (name, folder) = match placed {
            Ok(placed) => placed,
            Err(error) => {
                // The names come from the catalog, which is data from the
                // internet: one that would land outside the download folder
                // is refused, and the list says so.
                jobs.last_id += 1;
                let reason = format!("This file cannot be downloaded: {error}.");
                self.log(Severity::Error, format!("{}: {reason}", file.name));
                self.emit(LumiadbEvent::Queued(Box::new(row(
                    jobs.last_id,
                    file.name.clone(),
                    PathBuf::new(),
                    DownloadState::Failed(reason),
                ))));
                return;
            }
        };

        let known = jobs.list.iter().position(|(job, _)| {
            job.url == file.url && job.folder == folder && job.partial == partial
        });
        if let Some(index) = known {
            self.requeue(&mut jobs.list[index], queue);
            return;
        }
        jobs.last_id += 1;
        let job = Job {
            id: jobs.last_id,
            kind: file.kind,
            url: file.url.clone(),
            name: name.clone(),
            folder: folder.clone(),
            partial,
            stop: Arc::default(),
        };
        let id = job.id;
        jobs.list.push((job, Stage::Queued));
        // The row is announced before the download thread can report on it.
        self.emit(LumiadbEvent::Queued(Box::new(row(
            id,
            name,
            folder,
            DownloadState::Waiting,
        ))));
        // The thread is gone only when the program ends.
        let _ = queue.send(id);
    }

    /// Puts a job that has ended on the queue again. One that waits or runs
    /// is left alone.
    fn requeue(&self, (job, stage): &mut (Job, Stage), queue: &Sender<u64>) {
        if *stage != Stage::Idle {
            return;
        }
        job.stop = Arc::default();
        *stage = Stage::Queued;
        self.emit(LumiadbEvent::State {
            id: job.id,
            state: DownloadState::Waiting,
        });
        let _ = queue.send(job.id);
    }

    fn restart(&self, id: u64, queue: &Sender<u64>) {
        let mut jobs = self.jobs();
        if let Some(entry) = jobs.list.iter_mut().find(|(job, _)| job.id == id) {
            self.requeue(entry, queue);
        }
    }

    fn stop(&self, id: u64) {
        let mut jobs = self.jobs();
        let Some((job, stage)) = jobs.list.iter_mut().find(|(job, _)| job.id == id) else {
            return;
        };
        job.stop.store(true, Ordering::SeqCst);
        // A download that still waits has nothing to notice the flag with.
        if *stage == Stage::Queued {
            *stage = Stage::Idle;
            self.emit(LumiadbEvent::State {
                id,
                state: DownloadState::Stopped,
            });
        }
    }

    fn set_share(&self, share: bool) {
        let downloads = &self.environment.downloads;
        match downloads.set_share_flash_results(share) {
            Ok(()) => self.log(
                Severity::Info,
                if share {
                    "Flashing results are shared from now on."
                } else {
                    "Flashing results are not shared from now on. Shared flashing profiles are still looked up."
                },
            ),
            Err(error) => self.log(
                Severity::Error,
                format!("The choice about sharing flashing results could not be saved: {error}"),
            ),
        }
        // What is stored is what counts.
        self.emit(LumiadbEvent::Share(downloads.share_flash_results()));
    }

    fn set_folder(&self, folder: &Path) {
        match self.environment.downloads.choose_folder(folder) {
            Ok(chosen) => {
                self.log(
                    Severity::Info,
                    format!("Download folder: {}", chosen.display()),
                );
                self.emit(LumiadbEvent::Folder(chosen));
            }
            Err(error) => self.log(
                Severity::Error,
                format!("The download folder could not be changed: {error}"),
            ),
        }
    }

    /// Downloads one file. Runs on the download thread.
    fn run(&self, id: u64) {
        let job = {
            let mut jobs = self.jobs();
            // A job that was stopped while it waited is not on turn any
            // more, and one that was started twice runs once.
            let Some((job, stage)) = jobs
                .list
                .iter_mut()
                .find(|(job, stage)| job.id == id && *stage == Stage::Queued)
            else {
                return;
            };
            *stage = Stage::Running;
            job.clone()
        };
        self.emit(LumiadbEvent::State {
            id,
            state: DownloadState::Downloading,
        });
        self.log(
            Severity::Info,
            format!("Downloading {} to {}", job.name, job.folder.display()),
        );

        // A panic is a bug, but it must not take the thread, and with it
        // every later download, along.
        let state =
            panic::catch_unwind(AssertUnwindSafe(|| self.fetch(&job))).unwrap_or_else(|_| {
                DownloadState::Failed(
                    "The download stopped because of an error in this program.".to_owned(),
                )
            });
        match &state {
            DownloadState::Done(text) => self.log(Severity::Info, text.clone()),
            DownloadState::Failed(reason) => {
                self.log(Severity::Error, format!("{}: {reason}", job.name));
            }
            _ => self.log(
                Severity::Info,
                format!("The download of {} was stopped.", job.name),
            ),
        }
        if let Some((_, stage)) = self.jobs().list.iter_mut().find(|(job, _)| job.id == id) {
            *stage = Stage::Idle;
        }
        self.emit(LumiadbEvent::State { id, state });
    }

    /// Fetches the file of a job and does with it what the original does.
    /// Returns the state the download ends in.
    fn fetch(&self, job: &Job) -> DownloadState {
        let client = self.environment.downloads.client();
        let meter = Meter::new(&self.sink, job.id);
        let stop = &*job.stop;

        let path = if job.partial {
            let progress = |done: u64, total: u64| meter.report(false, done, total);
            match partial::download(client, &job.url, &job.folder, Some(&progress), Some(stop)) {
                Ok(done) => done.path,
                Err(Error::Cancelled) => return DownloadState::Stopped,
                Err(error) => return DownloadState::Failed(failure_text(&job.name, &error)),
            }
        } else {
            let progress = |phase: Phase, done: u64, total: u64| {
                meter.report(phase == Phase::Verifying, done, total);
            };
            let options = Options {
                progress: Some(&progress),
                cancel: Some(stop),
                verify_ffu: true,
            };
            match download::download(client, &job.url, &job.folder, &options) {
                Ok(Outcome::Completed(path)) => path,
                Ok(Outcome::Expired) => {
                    let gone = Error::NotFound {
                        url: job.url.clone(),
                    };
                    return DownloadState::Failed(failure_text(&job.name, &gone));
                }
                Ok(Outcome::Failed(error)) | Err(error) => {
                    return if matches!(error, Error::Cancelled) {
                        DownloadState::Stopped
                    } else {
                        DownloadState::Failed(failure_text(&job.name, &error))
                    };
                }
            }
        };

        // A file that was there already had no progress to report, and the
        // check of an image counts other bytes than the download.
        if let Ok(file) = std::fs::metadata(&path) {
            self.emit(LumiadbEvent::Saved {
                id: job.id,
                bytes: file.len(),
            });
        }
        match job.kind {
            FoundKind::Ffu => self.ffu_downloaded(&path),
            FoundKind::Emergency => self.emergency_downloaded(&path),
            // There is no repository for an engineering SBL3; the unlock
            // asks for the file.
            FoundKind::Sbl3 => DownloadState::Done(store::sbl3_downloaded_text(&path)),
        }
    }

    /// Tells the page that a download changed the repository.
    fn repository_changed(&self, said: &str) {
        let mut list = platform::list_repository(&self.environment.settings);
        list.last_change = vec![said.to_owned()];
        (self.sink)(Event::Repository(Box::new(list)));
    }

    /// Adds a downloaded FFU image, complete or partial, to the repository.
    fn ffu_downloaded(&self, path: &Path) -> DownloadState {
        let text = path.to_string_lossy().into_owned();
        // An operation on the phone works on a copy of the settings and
        // writes the copy back when it ends. The image is added after it,
        // or the operation would take it out of the repository again.
        let _turn = self.environment.settings_turn();
        let added = self.environment.settings.change(|config| {
            let identity = wpi_repo::identify_ffu(&text)?;
            Ok(config.add_ffu(
                &text,
                Some(&identity.platform_id),
                identity.firmware_version.as_deref(),
                Some(&identity.os_version),
            ))
        });
        match added {
            Ok(change) => {
                for line in change.messages() {
                    self.log(Severity::Info, line);
                }
                let said = store::ffu_added_text(path);
                self.repository_changed(&said);
                DownloadState::Done(said)
            }
            Err(error) => DownloadState::Failed(format!(
                "{} ({error})",
                without_error_prefix(&store::ffu_not_added_text(path))
            )),
        }
    }

    /// Unpacks the emergency files next to their zip and imports them.
    fn emergency_downloaded(&self, zip: &Path) -> DownloadState {
        let folder = zip.parent().unwrap_or(Path::new("."));
        let folder_text = folder.to_string_lossy().into_owned();
        let _turn = self.environment.settings_turn();
        let imported = store::unpack_zip(zip, folder)
            .map_err(|error| error.to_string())
            .and_then(|_| {
                self.environment.settings.change_with(
                    |config| wpi_repo::emergency::import_folder(config, &folder_text),
                    EmergencyImport::changed,
                )
            });
        match imported {
            Ok(import) => {
                for line in import.messages() {
                    self.log(Severity::Info, line.clone());
                }
                let said = import.to_string();
                if import.added_types.is_empty() && import.already_present == 0 {
                    return DownloadState::Failed(said);
                }
                self.repository_changed(&said);
                DownloadState::Done(said)
            }
            Err(error) => DownloadState::Failed(format!(
                "{} ({error})",
                without_error_prefix(store::EMERGENCY_UNPACK_FAILED_TEXT)
            )),
        }
    }
}

/// The texts of the library start with `Error: ` where the original shows
/// them in a message box. On the list the state already says "Failed".
fn without_error_prefix(text: &str) -> &str {
    text.strip_prefix("Error: ").unwrap_or(text)
}

/// Why the catalog could not be had, and what to do.
fn catalog_failure_text(error: &Error) -> String {
    match error {
        Error::Unreachable { message, .. } => format!(
            "LumiaDB could not be reached ({message}). Check the internet connection and search \
             again."
        ),
        other => format!("The list of LumiaDB could not be read ({other}). Try again later."),
    }
}

/// Why a download failed, in plain words, and what to do.
fn failure_text(name: &str, error: &Error) -> String {
    match error {
        Error::Unreachable { message, .. } => format!(
            "No connection to LumiaDB ({message}). Check the internet connection and start the \
             download again: it goes on where it stopped."
        ),
        Error::NotFound { .. } => {
            format!("LumiaDB does not have \"{name}\". Search again and choose another file.")
        }
        // These say what happened and what to do themselves.
        Error::Damaged { .. } | Error::RangesNotSupported | Error::PartialTooLarge { .. } => {
            error.to_string()
        }
        Error::CutOff | Error::WrongRange { .. } | Error::Status { .. } => format!(
            "The download of \"{name}\" broke off ({error}). Start it again: it goes on where it \
             stopped."
        ),
        Error::Io { .. } => format!(
            "\"{name}\" could not be written ({error}). Check the download folder and the free \
             space on the disk, then start the download again."
        ),
        other => format!("\"{name}\" could not be downloaded ({other}). Start it again."),
    }
}

/// Turns the progress of one download into events: not too many of them,
/// and with the speed.
struct Meter<'a> {
    sink: &'a Sink,
    id: u64,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    checking: bool,
    reported: Option<Instant>,
    /// When how many bytes were there, over the last [`SPEED_WINDOW`].
    samples: VecDeque<(Instant, u64)>,
}

impl<'a> Meter<'a> {
    fn new(sink: &'a Sink, id: u64) -> Self {
        Meter {
            sink,
            id,
            seen: Mutex::default(),
        }
    }

    /// Called by the library, from several threads.
    fn report(&self, checking: bool, done: u64, total: u64) {
        let now = Instant::now();
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if checking != seen.checking {
            *seen = Seen {
                checking,
                ..Seen::default()
            };
        }
        let complete = total > 0 && done >= total;
        if !complete
            && seen
                .reported
                .is_some_and(|last| now.duration_since(last) < REPORT_EVERY)
        {
            return;
        }
        seen.reported = Some(now);

        seen.samples.push_back((now, done));
        while seen.samples.len() > 2
            && seen
                .samples
                .front()
                .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_WINDOW)
        {
            seen.samples.pop_front();
        }
        let speed = seen
            .samples
            .front()
            .filter(|_| !checking)
            .and_then(|(at, had)| {
                let time = now.duration_since(*at);
                (time >= SPEED_AFTER).then(|| {
                    let per_second =
                        u128::from(done.saturating_sub(*had)) * 1000 / time.as_millis().max(1);
                    u64::try_from(per_second).unwrap_or(u64::MAX)
                })
            });
        (self.sink)(Event::Lumiadb(LumiadbEvent::Progress {
            id: self.id,
            checking,
            done,
            total,
            speed,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(state: DownloadState, done: u64, total: u64, speed: Option<u64>) -> DownloadRow {
        DownloadRow {
            id: 1,
            kind: FoundKind::Ffu,
            name: "RM976_demo.ffu".to_owned(),
            url: "demo://files/RM-976/RM976_demo.ffu".to_owned(),
            folder: PathBuf::from("downloads"),
            partial: false,
            state,
            done,
            total,
            speed,
            stopping: false,
        }
    }

    #[test]
    fn progress_texts() {
        let downloading = DownloadState::Downloading;
        assert_eq!(row(downloading.clone(), 0, 0, None).progress_text(), "");
        assert_eq!(
            row(downloading.clone(), 3 << 20, 0, None).progress_text(),
            "3 MB"
        );
        assert_eq!(
            row(downloading.clone(), 3 << 19, 3 << 30, Some(5 << 19)).progress_text(),
            "1.5 MB of 3 GB, 2.5 MB/s"
        );
        assert_eq!(
            row(downloading.clone(), 0, 0, Some(2048)).progress_text(),
            "2 KB/s"
        );
        // A speed is only shown while bytes arrive.
        assert_eq!(
            row(DownloadState::Checking, 1 << 20, 2 << 20, Some(1)).progress_text(),
            "1 MB of 2 MB"
        );
        // All of it is there: the size is enough.
        assert_eq!(
            row(DownloadState::Done(String::new()), 2 << 20, 2 << 20, None).progress_text(),
            "2 MB"
        );
        assert_eq!(row(downloading.clone(), 1, 4, None).fraction(), Some(0.25));
        assert_eq!(row(downloading.clone(), 9, 4, None).fraction(), Some(1.0));
        assert_eq!(row(downloading, 9, 0, None).fraction(), None);
    }

    #[test]
    fn the_product_type_is_found_in_a_usb_name_in_brackets() {
        let found = |name| product_type_in_name(name);
        assert_eq!(
            found("Lumia 640 Dual SIM (RM-1077)").as_deref(),
            Some("RM-1077")
        );
        assert_eq!(found("Lumia 630 (rm-976)").as_deref(), Some("RM-976"));
        assert_eq!(found("Lumia 950 (RM1104)").as_deref(), Some("RM-1104"));
        assert_eq!(
            found("Lumia (Dual SIM) ( RM-1085 )").as_deref(),
            Some("RM-1085")
        );
        for name in [
            "Lumia 630",
            "RM-976",
            "",
            "Lumia 630 (RM-976",
            "Lumia (RM)",
            "Lumia (RM-12)",
            "Lumia (RM-12345)",
            "Lumia (RM-97a)",
            "Lumia (RX-976)",
            "Lumia (976)",
            "Lumia (RM 976)",
        ] {
            assert_eq!(found(name), None, "{name}");
        }
    }

    #[test]
    fn the_code_of_a_phone_of_another_type_does_not_stay() {
        let mut state = AppState::new(true);
        state
            .lumiadb
            .fill_from_phone(Some("RM-976"), Some("059V1R8"));
        // The same phone in another mode tells its type only: the code stays.
        assert!(!state.lumiadb.fill_from_phone(Some("RM-976"), None));
        assert_eq!(state.lumiadb.product_code, "059V1R8");
        // Another phone: its type, and no code until it tells one.
        assert!(state.lumiadb.fill_from_phone(Some("RM-1077"), None));
        assert_eq!(state.lumiadb.product_type, "RM-1077");
        assert_eq!(state.lumiadb.product_code, "");
        // A code that was typed is the user's and stays.
        state.lumiadb_command(LumiadbCommand::SetProductCode("059X159".to_owned()));
        state.lumiadb.fill_from_phone(Some("RM-976"), None);
        assert_eq!(state.lumiadb.product_type, "RM-976");
        assert_eq!(state.lumiadb.product_code, "059X159");
    }

    #[test]
    fn what_the_phone_tells_never_overwrites_what_was_typed() {
        let mut state = AppState::new(true);
        assert!(state.lumiadb.fill_from_phone(Some("RM-976"), None));
        assert!(!state.lumiadb.fill_from_phone(Some(" RM-976 "), Some(" ")));
        assert_eq!(state.lumiadb.product_type, "RM-976");
        assert_eq!(state.lumiadb.product_code, "");
        state.lumiadb_command(LumiadbCommand::SetProductType("RM-821".to_owned()));
        assert!(
            state
                .lumiadb
                .fill_from_phone(Some("RM-976"), Some("059V1R8"))
        );
        assert_eq!(state.lumiadb.product_type, "RM-821");
        assert_eq!(state.lumiadb.product_code, "059V1R8");
        state.lumiadb_command(LumiadbCommand::SetProductCode("X".to_owned()));
        assert!(
            !state
                .lumiadb
                .fill_from_phone(Some("RM-976"), Some("059V1R8"))
        );
        assert_eq!(state.lumiadb.product_type, "RM-821");
        assert_eq!(state.lumiadb.product_code, "X");
    }

    #[test]
    fn failures_say_what_to_do() {
        let unreachable = Error::Unreachable {
            url: "u".to_owned(),
            message: "no route".to_owned(),
        };
        assert_eq!(
            failure_text("a.ffu", &unreachable),
            "No connection to LumiaDB (no route). Check the internet connection and start the \
             download again: it goes on where it stopped."
        );
        assert_eq!(
            failure_text(
                "a.ffu",
                &Error::NotFound {
                    url: "u".to_owned()
                }
            ),
            "LumiaDB does not have \"a.ffu\". Search again and choose another file."
        );
        assert_eq!(
            failure_text(
                "a.ffu",
                &Error::Damaged {
                    file: "a.ffu".to_owned()
                }
            ),
            "The download is damaged. What arrived of \"a.ffu\" does not match the checksums in \
             the FFU-image. Try again."
        );
        assert!(failure_text("a.ffu", &Error::CutOff).ends_with("it goes on where it stopped."));
        assert_eq!(
            catalog_failure_text(&unreachable),
            "LumiaDB could not be reached (no route). Check the internet connection and search \
             again."
        );
        assert_eq!(
            without_error_prefix("Error: \"a\" was downloaded."),
            "\"a\" was downloaded."
        );
    }

    #[test]
    fn the_meter_leaves_reports_out_and_tells_the_speed() {
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let record = Arc::clone(&events);
        let sink: Sink = Arc::new(move |event| record.lock().unwrap().push(event));
        let meter = Meter::new(&sink, 7);
        meter.report(false, 0, 1000);
        // Too soon after the first one.
        meter.report(false, 10, 1000);
        // The end is always told.
        meter.report(false, 1000, 1000);
        // Another phase starts over.
        meter.report(true, 0, 500);
        let events = events.lock().unwrap();
        let reports: Vec<(bool, u64)> = events
            .iter()
            .map(|event| match event {
                Event::Lumiadb(LumiadbEvent::Progress {
                    id: 7,
                    checking,
                    done,
                    speed: None,
                    ..
                }) => (*checking, *done),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(reports, [(false, 0), (false, 1000), (true, 0)]);
    }

    #[test]
    fn offline_downloads_refuse_every_request() {
        let downloads = Downloads::offline();
        assert!(matches!(
            downloads
                .client()
                .head("https://example.invalid/x", Limits::default()),
            Err(Error::Unreachable { .. })
        ));
        assert!(matches!(
            downloads
                .client()
                .get("https://example.invalid/x", None, Limits::default()),
            Err(Error::Unreachable { .. })
        ));
        assert_eq!(real_clients_made(), 0);
    }

    #[test]
    fn the_download_folder_is_the_default_until_one_is_chosen() {
        let folder = std::env::temp_dir().join("wpi-gui-test-default-folder");
        let downloads = Downloads::with(Arc::new(NoNetwork), Hosts::default(), &folder);
        assert_eq!(downloads.folder(), folder);
        let chosen = tempfile::tempdir().unwrap();
        let other = chosen.path().join("made").join("here");
        assert_eq!(downloads.choose_folder(&other).unwrap(), other);
        assert!(other.is_dir());
        assert_eq!(downloads.folder(), other);
        // A clone shares the choice.
        assert_eq!(downloads.clone().folder(), other);
    }
}
