//! The phone info application.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};

use wpi_bytes::{be, text};
use wpi_transport::Transport;

use crate::error::Error;
use crate::info::{FlashAppType, InfoAnswer, LogAudience, PhoneInfoState};
use crate::mode::{ModeChange, PhoneMode};
use crate::uefi::{NokiaUefi, request, short_answer};

/// What the phone info application tells about itself and the phone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhoneInfoAppPhoneInfo {
    /// How much was read.
    pub state: PhoneInfoState,
    /// The type of the phone, for example `RM-885`. Extended information.
    pub phone_type: Option<String>,
    /// The product code. Extended information.
    pub product_code: Option<String>,
    /// The IMEI. Extended information.
    pub imei: Option<String>,
    /// The application that answered. `None` when it did not say.
    pub app: Option<FlashAppType>,
    /// Major version of the phone info application.
    pub phone_info_app_version_major: u8,
    /// Minor version of the phone info application.
    pub phone_info_app_version_minor: u8,
    /// Major version of its protocol.
    pub phone_info_app_protocol_version_major: u8,
    /// Minor version of its protocol.
    pub phone_info_app_protocol_version_minor: u8,
}

impl PhoneInfoAppPhoneInfo {
    /// Takes over what an answer to `NOKV` says.
    fn apply(&mut self, answer: &InfoAnswer<'_>) -> Result<(), Error> {
        let app = answer.app()?;
        self.app = Some(app);
        if app == FlashAppType::PhoneInfoApp {
            let versions = answer.versions()?;
            self.phone_info_app_protocol_version_major = versions.protocol_major;
            self.phone_info_app_protocol_version_minor = versions.protocol_minor;
            self.phone_info_app_version_major = versions.major;
            self.phone_info_app_version_minor = versions.minor;
        }
        // None of the blocks is used, but a list that is cut off is an error.
        answer.subblocks()?;
        Ok(())
    }

    /// The lines that the original writes to its log for this information.
    /// The IMEI only goes to the file.
    pub fn log_lines(&self, audience: LogAudience) -> Vec<String> {
        let mut lines = Vec::new();
        if self.state == PhoneInfoState::Extended {
            if let Some(phone_type) = &self.phone_type {
                lines.push(format!("Phone type: {phone_type}"));
            }
            if let Some(product_code) = &self.product_code {
                lines.push(format!("Product code: {product_code}"));
            }
            if let (LogAudience::File, Some(imei)) = (audience, &self.imei) {
                lines.push(format!("IMEI: {imei}"));
            }
        }
        if self.app == Some(FlashAppType::PhoneInfoApp) {
            lines.push(format!(
                "Phone info app: {}.{}",
                self.phone_info_app_version_major, self.phone_info_app_version_minor
            ));
            lines.push(format!(
                "Phone info protocol: {}.{}",
                self.phone_info_app_protocol_version_major,
                self.phone_info_app_protocol_version_minor
            ));
        }
        lines
    }
}

/// What .NET takes for white space at the ends of a text, which is what the
/// original trims: the Unicode white space and four more control characters.
fn is_dotnet_whitespace(character: char) -> bool {
    character.is_whitespace() || ('\u{1C}'..='\u{1F}').contains(&character)
}

/// Takes type, product code and IMEI out of the text of an old phone info
/// application, which has a line like `TYPE: RM-885` for each value.
///
/// This follows the original to the letter. Of a line only what stands
/// between the first and the second colon is the value. A name that comes
/// twice makes the whole text useless. And the three values are looked up
/// in this order, with the first one that is missing ending the search.
fn parse_phone_info_text(text: &str, info: &mut PhoneInfoAppPhoneInfo) {
    let mut variables = HashMap::new();
    for line in text.split('\n') {
        let mut fields = line.split(':');
        let (Some(name), Some(value)) = (fields.next(), fields.next()) else {
            continue;
        };
        let name = name.trim_matches(is_dotnet_whitespace);
        let value = value.trim_matches(is_dotnet_whitespace);
        if variables.insert(name, value).is_some() {
            return;
        }
    }

    let Some(phone_type) = variables.get("TYPE") else {
        return;
    };
    info.phone_type = Some((*phone_type).to_owned());
    let Some(product_code) = variables.get("CTR") else {
        return;
    };
    info.product_code = Some((*product_code).to_owned());
    let Some(imei) = variables.get("IMEI") else {
        return;
    };
    info.imei = Some((*imei).to_owned());
}

/// A connection to the phone info application.
///
/// The commands that all applications know are reached through this type as
/// well, see [`NokiaUefi`].
#[derive(Debug)]
pub struct PhoneInfoApp<T> {
    uefi: NokiaUefi<T>,
    info: PhoneInfoAppPhoneInfo,
}

impl<T> Deref for PhoneInfoApp<T> {
    type Target = NokiaUefi<T>;

    fn deref(&self) -> &Self::Target {
        &self.uefi
    }
}

impl<T> DerefMut for PhoneInfoApp<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.uefi
    }
}

impl<T: Transport> PhoneInfoApp<T> {
    /// Takes over a connection and sets the default time limits.
    pub fn new(transport: T) -> Result<Self, Error> {
        Ok(Self {
            uefi: NokiaUefi::new(transport)?,
            info: PhoneInfoAppPhoneInfo::default(),
        })
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.uefi.into_inner()
    }

    /// What was read about the phone so far, without asking it.
    pub fn info(&self) -> &PhoneInfoAppPhoneInfo {
        &self.info
    }

    /// Lets the phone go on to start Windows (`NOKA`). There is no answer.
    pub fn continue_boot(&mut self) -> Result<ModeChange, Error> {
        self.uefi.send(b"NOKA")?;
        Ok(ModeChange::Reconnect(PhoneMode::Normal))
    }

    /// Reads the text that old phone info applications give about the phone
    /// (`NOKH`): lines like `TYPE: RM-885`, among them the IMEI.
    ///
    /// An application that is known to be of version 2 or later does not
    /// have this command and is not asked; it has
    /// [`read_phone_info_variable`](Self::read_phone_info_variable). Some
    /// phones, like the Lumia 640, do not have the command either.
    pub fn phone_info_text(&mut self) -> Result<String, Error> {
        if self.info.phone_info_app_version_major >= 2 {
            return Err(Error::Unsupported(
                "the phone info text of old phone info applications",
            ));
        }
        let answer = self.uefi.execute(b"NOKH")?;
        if answer.len() < 4 || answer.starts_with(b"NOKU") {
            return Err(short_answer(&answer));
        }
        let length = usize::from(be::read_u16(&answer, 4)?);
        Ok(text::read_ascii(&answer, 8, length)?)
    }

    /// Reads what the phone info application tells about itself (`NOKV`),
    /// and with `extended` also the type, the product code and the IMEI of
    /// the phone.
    ///
    /// An application with protocol version 2 or later is asked for the
    /// three as variables (`TYPE`, `CTR` and `IMEI`); an older one for its
    /// text, see [`phone_info_text`](Self::phone_info_text). The phone is
    /// asked once for each kind of information; later calls give what was
    /// read. Like in the original, values that the phone does not give stay
    /// `None`; ask for them one by one to learn why.
    pub fn read_phone_info(&mut self, extended: bool) -> Result<PhoneInfoAppPhoneInfo, Error> {
        if self.info.state == PhoneInfoState::Empty {
            let answer = self.uefi.execute(b"NOKV")?;
            if let Some(answer) = InfoAnswer::new(&answer)? {
                // Nothing is kept of an answer that cannot be read to its end.
                let mut info = self.info.clone();
                info.apply(&answer)?;
                self.info = info;
            }
            self.info.state = PhoneInfoState::Basic;
        }

        if extended && self.info.state == PhoneInfoState::Basic {
            if self.info.phone_info_app_protocol_version_major >= 2 {
                self.info.phone_type = self.read_phone_info_variable("TYPE").ok();
                self.info.product_code = self.read_phone_info_variable("CTR").ok();
                self.info.imei = self.read_phone_info_variable("IMEI").ok();
            } else if let Ok(text) = self.phone_info_text() {
                parse_phone_info_text(&text, &mut self.info);
            }
            self.info.state = PhoneInfoState::Extended;
        }
        Ok(self.info.clone())
    }

    /// Reads a variable of the phone (`NOKXPH`), for example `TYPE`, `BTR`,
    /// `CTR` or `IMEI`. A name has at most 9 characters. Phone info
    /// applications before protocol version 2 do not have this command.
    pub fn read_phone_info_variable(&mut self, name: &str) -> Result<String, Error> {
        let name = text::ascii_bytes(name);
        if name.len() > 9 {
            return Err(Error::InvalidArgument(
                "the name of a variable has at most 9 characters",
            ));
        }
        let mut request = request(b"NOKXPH", 16);
        request[6..6 + name.len()].copy_from_slice(&name);

        let answer = self.uefi.execute(&request)?;
        if answer.len() < 8 {
            return Err(short_answer(&answer));
        }
        let length = usize::from(be::read_u16(&answer, 6)?);
        let value = text::read_ascii(&answer, 8, length)?;
        Ok(value.trim_matches([' ', '\0']).to_owned())
    }

    /// Reads the product code of the phone (variable `CTR`).
    pub fn read_product_code(&mut self) -> Result<String, Error> {
        self.read_phone_info_variable("CTR")
    }
}

#[cfg(test)]
mod tests {
    use wpi_transport::testing::ScriptedTransport;

    use super::*;

    fn phone_info_app(answers: &[&[u8]]) -> PhoneInfoApp<ScriptedTransport> {
        PhoneInfoApp::new(ScriptedTransport::new(
            answers.iter().map(|answer| answer.to_vec()),
        ))
        .unwrap()
    }

    fn text_answer(text: &str) -> Vec<u8> {
        let mut answer = b"NOKH".to_vec();
        answer.extend((text.len() as u16).to_be_bytes());
        answer.extend([0, 0]);
        answer.extend(text.as_bytes());
        answer
    }

    fn variable_answer(value: &str) -> Vec<u8> {
        let mut answer = b"NOKXPH".to_vec();
        answer.extend((value.len() as u16).to_be_bytes());
        answer.extend(value.as_bytes());
        answer
    }

    const INFO_V1: &[u8] = b"NOKV\0\x03\x01\x00\x01\x01\x00";
    const INFO_V2: &[u8] = b"NOKV\0\x03\x02\x00\x02\x05\x01\x20\x00\x02\xCA\xFE";
    const TEXT: &str = "Version: 1.1.1.3\nTYPE: RM-885\nBTR: 059R0M0\nLPSN: \nHWID: 1000\nCTR: 059S4B1\nMC: 0205354\nIMEI: 351234567890123\n";

    #[test]
    fn an_old_application_gives_its_values_as_text() {
        let mut app = phone_info_app(&[INFO_V1, &text_answer(TEXT)]);
        let info = app.read_phone_info(true).unwrap();
        assert_eq!(
            info,
            PhoneInfoAppPhoneInfo {
                state: PhoneInfoState::Extended,
                phone_type: Some("RM-885".to_owned()),
                product_code: Some("059S4B1".to_owned()),
                imei: Some("351234567890123".to_owned()),
                app: Some(FlashAppType::PhoneInfoApp),
                phone_info_app_version_major: 1,
                phone_info_app_version_minor: 1,
                phone_info_app_protocol_version_major: 1,
                phone_info_app_protocol_version_minor: 0,
            }
        );
        // Nothing is asked twice.
        assert_eq!(app.read_phone_info(true).unwrap(), info);
        assert_eq!(app.info(), &info);
        assert_eq!(app.into_inner().written(), [b"NOKV", b"NOKH"]);

        assert_eq!(
            info.log_lines(LogAudience::File),
            [
                "Phone type: RM-885",
                "Product code: 059S4B1",
                "IMEI: 351234567890123",
                "Phone info app: 1.1",
                "Phone info protocol: 1.0",
            ]
        );
        assert_eq!(
            info.log_lines(LogAudience::Console),
            [
                "Phone type: RM-885",
                "Product code: 059S4B1",
                "Phone info app: 1.1",
                "Phone info protocol: 1.0",
            ]
        );
    }

    #[test]
    fn a_new_application_gives_its_values_as_variables() {
        let mut app = phone_info_app(&[
            INFO_V2,
            &variable_answer("RM-1085\0\0 "),
            b"NOKU",
            &variable_answer("  355555555555555"),
        ]);
        let info = app.read_phone_info(true).unwrap();
        assert_eq!(info.phone_type.as_deref(), Some("RM-1085"));
        assert_eq!(info.product_code, None);
        assert_eq!(info.imei.as_deref(), Some("355555555555555"));
        assert_eq!(info.state, PhoneInfoState::Extended);
        assert_eq!(
            app.into_inner().written(),
            [
                &b"NOKV"[..],
                b"NOKXPHTYPE\0\0\0\0\0\0",
                b"NOKXPHCTR\0\0\0\0\0\0\0",
                b"NOKXPHIMEI\0\0\0\0\0\0"
            ]
        );
    }

    #[test]
    fn basic_information_asks_one_question() {
        let mut app = phone_info_app(&[INFO_V2]);
        let info = app.read_phone_info(false).unwrap();
        assert_eq!(info.state, PhoneInfoState::Basic);
        assert_eq!(info.phone_info_app_version_minor, 5);
        assert_eq!(
            info.log_lines(LogAudience::File),
            ["Phone info app: 2.5", "Phone info protocol: 2.0"]
        );
        assert_eq!(app.into_inner().written(), [b"NOKV"]);
    }

    #[test]
    fn phones_that_tell_little() {
        // No text: the values stay empty, and that is remembered.
        let mut app = phone_info_app(&[INFO_V1, b"NOKU"]);
        let info = app.read_phone_info(true).unwrap();
        assert_eq!(info.state, PhoneInfoState::Extended);
        assert_eq!((info.phone_type, info.imei), (None, None));
        assert_eq!(app.into_inner().written().len(), 2);

        // Another application answers: no versions, the text is still asked for.
        let mut app = phone_info_app(&[b"NOKV\0\x01\x02\x00\x02\x00\x00", &text_answer(TEXT)]);
        let info = app.read_phone_info(true).unwrap();
        assert_eq!(info.app, Some(FlashAppType::BootManager));
        assert_eq!(info.phone_info_app_version_major, 0);
        assert_eq!(info.imei.as_deref(), Some("351234567890123"));
        assert_eq!(
            info.log_lines(LogAudience::Console),
            ["Phone type: RM-885", "Product code: 059S4B1"]
        );

        let mut app = phone_info_app(&[]);
        assert!(matches!(
            app.read_phone_info(true),
            Err(Error::BadConnection(_))
        ));
        assert_eq!(app.into_inner().written().len(), 1);

        let mut app = phone_info_app(&[b"NOKV\0\x03\x02\x00\x02\x05\x01\x20"]);
        assert!(matches!(app.read_phone_info(true), Err(Error::BadAnswer)));
        assert_eq!(app.info(), &PhoneInfoAppPhoneInfo::default());
    }

    #[test]
    fn the_text_is_read_like_the_original_reads_it() {
        let parse = |text: &str| {
            let mut info = PhoneInfoAppPhoneInfo::default();
            parse_phone_info_text(text, &mut info);
            (info.phone_type, info.product_code, info.imei)
        };
        let some = |text: &str| Some(text.to_owned());

        // Carriage returns and blanks go, a second colon ends the value.
        assert_eq!(
            parse("TYPE:  RM-885 \r\nCTR: 059S4B1:X\r\nno colon here\r\n IMEI :1:2\r\n"),
            (some("RM-885"), some("059S4B1"), some("1"))
        );
        // The values are looked up in order, and the first gap ends it.
        assert_eq!(parse("TYPE: A\nIMEI: C\n"), (some("A"), None, None));
        assert_eq!(parse("CTR: B\nIMEI: C\n"), (None, None, None));
        // A name that comes twice spoils everything.
        assert_eq!(
            parse("TYPE: A\nCTR: B\nIMEI: C\nTYPE: D\n"),
            (None, None, None)
        );
        assert_eq!(parse(""), (None, None, None));
        // The zero at the end of the text is not white space.
        assert_eq!(
            parse("TYPE: A\nCTR: B\nIMEI: C\0"),
            (some("A"), some("B"), some("C\0"))
        );
        assert_eq!(parse("TYPE:\x1FA\x1C\nCTR:\nIMEI:\n").0, some("A"));
    }

    #[test]
    fn the_text_of_the_phone() {
        let mut app = phone_info_app(&[
            &text_answer("TYPE: RM-885\n")[..],
            b"NOKU",
            b"NOK",
            b"NOKH\x00\x10\0\0short",
            b"NOKH\x00",
        ]);
        assert_eq!(app.phone_info_text().unwrap(), "TYPE: RM-885\n");
        assert!(matches!(app.phone_info_text(), Err(Error::NotSupported)));
        assert!(matches!(app.phone_info_text(), Err(Error::BadAnswer)));
        assert!(matches!(app.phone_info_text(), Err(Error::BadAnswer)));
        assert!(matches!(app.phone_info_text(), Err(Error::BadAnswer)));
        assert!(matches!(
            app.phone_info_text(),
            Err(Error::BadConnection(_))
        ));

        // A new application is not asked.
        let mut app = phone_info_app(&[INFO_V2]);
        app.read_phone_info(false).unwrap();
        assert!(matches!(app.phone_info_text(), Err(Error::Unsupported(_))));
        assert_eq!(app.into_inner().written().len(), 1);
    }

    #[test]
    fn a_variable_of_the_phone() {
        let mut app = phone_info_app(&[
            &variable_answer("059S4B1 ")[..],
            b"NOKXPH\x00\x09short",
            b"NOKXPH\x00",
            b"NOKU",
        ]);
        assert_eq!(app.read_product_code().unwrap(), "059S4B1");
        assert!(matches!(
            app.read_phone_info_variable("BTR"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.read_phone_info_variable("BTR"),
            Err(Error::BadAnswer)
        ));
        assert!(matches!(
            app.read_phone_info_variable("BTR"),
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            app.read_phone_info_variable("BTR"),
            Err(Error::BadConnection(_))
        ));
        assert!(matches!(
            app.read_phone_info_variable("TENLETTERS"),
            Err(Error::InvalidArgument(_))
        ));
        let sent = app.into_inner();
        let written = sent.written();
        assert_eq!(written.len(), 5);
        assert_eq!(written[0], b"NOKXPHCTR\0\0\0\0\0\0\0");

        let mut app = phone_info_app(&[&variable_answer("x")]);
        app.read_phone_info_variable("NINECHARS").unwrap();
        assert_eq!(app.into_inner().written(), [b"NOKXPHNINECHARS\0"]);
    }

    #[test]
    fn the_phone_goes_on_to_windows() {
        let mut app = phone_info_app(&[]);
        assert_eq!(
            app.continue_boot().unwrap(),
            ModeChange::Reconnect(PhoneMode::Normal)
        );
        let phone = app.into_inner();
        assert_eq!(phone.written(), [b"NOKA"]);
        assert_eq!(phone.events().len(), 2);
    }
}
