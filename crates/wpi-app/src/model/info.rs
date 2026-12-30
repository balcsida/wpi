//! What the Info screen shows for a phone, read from the phone mode by mode.
//!
//! The pages follow the info screens of the original: the same sections, the
//! same labels and the same questions to the phone, in the same order.

use std::fmt::Display;

use lumia_flashapp::{
    BootManager, DEFAULT_TRANSFER_TIMEOUT, FAST_PROBE_TIMEOUT, FlashApp, Fuse, PhoneInfoApp,
};
use lumia_ncsd::NokiaCareSuite;
use ms_simpleio::SimpleIo;
use ms_ufp::Ufp;
use wpi_bytes::hex;
use wpi_core::{Mode, Phone};
use wpi_transport::{Transport, TransportError};

use super::event::Severity;

/// What the original shows for a value that the phone does not give.
pub const NOT_REPORTED: &str = "Not reported";

/// What helps when a phone that runs Windows does not answer in time, one
/// sentence each. A Lumia stops listening for the questions of this program
/// when its USB connection is set up a second time without the cable being
/// pulled, which is what handing it to a virtual machine does. Seen with a
/// Lumia 640 and a macOS guest: plugging it in again outside the virtual
/// machine made it answer.
pub const SILENT_PHONE_ADVICE: [&str; 2] = [
    "Unplug the phone and plug it in again.",
    "A phone that runs Windows can stop answering when it is handed to a virtual machine: use \
     this program outside the virtual machine then.",
];

/// [`SILENT_PHONE_ADVICE`] as one text.
pub fn silent_phone_advice() -> String {
    SILENT_PHONE_ADVICE.join(" ")
}

/// Whether a text of a failed operation says that the phone did not answer
/// in time.
pub(crate) fn says_no_answer_in_time(text: &str) -> bool {
    text.contains(&TransportError::Timeout.to_string())
}

/// How a value is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Plain text.
    Plain,
    /// A security feature that is off or open. Green in the original.
    Open,
    /// A security feature that is on. Red in the original.
    Locked,
    /// A value the phone did not give.
    Missing,
}

/// One labelled value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// What the value is.
    pub label: String,
    /// The value. Several lines when the phone has several, like two IMEIs.
    pub value: String,
    /// How it is drawn.
    pub tone: Tone,
}

/// A titled group of values.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Section {
    /// The heading.
    pub title: String,
    /// Paragraphs above the values.
    pub intro: Vec<String>,
    /// The values.
    pub rows: Vec<Row>,
    /// Paragraphs below the values.
    pub notes: Vec<String>,
}

impl Section {
    fn new(title: &str) -> Self {
        Section {
            title: title.to_owned(),
            ..Section::default()
        }
    }

    fn row(&mut self, label: &str, value: impl Into<String>) {
        self.toned(label, value, Tone::Plain);
    }

    fn toned(&mut self, label: &str, value: impl Into<String>, tone: Tone) {
        self.rows.push(Row {
            label: label.to_owned(),
            value: value.into(),
            tone,
        });
    }

    /// A value that may be missing; a missing one reads "Not reported".
    fn optional(&mut self, label: &str, value: Option<String>) {
        match value.filter(|text| !text.is_empty()) {
            Some(text) => self.row(label, text),
            None => self.toned(label, NOT_REPORTED, Tone::Missing),
        }
    }

    /// A flag that is green in the original when it is `open`.
    fn flag(&mut self, label: &str, open: bool, when_open: &str, when_locked: &str) {
        if open {
            self.toned(label, when_open, Tone::Open);
        } else {
            self.toned(label, when_locked, Tone::Locked);
        }
    }
}

/// Everything the Info screen shows for one phone in one mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoPage {
    /// The mode the phone was in when it was read.
    pub mode: Mode,
    /// The groups of values.
    pub sections: Vec<Section>,
    /// The platform ID that an FFU image has to be made for, when the mode
    /// tells it (flash mode, the flashing platform and SimpleIO do).
    pub platform_id: Option<String>,
    /// The firmware version on the phone, when the mode tells it.
    pub firmware: Option<String>,
    /// The product type, such as `RM-976`, when the mode tells it (normal
    /// and label mode and the phone info application do). The Download page
    /// looks the phone up by it.
    pub product_type: Option<String>,
    /// The product code, such as `059V1R8`, when the mode tells it.
    pub product_code: Option<String>,
    /// The Public ID of the phone, when the mode tells it (normal, label and
    /// flash mode and the flashing platform do). `None` also when the phone
    /// gave only zero bytes, which tells nothing.
    pub public_id: Option<Vec<u8>>,
    /// Whether the security flags of the phone forbid mass storage mode, when
    /// the mode tells it. The original shows this on its mode screen.
    pub bootloader_security: Option<bool>,
    /// Whether the phone looks unlocked: UEFI Secure Boot is off on a phone
    /// with boot loader spec B. The original restores the boot loader of such
    /// a phone before it flashes an original FFU.
    pub looks_unlocked: bool,
    /// The names of the log files the phone can hand out (normal mode).
    pub log_files: Vec<String>,
    /// Set when reading stopped early because the phone no longer answered.
    pub incomplete: Option<String>,
    /// Whether a phone that runs Windows did not answer in time.
    /// [`SILENT_PHONE_ADVICE`] says what helps then.
    pub silent: bool,
}

impl InfoPage {
    /// A page for a phone in `mode` that shows nothing yet.
    pub fn new(mode: Mode) -> Self {
        InfoPage {
            mode,
            sections: Vec::new(),
            platform_id: None,
            firmware: None,
            product_type: None,
            product_code: None,
            public_id: None,
            bootloader_security: None,
            looks_unlocked: false,
            log_files: Vec::new(),
            incomplete: None,
            silent: false,
        }
    }

    /// The value with this label in the section with this title.
    pub fn value(&self, section: &str, label: &str) -> Option<&str> {
        self.row(section, label).map(|row| row.value.as_str())
    }

    /// The row with this label in the section with this title.
    pub fn row(&self, section: &str, label: &str) -> Option<&Row> {
        self.sections
            .iter()
            .find(|candidate| candidate.title == section)?
            .rows
            .iter()
            .find(|row| row.label == label)
    }
}

/// The name of a mode as the original writes it on its screens.
pub fn mode_title(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "Normal (Windows Phone OS)",
        Mode::Label => "Label",
        Mode::BootManager => "Bootloader",
        Mode::Flash => "Flash",
        Mode::PhoneInfo => "Bootloader (Phone Info)",
        Mode::Ufp => "Unified Flashing Platform",
        Mode::SimpleIo => "SimpleIO",
        Mode::QualcommDownload => "Qualcomm Emergency Download",
        Mode::QualcommFlash => "Qualcomm Emergency Flash",
        Mode::MassStorage => "Mass Storage",
    }
}

/// Tells an error that only means "the phone has no such value" from one
/// after which the conversation cannot go on.
trait Lost {
    fn connection_lost(&self) -> bool;

    /// Whether the phone took or gave nothing in the time allowed.
    fn timed_out(&self) -> bool {
        false
    }
}

impl Lost for lumia_ncsd::Error {
    fn connection_lost(&self) -> bool {
        !self.is_not_reported()
    }

    fn timed_out(&self) -> bool {
        matches!(self, Self::BadConnection(TransportError::Timeout))
    }
}

impl Lost for lumia_flashapp::Error {
    fn connection_lost(&self) -> bool {
        matches!(self, Self::BadConnection(_))
    }
}

impl Lost for ms_ufp::Error {
    fn connection_lost(&self) -> bool {
        matches!(self, Self::Send(_) | Self::NoAnswer(_))
    }
}

impl Lost for ms_simpleio::Error {
    fn connection_lost(&self) -> bool {
        matches!(self, Self::BadConnection(_))
    }
}

/// Asks the questions of one page and keeps track of a phone that stops
/// answering.
struct Probe<'a> {
    log: &'a mut dyn FnMut(Severity, String),
    lost: Option<String>,
    /// The phone was lost because it did not answer in time.
    timed_out: bool,
}

impl Probe<'_> {
    /// Asks one question. Returns `None` when the phone has no answer, and
    /// asks nothing more once the phone stopped answering: every further
    /// question would wait for its whole time limit.
    fn ask<T, E: Lost + Display>(&mut self, query: impl FnOnce() -> Result<T, E>) -> Option<T> {
        if self.lost.is_some() {
            return None;
        }
        match query() {
            Ok(value) => Some(value),
            Err(error) => {
                if error.connection_lost() {
                    self.timed_out = error.timed_out();
                    self.lost = Some(error.to_string());
                }
                None
            }
        }
    }

    fn note(&mut self, line: String) {
        (self.log)(Severity::Info, line);
    }

    fn warn(&mut self, line: String) {
        (self.log)(Severity::Warning, line);
    }
}

/// Reads the info page of a connected phone.
///
/// Never fails: what the phone does not give is shown as missing, and a
/// phone that stops answering leaves a page that says so. `log` gets the
/// lines that the original writes to its log.
pub fn read<L: Transport>(phone: &mut Phone<L>, log: &mut dyn FnMut(Severity, String)) -> InfoPage {
    let mut probe = Probe {
        log,
        lost: None,
        timed_out: false,
    };
    let mut page = InfoPage::new(phone.mode());
    match phone {
        Phone::Normal(suite) => normal(suite, &mut probe, &mut page),
        Phone::Label(suite) => label(suite, &mut probe, &mut page),
        Phone::BootManager(manager) => boot_manager(manager, &mut probe, &mut page),
        Phone::Flash(app) => flash(app, &mut probe, &mut page),
        Phone::PhoneInfo(app) => phone_info(app, &mut probe, &mut page),
        Phone::Ufp(ufp) => flashing_platform(ufp, &mut probe, &mut page),
        Phone::SimpleIo(io) => simple_io(io, &mut probe, &mut page),
        Phone::QualcommDownload(_) | Phone::QualcommFlash(_) => emergency(&mut page),
        Phone::MassStorage => mass_storage(&mut page),
    }
    if let Some(reason) = probe.lost.take() {
        probe.warn(format!(
            "The phone stopped answering while its info was read: {reason}"
        ));
        if probe.timed_out && page.mode == Mode::Normal {
            probe.warn(silent_phone_advice());
            page.silent = true;
        }
        page.incomplete = Some(reason);
    }
    page
}

fn mac(bytes: &[u8]) -> String {
    hex::encode_upper(bytes, ":")
}

fn spaced(bytes: &[u8]) -> String {
    hex::encode_upper(bytes, " ")
}

fn general(mode: Mode) -> Section {
    let mut section = Section::new("General info");
    section.row("Operating mode", mode_title(mode));
    section
}

const BACK_TO_WINDOWS: &str = "To let the phone go back to Windows, boot to Normal mode.";

/// What the page says in the two modes in which the boot loader takes an
/// image: SimpleIO mode and the flashing platform (UFP).
const TAKES_AN_IMAGE: &str =
    "An original FFU image can be flashed to the phone in this mode: see the Flash page.";

/// The product type in a manufacturer model name: `RM-976_eu_euro1_212`
/// starts with it. `None` for a name that starts with nothing.
fn type_of_model(model: &str) -> Option<String> {
    let product_type = model.split('_').next().unwrap_or_default().trim();
    (!product_type.is_empty()).then(|| product_type.to_owned())
}

fn normal<L: Transport>(suite: &mut NokiaCareSuite<L>, probe: &mut Probe<'_>, page: &mut InfoPage) {
    let operator = probe.ask(|| suite.operator_name());
    probe.note(format!("Operator: {}", operator.as_deref().unwrap_or("")));
    let model = probe.ask(|| suite.manufacturer_model_name());
    probe.note(format!(
        "Manufacturer Model Name: {}",
        model.as_deref().unwrap_or("")
    ));
    let product_code = probe.ask(|| suite.product_code());
    probe.note(format!(
        "Product Code: {}",
        product_code.as_deref().unwrap_or("")
    ));
    let firmware = probe.ask(|| suite.firmware_version());
    probe.note(format!("Firmware: {}", firmware.as_deref().unwrap_or("")));
    let hardware = probe.ask(|| suite.hardware_version());
    probe.note(format!("HWID: {}", hardware.as_deref().unwrap_or("")));

    // A phone with two SIM slots has two IMEIs. A phone with one answers the
    // question for the second with an error.
    let mut imei = probe.ask(|| suite.serial_number(Some(0)));
    if let Some(second) = probe
        .ask(|| suite.serial_number(Some(1)))
        .filter(|second| !second.is_empty())
    {
        imei = Some(match imei {
            Some(first) => format!("{first}\n{second}"),
            None => second,
        });
    }

    let public_id = probe.ask(|| suite.public_id());
    if let Some(id) = &public_id {
        probe.note(format!("Public ID: {}", spaced(id)));
    }
    let bluetooth = probe.ask(|| suite.bluetooth_address());
    if let Some(address) = &bluetooth {
        probe.note(format!("Bluetooth MAC: {}", spaced(address)));
    }
    let mut wlan = Vec::new();
    for number in 1..=4u8 {
        let address = probe.ask(|| suite.wlan_mac_address(number));
        if let Some(address) = &address {
            probe.note(format!("WLAN MAC {number}: {}", spaced(address)));
        }
        wlan.push(address);
    }

    if let Some(enabled) = probe.ask(|| suite.bootloader_security_enabled()) {
        probe.note(format!(
            "Bootloader Security: {}",
            if enabled { "Enabled" } else { "Disabled" }
        ));
    }
    let sim_lock = probe.ask(|| suite.simlock_active());
    if let Some(active) = sim_lock {
        probe.note(format!(
            "Simlock: {}",
            if active { "Active" } else { "Unlocked" }
        ));
    }
    let certificates = probe.ask(|| suite.uefi_certificate_status());

    let product_type = probe.ask(|| suite.product_type());
    let platform_secure_boot = probe.ask(|| suite.platform_secure_boot_enabled());
    let secure_ffu = probe.ask(|| suite.secure_ffu_enabled());
    let debug_disabled = probe.ask(|| suite.debug_disabled());
    let shk = probe.ask(|| suite.shk_enabled());
    let rdc = probe.ask(|| suite.certificate_available("RDC"));
    let boot_methods = probe.ask(|| suite.test_mode_boot_methods());
    let log_files = probe.ask(|| suite.supported_log_files());

    let mut section = general(Mode::Normal);
    section.rows.insert(
        0,
        Row {
            label: "Brand / model".to_owned(),
            value: match &model {
                Some(model) => format!("Nokia Lumia {model}"),
                None => NOT_REPORTED.to_owned(),
            },
            tone: if model.is_some() {
                Tone::Plain
            } else {
                Tone::Missing
            },
        },
    );
    // The original takes the product type from the model name, and so does
    // this; the type designator is asked for when the name has none.
    page.product_type = model
        .as_deref()
        .and_then(type_of_model)
        .or_else(|| product_type.clone());
    page.product_code = product_code.clone();
    page.public_id = public_id.as_deref().and_then(known_id);
    section.optional("Product code", product_code);
    section.optional("Operator", operator);
    section.optional("Firmware version", firmware.clone());
    section.optional("Hardware version", hardware);
    section.optional("Product type", product_type);
    page.sections.push(section);
    page.firmware = firmware;

    let mut section = Section::new("Phone identity");
    section.optional("IMEI", imei);
    section.optional("Public Phone ID", public_id.as_deref().map(spaced));
    for (index, address) in wlan.iter().enumerate() {
        // The original leaves the addresses that a phone does not have empty.
        if index == 0 || address.is_some() {
            section.optional(
                &format!("WLAN MAC {}", index + 1),
                address.as_deref().map(mac),
            );
        }
    }
    section.optional("Bluetooth MAC", bluetooth.as_deref().map(mac));
    page.sections.push(section);

    let mut section = Section::new("Security");
    let certificates = certificates.unwrap_or_default();
    section.optional("Boot policy", certificates.boot_policy);
    section.optional("DB", certificates.db);
    section.optional("DBX", certificates.dbx);
    section.optional("KEK", certificates.kek);
    section.optional("PK", certificates.pk);
    let on_off = |flag: Option<bool>, on: &str, off: &str| {
        flag.map(|flag| if flag { on } else { off }.to_owned())
    };
    section.optional("Sim lock", on_off(sim_lock, "Enabled", "Disabled"));
    section.optional(
        "Platform Secure Boot",
        on_off(platform_secure_boot, "Enabled", "Disabled"),
    );
    section.optional("Secure FFU", on_off(secure_ffu, "Enabled", "Disabled"));
    // The phone reports whether debugging is disabled.
    section.optional("Debugging", on_off(debug_disabled, "Disabled", "Enabled"));
    section.optional("SHK", on_off(shk, "Enabled", "Disabled"));
    section.optional("RDC certificate", on_off(rdc, "Present", "Not present"));
    section
        .notes
        .push("For more detailed and accurate status info, switch to Flash mode.".to_owned());
    page.sections.push(section);

    let mut section = Section::new("Service");
    section.optional(
        "Test mode boot",
        boot_methods.map(|methods| {
            if methods.is_empty() {
                "None".to_owned()
            } else {
                methods.join(", ")
            }
        }),
    );
    section.optional(
        "Device logs",
        log_files.as_ref().map(|names| names.join(", ")),
    );
    page.sections.push(section);
    page.log_files = log_files.unwrap_or_default();
}

fn label<L: Transport>(suite: &mut NokiaCareSuite<L>, probe: &mut Probe<'_>, page: &mut InfoPage) {
    let terminal = probe.ask(|| suite.terminal_challenge());
    let public_id = terminal
        .as_ref()
        .and_then(|response| response.public_id().map(<[u8]>::to_vec));
    let root_key_hash = terminal
        .as_ref()
        .and_then(|response| response.root_key_hash().map(<[u8]>::to_vec));
    if let Some(id) = &public_id {
        probe.note(format!("Public ID: {}", spaced(id)));
    }
    if let Some(hash) = &root_key_hash {
        probe.note(format!("RootKeyHash: {}", spaced(hash)));
    }

    let model = probe.ask(|| suite.manufacturer_model_name());
    probe.note(format!(
        "Manufacturer Model Name: {}",
        model.as_deref().unwrap_or("")
    ));
    let product_code = probe.ask(|| suite.product_code());
    probe.note(format!(
        "Product Code: {}",
        product_code.as_deref().unwrap_or("")
    ));
    let firmware = probe.ask(|| suite.firmware_version());
    probe.note(format!("Firmware: {}", firmware.as_deref().unwrap_or("")));
    let imei = probe.ask(|| suite.serial_number(None));
    let bluetooth = probe.ask(|| suite.bluetooth_address());
    if let Some(address) = &bluetooth {
        probe.note(format!("Bluetooth MAC: {}", spaced(address)));
    }
    let wlan = probe.ask(|| suite.wlan_mac_address(1));
    if let Some(address) = &wlan {
        probe.note(format!("WLAN MAC: {}", spaced(address)));
    }
    let production_done = probe.ask(|| suite.production_done()).unwrap_or(false);
    probe.note(format!(
        "Bootloader Security: {}",
        if production_done {
            "Enabled"
        } else {
            "Disabled"
        }
    ));
    // The original goes on to write an item of the modem's memory and read
    // it back, and shows nothing of it. An info screen should not write to
    // the phone, so that is left out.

    let mut section = general(Mode::Label);
    section.rows.insert(
        0,
        Row {
            label: "Brand / model".to_owned(),
            value: match &model {
                Some(model) => format!("Nokia Lumia {model}"),
                None => NOT_REPORTED.to_owned(),
            },
            tone: if model.is_some() {
                Tone::Plain
            } else {
                Tone::Missing
            },
        },
    );
    page.product_type = model.as_deref().and_then(type_of_model);
    page.product_code = product_code.clone();
    page.public_id = public_id.as_deref().and_then(known_id);
    section.optional("Product code", product_code);
    section.optional("Firmware version", firmware.clone());
    page.sections.push(section);
    page.firmware = firmware;

    let mut section = Section::new("Phone identity");
    section.optional("IMEI", imei);
    section.optional("Root Key Hash", root_key_hash.as_deref().map(spaced));
    section.optional("Public Phone ID", public_id.as_deref().map(spaced));
    section.optional("WLAN MAC", wlan.as_deref().map(mac));
    section.optional("Bluetooth MAC", bluetooth.as_deref().map(mac));
    page.sections.push(section);
}

fn bootloader_spec(protocol_major: u8) -> &'static str {
    if protocol_major < 2 {
        "Lumia Bootloader Spec A"
    } else {
        "Lumia Bootloader Spec B"
    }
}

fn boot_manager<L: Transport>(
    manager: &mut BootManager<L>,
    probe: &mut Probe<'_>,
    page: &mut InfoPage,
) {
    let info = probe.ask(|| manager.read_phone_info());
    let mut section = general(Mode::BootManager);
    if let Some(info) = info {
        for line in info.log_lines() {
            probe.note(line);
        }
        // The original shows no versions here. They cost one question that
        // the boot manager answers anyway, and tell spec A from spec B.
        section.row(
            "Boot manager",
            format!(
                "{}.{}",
                info.boot_manager_version_major, info.boot_manager_version_minor
            ),
        );
        section.row(
            "Flash app",
            format!(
                "{}.{}",
                info.flash_app_version_major, info.flash_app_version_minor
            ),
        );
        section.row(
            "Bootloader",
            bootloader_spec(info.flash_app_protocol_version_major),
        );
    }
    section.notes.push("Phone is booting...".to_owned());
    section.notes.push(
        "The boot-process was interrupted as soon as the bootloader was detected. This allows \
         you to configure the phone or flash a ROM before it boots to the OS. You can also try \
         this when the phone is not booting properly. To let the phone go back to Windows, boot \
         to Normal mode."
            .to_owned(),
    );
    page.sections.push(section);
}

/// The name of the maker of the eMMC, from the first two bytes of its ID.
fn emmc_manufacturer(id: u16) -> Option<&'static str> {
    match id {
        0x0002 | 0x0045 => Some("SanDisk"),
        0x0011 => Some("Toshiba"),
        0x0013 => Some("Micron"),
        0x0015 => Some("Samsung"),
        0x0090 => Some("Hynix"),
        0x0070 => Some("Kingston"),
        0x00EC => Some("GigaDevice"),
        _ => None,
    }
}

/// The size of the storage as the original writes it: in GB, cut off after
/// one decimal.
fn storage_size(sectors: u32) -> String {
    let tenths = u64::from(sectors) * 0x200 * 10 / (1024 * 1024 * 1024);
    if tenths % 10 == 0 {
        format!("{} GB", tenths / 10)
    } else {
        format!("{}.{} GB", tenths / 10, tenths % 10)
    }
}

fn sectors_of(value: &[u8]) -> Option<u32> {
    let bytes: [u8; 4] = value.get(..4)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

/// The public ID from the value of parameter `PID`: what follows its first
/// four bytes, or twenty zero bytes when the value is too short, as in the
/// original.
fn public_id_of(value: Option<Vec<u8>>) -> Vec<u8> {
    match value {
        Some(value) if value.len() > 4 => value[4..].to_vec(),
        _ => vec![0; 20],
    }
}

/// A Public ID that tells something: not empty, and not only zero bytes.
fn known_id(public_id: &[u8]) -> Option<Vec<u8>> {
    public_id
        .iter()
        .any(|byte| *byte != 0)
        .then(|| public_id.to_vec())
}

const SAMSUNG_NOTE: &str =
    "Read the Getting started section for important information about Samsung eMMC.";

const FUSES: [(Fuse, &str); 15] = [
    (Fuse::SecureBoot, "SECURE_BOOT"),
    (Fuse::FfuVerify, "FFU_VERIFY"),
    (Fuse::Jtag, "JTAG"),
    (Fuse::Shk, "SHK"),
    (Fuse::Simlock, "SIMLOCK"),
    (Fuse::ProductionDone, "PRODUCTION_DONE"),
    (Fuse::Rkh, "RKH"),
    (Fuse::PublicId, "PUBLIC_ID"),
    (Fuse::Dak, "DAK"),
    (Fuse::SecGen, "SEC_GEN"),
    (Fuse::OemId, "OEM_ID"),
    (Fuse::FastBoot, "FAST_BOOT"),
    (Fuse::SpdmSecMode, "SPDM_SEC_MODE"),
    (Fuse::RpmWdog, "RPM_WDOG"),
    (Fuse::Ssm, "SSM"),
];

fn flash<L: Transport>(app: &mut FlashApp<L>, probe: &mut Probe<'_>, page: &mut InfoPage) {
    // A stalled flash application answers nothing. With the short limit the
    // screen learns that in seconds, as in the original.
    let _ = app.set_transfer_timeout(FAST_PROBE_TIMEOUT);
    flash_with_short_limit(app, probe, page);
    let _ = app.set_transfer_timeout(DEFAULT_TRANSFER_TIMEOUT);
}

fn flash_with_short_limit<L: Transport>(
    app: &mut FlashApp<L>,
    probe: &mut Probe<'_>,
    page: &mut InfoPage,
) {
    let status = app.read_security_status().ok();
    if status.is_none()
        && app.last_communication_failed()
        && app.read_phone_info(false).is_err()
        && app.last_communication_failed()
    {
        probe.warn(
            "Phone in Flash mode did not respond to status queries; skipping further info polling."
                .to_owned(),
        );
        let mut section = general(Mode::Flash);
        section.notes.push(
            "The phone is in Flash mode, but it does not answer. It may be stalled: restart it \
             by holding the power button until it vibrates."
                .to_owned(),
        );
        page.sections.push(section);
        return;
    }

    let flags = probe.ask(|| app.read_security_flags());
    match flags {
        Some(flags) => probe.note(format!("Security flags: 0x{flags:08X}")),
        None => probe.note("Security flags could not be read".to_owned()),
    }

    let mut platform_name = probe.ask(|| app.read_string_param("DPI"));
    let public_id = public_id_of(probe.ask(|| app.read_param("PID")));
    probe.note(format!("Public ID: {}", spaced(&public_id)));
    page.public_id = known_id(&public_id);
    let mut root_key_hash = probe.ask(|| app.read_param("RRKH"));

    let storage_id = probe.ask(|| app.read_param("CID"));
    let storage_sectors = probe
        .ask(|| app.read_param("EMS"))
        .and_then(|value| sectors_of(&value));
    let (storage, samsung_note) = match (&storage_id, storage_sectors) {
        (Some(id), Some(sectors)) if id.len() >= 2 => {
            let maker = u16::from_be_bytes([id[0], id[1]]);
            let size = storage_size(sectors);
            let text = match emmc_manufacturer(maker) {
                Some(name) => format!("{name} {size}"),
                None => size,
            };
            (text, maker == 0x0015)
        }
        _ => ("Unknown".to_owned(), true),
    };

    let charging = match probe.ask(|| app.read_current_charge_current()) {
        Some(current) => {
            let level = probe.ask(|| app.read_current_charge_level()).unwrap_or(0);
            if current < 0 {
                format!("{level}% - {} mA (discharging)", current.unsigned_abs())
            } else {
                format!("{level}% - {current} mA (charging)")
            }
        }
        None => "Unknown".to_owned(),
    };
    probe.note(format!("Charging status: {charging}"));

    let info = probe.ask(|| app.read_phone_info(true));
    let spec = info
        .as_ref()
        .map(|info| bootloader_spec(info.flash_app_protocol_version_major));
    if let Some(spec) = spec {
        probe.note(format!("Bootloader: {spec}"));
    }
    if root_key_hash.is_none() {
        root_key_hash = info.as_ref().and_then(|info| info.root_key_hash.clone());
    }
    let root_key_hash = root_key_hash.unwrap_or_else(|| vec![0; 32]);
    probe.note(format!("Root Key Hash: {}", spaced(&root_key_hash)));
    if platform_name.is_none() {
        platform_name = info.as_ref().and_then(|info| info.platform_id.clone());
    }
    probe.note(format!(
        "Platform Name: {}",
        platform_name.as_deref().unwrap_or("")
    ));

    // The security state comes from parameter SS, or from the info of the
    // flash application when the phone does not have that parameter.
    struct Security {
        platform_secure_boot: bool,
        uefi_secure_boot: bool,
        qfuse: bool,
        authenticated: bool,
        rdc: bool,
        effective_bootloader_security: bool,
        native_debug: bool,
    }
    let security = match (&status, &info) {
        (Some(status), _) => Some(Security {
            platform_secure_boot: status.platform_secure_boot_status,
            uefi_secure_boot: status.uefi_secure_boot_status,
            qfuse: status.secure_ffu_efuse_status,
            authenticated: status.authentication_status,
            rdc: status.rdc_status,
            effective_bootloader_security: status.secure_ffu_efuse_status
                && !status.authentication_status
                && !status.rdc_status,
            native_debug: !status.debug_status,
        }),
        (None, Some(info)) => Some(Security {
            platform_secure_boot: info.platform_secure_boot_enabled,
            uefi_secure_boot: info.uefi_secure_boot_enabled,
            qfuse: info.secure_ffu_enabled,
            authenticated: info.authenticated,
            rdc: info.rdc_present,
            // The original takes the opposite of "is secure" here, which
            // reads as a slip: its label says "security", not "unlocked".
            effective_bootloader_security: info.is_bootloader_secure,
            native_debug: !info.jtag_disabled,
        }),
        (None, None) => None,
    };

    let mut section = Section::new("General info");
    section.optional("Platform name", platform_name);
    section.row("Operating mode", mode_title(Mode::Flash));
    section.row("Charging status", charging);
    section.row("Storage", storage);
    if let Some(spec) = spec {
        section.row("Bootloader", spec);
    }
    if samsung_note {
        section.notes.push(SAMSUNG_NOTE.to_owned());
    }
    section.notes.push(BACK_TO_WINDOWS.to_owned());
    page.sections.push(section);

    let mut section = Section::new("Phone identity");
    section.row("Root Key Hash", spaced(&root_key_hash));
    section.row("Public Phone ID", spaced(&public_id));
    page.sections.push(section);

    if let Some(security) = &security {
        probe.note(format!(
            "Effective Bootloader Security Status: {}",
            security.effective_bootloader_security
        ));
        probe.note(format!(
            "Effective Secure Boot Status: {}",
            security.platform_secure_boot && security.uefi_secure_boot
        ));

        let mut section = Section::new("Bootloader Security");
        section.intro.push(
            "If either one of these flags is green, the effective bootloader security will be \
             disabled. When bootloader security is disabled, the phone allows unsecure actions, \
             like entering Mass Storage mode and flashing unsigned ROM images. Phones with \
             Bootloader Spec B can flash custom ROM's even when the bootloader security is \
             enabled."
                .to_owned(),
        );
        section.flag("QFuse", !security.qfuse, "Not blown", "Blown");
        section.flag(
            "Valid RDC certificate",
            security.rdc,
            "Present",
            "Not present",
        );
        section.flag(
            "Super dongle",
            security.authenticated,
            "Authenticated",
            "Not authenticated",
        );
        section.flag(
            "Effective bootloader security",
            !security.effective_bootloader_security,
            "Disabled",
            "Enabled",
        );
        page.sections.push(section);

        let mut section = Section::new("Secure Boot technology");
        section.intro.push(
            "\"Secure Boot\" is part of the \"chain of trust\" in the boot process. This \
             technology verifies the integrity of the primary Operating System binaries. If \
             either one of these flags is green, Secure Boot is disabled and primary Operating \
             System binaries can be replaced with custom or patched binaries. The Windows Phone \
             Operation System also has its own integrity verifications, which still remain \
             active. These flags only affect the security of the boot process before the \
             Operating System is loaded."
                .to_owned(),
        );
        section.flag("UEFI", !security.uefi_secure_boot, "Not blown", "Blown");
        section.flag(
            "Secure Boot platform",
            !security.platform_secure_boot,
            "Disabled",
            "Enabled",
        );
        section.flag(
            "Effective Secure Boot status",
            !(security.platform_secure_boot && security.uefi_secure_boot),
            "Disabled",
            "Enabled",
        );
        page.sections.push(section);

        let mut section = Section::new("Hardware debugging");
        section.intro.push(
            "Hardware debugging, also known as JTAG, is disabled on most retail phones. There \
             is technology available that allows JTAG on some platforms, even when it is \
             disabled on the phone."
                .to_owned(),
        );
        section.flag(
            "Native JTAG debugging",
            security.native_debug,
            "Enabled",
            "Disabled",
        );
        page.sections.push(section);
    }

    if let Some(flags) = flags {
        let mut section = Section::new("Fuse Security");
        section.intro.extend(
            [
                "Different fuses control different security feature's states. If one of those \
                 flags is green, the feature bound to the corresponding fuse will be enabled.",
                "Some fuses are detailed below:",
                "SECURE_BOOT (Platform Secure Boot)\n- Manages Secure Boot status for entire \
                 boot chain.\n- Phones with this fuse unblown can have their bootloader \
                 partitions replaced.\n- Spec A phones can have some of their partitions \
                 replaced when unlocked without this fuse unblown.",
                "FFU_VERIFY (Secure FFU)\n- If unblown, the phone allows non secure sync \
                 flashing.\n- If unblown, the phone also allows skipping security checks when \
                 flashing.",
                "PRODUCTION_DONE\n- Indicates if the phone passed the production phase of \
                 manufacturing.",
                "FAST_BOOT\n- If unblown, UEFI allows booting from the SD card first, if \
                 programmed to do so.",
            ]
            .map(str::to_owned),
        );
        for (fuse, name) in FUSES {
            section.flag(name, !fuse.is_set_in(flags), "Not blown", "Blown");
        }
        page.sections.push(section);
    }

    if let Some(info) = &info {
        page.platform_id = info.platform_id.clone();
        page.firmware = info.firmware.clone();
        let spec_b = info.flash_app_protocol_version_major >= 2;
        // What the mode screen of the original takes for "mass storage mode
        // is prohibited".
        page.bootloader_security = Some(if spec_b {
            info.uefi_secure_boot_enabled
        } else {
            match &security {
                Some(security) => security.effective_bootloader_security,
                None => info.is_bootloader_secure,
            }
        });
        page.looks_unlocked = spec_b && !info.uefi_secure_boot_enabled;
    }
}

fn phone_info<L: Transport>(app: &mut PhoneInfoApp<L>, probe: &mut Probe<'_>, page: &mut InfoPage) {
    let info = probe.ask(|| app.read_phone_info(true));
    let mut section = general(Mode::PhoneInfo);
    let mut identity = Section::new("Phone identity");
    if let Some(info) = info {
        // Old applications give the hardware version in their text, new ones
        // as a variable.
        let hardware = if info.phone_info_app_version_major < 2 {
            probe
                .ask(|| app.phone_info_text())
                .and_then(|text| hardware_version_in(&text))
        } else {
            probe.ask(|| app.read_phone_info_variable("HWID"))
        };
        let spec = bootloader_spec(info.phone_info_app_version_major);
        probe.note(format!("Bootloader: {spec}"));
        probe.note(format!(
            "ProductCode: {}",
            info.product_code.as_deref().unwrap_or("")
        ));
        probe.note(format!(
            "ProductType: {}",
            info.phone_type.as_deref().unwrap_or("")
        ));
        page.product_type = info.phone_type.clone();
        page.product_code = info.product_code.clone();
        section.optional("Product Type", info.phone_type);
        section.optional("Product Code", info.product_code);
        section.optional("Hardware version", hardware);
        section.row("Bootloader", spec);
        identity.optional("IMEI", info.imei);
    }
    section.notes.push(BACK_TO_WINDOWS.to_owned());
    page.sections.push(section);
    if !identity.rows.is_empty() {
        page.sections.push(identity);
    }
}

/// The value of `HWID` in the text of an old phone info application, which
/// has one `NAME: value` on a line.
fn hardware_version_in(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == "HWID").then(|| value.trim().to_owned())
    })
}

fn flashing_platform<L: Transport>(ufp: &mut Ufp<L>, probe: &mut Probe<'_>, page: &mut InfoPage) {
    let mut platform_name = probe.ask(|| ufp.read_string_param("DPI"));
    let public_id = public_id_of(probe.ask(|| ufp.read_param("PID")));
    probe.note(format!("Public ID: {}", spaced(&public_id)));
    page.public_id = known_id(&public_id);
    let root_key_hash = probe.ask(|| ufp.read_param("RRKH"));
    if let Some(hash) = &root_key_hash {
        probe.note(format!("Root Key Hash: {}", spaced(hash)));
    }
    let storage = probe
        .ask(|| ufp.read_param("EMS"))
        .and_then(|value| sectors_of(&value))
        .map(storage_size);
    let info = probe.ask(|| ufp.phone_info().cloned());
    let spec = info
        .as_ref()
        .map(|info| bootloader_spec(info.flash_app_protocol_version_major));
    if let Some(spec) = spec {
        probe.note(format!("Bootloader: {spec}"));
    }
    if platform_name.is_none() {
        platform_name = info.as_ref().and_then(|info| info.platform_id.clone());
    }
    probe.note(format!(
        "Platform Name: {}",
        platform_name.as_deref().unwrap_or("")
    ));

    let mut section = Section::new("General info");
    section.optional("Platform name", platform_name);
    section.row("Operating mode", mode_title(Mode::Ufp));
    match storage {
        Some(storage) => section.row("Storage", storage),
        None => {
            section.row("Storage", "Unknown");
            section.notes.push(SAMSUNG_NOTE.to_owned());
        }
    }
    if let Some(spec) = spec {
        section.row("Bootloader", spec);
    }
    section.notes.push(TAKES_AN_IMAGE.to_owned());
    section.notes.push(BACK_TO_WINDOWS.to_owned());
    page.sections.push(section);

    let mut section = Section::new("Phone identity");
    section.optional("Root Key Hash", root_key_hash.as_deref().map(spaced));
    section.row("Public Phone ID", spaced(&public_id));
    page.sections.push(section);

    if let Some(info) = info {
        page.platform_id = info.platform_id;
        page.looks_unlocked = !info.uefi_secure_boot_enabled;
    }
}

fn simple_io<L: Transport>(io: &mut SimpleIo<L>, probe: &mut Probe<'_>, page: &mut InfoPage) {
    page.platform_id = probe.ask(|| io.id_v2()).map(|id| id.friendly_name);
    let mut section = Section::new("General info");
    section.optional("Platform name", page.platform_id.clone());
    section.row("Operating mode", mode_title(Mode::SimpleIo));
    section.notes.push(TAKES_AN_IMAGE.to_owned());
    section.notes.push(BACK_TO_WINDOWS.to_owned());
    page.sections.push(section);
}

fn emergency(page: &mut InfoPage) {
    let mut section = general(page.mode);
    section.notes.push(
        "The phone is in the emergency mode of its Qualcomm chipset. In this mode it only \
         takes an emergency programmer; there is nothing to read from it."
            .to_owned(),
    );
    page.sections.push(section);
}

fn mass_storage(page: &mut InfoPage) {
    let mut section = general(Mode::MassStorage);
    section.intro.push(
        "You can now access the file-system of the phone from your PC. The phone shows up as a \
         disk."
            .to_owned(),
    );
    section.notes.extend(
        [
            "Warning 1: Be very careful with altering files. You can easily brick your phone, \
             when you make invalid changes to the file-system of the phone.",
            "Warning 2: If you try to access a partition and it cannot be accessed, then DO NOT \
             FORMAT IT! Also when you are asked to format it, DON'T DO THAT!",
            "Warning 3: While in Mass Storage Mode the phone-battery will not charge. When \
             battery is low, the phone will automatically reboot to Normal Mode.",
            "Warning 4: Never format or delete the boot-partitions! Take special care with the \
             DPP partition. Do not format or delete this partition, because there is no known \
             method to recover the phone after that (except with special equipment to access \
             eMMC directly).",
        ]
        .map(str::to_owned),
    );
    page.sections.push(section);

    let mut section = Section::new("How to reboot back to normal mode");
    section.intro.push(
        "To escape from Mass Storage mode you have to perform a soft-reset. Older Lumia models \
         require you to press and hold the volume-down-button and the power-button at the same \
         time for at least 10 seconds. New Lumia models only require to press and hold the \
         power-button for 10 seconds. This will trigger a power-cycle and the phone will \
         reboot. Once fully booted, the phone may show strange behavior, like complaining \
         about mail-accounts, showing old text-messages, inability to load https-websites, etc. \
         This is expected behavior, because the time-settings of the phone are incorrect. Just \
         wait a few seconds for the phone to get a data-connection and have the date/time \
         synced. After that the strange behavior will stop automatically and normal operation \
         is resumed."
            .to_owned(),
    );
    page.sections.push(section);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_that_runs_windows_and_does_not_answer_gets_advice() {
        use wpi_transport::testing::ScriptedTransport;

        let read_with = |phone: &mut Phone<ScriptedTransport>| {
            let mut lines = Vec::new();
            let page = read(phone, &mut |_, line| lines.push(line));
            (page, lines)
        };

        // No answer at all: the first question runs into its time limit.
        let silent = NokiaCareSuite::new(ScriptedTransport::default()).unwrap();
        let (page, lines) = read_with(&mut Phone::Normal(silent));
        assert!(page.silent);
        assert!(page.incomplete.is_some());
        assert_eq!(page.product_code, None);
        assert_eq!(lines.last(), Some(&silent_phone_advice()));
        assert!(says_no_answer_in_time(page.incomplete.as_deref().unwrap()));

        // A phone that drops off the bus is another matter.
        let mut gone = ScriptedTransport::default();
        gone.disconnect_after_writes(0);
        let gone = NokiaCareSuite::new(gone).unwrap();
        let (page, lines) = read_with(&mut Phone::Normal(gone));
        assert!(!page.silent);
        assert!(page.incomplete.is_some());
        assert!(!lines.contains(&silent_phone_advice()));

        // Label mode was not seen to behave like this.
        let label = NokiaCareSuite::new(ScriptedTransport::default()).unwrap();
        let (page, _) = read_with(&mut Phone::Label(label));
        assert!(!page.silent);
        assert!(page.incomplete.is_some());
    }

    #[test]
    fn storage_sizes_are_cut_off_after_one_decimal() {
        // 14.56 GB of sectors.
        assert_eq!(storage_size(30_535_680), "14.5 GB");
        assert_eq!(storage_size(61_071_360), "29.1 GB");
        assert_eq!(storage_size(0x40_0000), "2 GB");
    }

    #[test]
    fn a_short_public_id_becomes_twenty_zero_bytes() {
        assert_eq!(public_id_of(None), vec![0; 20]);
        assert_eq!(public_id_of(Some(vec![1, 2, 3, 4])), vec![0; 20]);
        assert_eq!(public_id_of(Some(vec![1, 2, 3, 4, 5, 6])), vec![5, 6]);
    }

    #[test]
    fn a_public_id_of_zero_bytes_is_not_known() {
        assert_eq!(known_id(&public_id_of(None)), None);
        assert_eq!(known_id(&[]), None);
        assert_eq!(known_id(&[0, 0, 7]), Some(vec![0, 0, 7]));
    }

    #[test]
    fn the_hardware_version_is_found_in_the_text_of_an_old_application() {
        let text =
            "Version: 1.1.1.3\nTYPE: RM-885\nBTR: 059R0M0\nLPSN: \nHWID: 1000\nCTR: 059S4B1\n";
        assert_eq!(hardware_version_in(text).as_deref(), Some("1000"));
        assert_eq!(hardware_version_in("TYPE: RM-885\n"), None);
    }
}
