//! The answer to `NOKV`, as far as all three applications read it alike.

use wpi_bytes::{be, text};

use crate::error::Error;

/// Which UEFI application is talking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashAppType {
    /// The boot manager.
    BootManager,
    /// The flash application.
    FlashApp,
    /// The phone info application.
    PhoneInfoApp,
    /// A value this crate has no name for.
    Other(u8),
}

impl FlashAppType {
    /// The value as it stands in the answer of the phone.
    pub fn value(self) -> u8 {
        match self {
            Self::BootManager => 1,
            Self::FlashApp => 2,
            Self::PhoneInfoApp => 3,
            Self::Other(value) => value,
        }
    }
}

impl From<u8> for FlashAppType {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::BootManager,
            2 => Self::FlashApp,
            3 => Self::PhoneInfoApp,
            other => Self::Other(other),
        }
    }
}

/// How much of the information about the phone was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PhoneInfoState {
    /// Nothing yet.
    #[default]
    Empty,
    /// What the answer to `NOKV` holds.
    Basic,
    /// Also what takes further questions.
    Extended,
}

/// Who reads a line of the log. The file gets more than the console: the
/// IMEI and the reasons behind the security state stay out of the console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogAudience {
    /// The log file.
    File,
    /// The console.
    Console,
}

/// What every application tells about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CommonPhoneInfo {
    /// How much was read.
    pub state: PhoneInfoState,
    /// The application that answered. `None` when it did not say.
    pub app: Option<FlashAppType>,
    /// Major version of the application.
    pub version_major: u8,
    /// Minor version of the application.
    pub version_minor: u8,
    /// Major version of its protocol.
    pub protocol_version_major: u8,
    /// Minor version of its protocol.
    pub protocol_version_minor: u8,
}

impl CommonPhoneInfo {
    /// The lines that the original writes to its log for this information.
    pub fn log_lines(&self) -> Vec<String> {
        vec![
            format!("App: {}.{}", self.version_major, self.version_minor),
            format!(
                "Protocol: {}.{}",
                self.protocol_version_major, self.protocol_version_minor
            ),
        ]
    }
}

/// The four version bytes of the answer to `NOKV`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Versions {
    pub(crate) protocol_major: u8,
    pub(crate) protocol_minor: u8,
    pub(crate) major: u8,
    pub(crate) minor: u8,
}

/// One block of the list at the end of the answer to `NOKV`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Subblock {
    /// What the block holds.
    pub(crate) id: u8,
    /// Length of the payload, as the block states it.
    pub(crate) length: usize,
    /// Where the payload starts in the answer.
    pub(crate) payload: usize,
}

/// An answer to `NOKV`.
///
/// Like the original, the fields of a block are read at fixed places after
/// the start of its payload and are checked against the end of the answer,
/// not against the length that the block states.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InfoAnswer<'a> {
    bytes: &'a [u8],
}

impl<'a> InfoAnswer<'a> {
    /// `None` when the phone does not know `NOKV`.
    pub(crate) fn new(bytes: &'a [u8]) -> Result<Option<Self>, Error> {
        if bytes.len() < 4 {
            return Err(Error::BadAnswer);
        }
        if bytes.starts_with(b"NOKU") {
            return Ok(None);
        }
        Ok(Some(Self { bytes }))
    }

    pub(crate) fn app(&self) -> Result<FlashAppType, Error> {
        Ok(FlashAppType::from(self.byte(5)?))
    }

    pub(crate) fn versions(&self) -> Result<Versions, Error> {
        Ok(Versions {
            protocol_major: self.byte(6)?,
            protocol_minor: self.byte(7)?,
            major: self.byte(8)?,
            minor: self.byte(9)?,
        })
    }

    /// The blocks, in order. A block that starts outside the answer is an error.
    pub(crate) fn subblocks(&self) -> Result<Vec<Subblock>, Error> {
        let count = self.byte(10)?;
        let mut blocks = Vec::with_capacity(usize::from(count));
        let mut offset = 11usize;
        for _ in 0..count {
            let id = self.byte(offset)?;
            let length = usize::from(self.u16(offset + 1)?);
            blocks.push(Subblock {
                id,
                length,
                payload: offset + 3,
            });
            offset += length + 3;
        }
        Ok(blocks)
    }

    pub(crate) fn byte(&self, offset: usize) -> Result<u8, Error> {
        self.bytes.get(offset).copied().ok_or(Error::BadAnswer)
    }

    pub(crate) fn u16(&self, offset: usize) -> Result<u16, Error> {
        Ok(be::read_u16(self.bytes, offset)?)
    }

    pub(crate) fn u32(&self, offset: usize) -> Result<u32, Error> {
        Ok(be::read_u32(self.bytes, offset)?)
    }

    pub(crate) fn ascii(&self, offset: usize, length: usize) -> Result<String, Error> {
        Ok(text::read_ascii(self.bytes, offset, length)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_types_keep_their_values() {
        for value in 0..=255u8 {
            assert_eq!(FlashAppType::from(value).value(), value);
        }
        assert_eq!(FlashAppType::from(2), FlashAppType::FlashApp);
        assert_eq!(FlashAppType::from(9), FlashAppType::Other(9));
    }

    #[test]
    fn blocks_are_walked_by_their_stated_length() {
        let answer = b"NOKV\0\x02\x01\x0F\x02\x05\x02\x01\x00\x04\x00\x10\x00\x00\x1F\x00\x01\x01";
        let info = InfoAnswer::new(answer).unwrap().unwrap();
        assert_eq!(info.app().unwrap(), FlashAppType::FlashApp);
        let versions = info.versions().unwrap();
        assert_eq!(
            (
                versions.protocol_major,
                versions.protocol_minor,
                versions.major,
                versions.minor
            ),
            (1, 15, 2, 5)
        );
        let blocks = info.subblocks().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            (blocks[0].id, blocks[0].length, blocks[0].payload),
            (1, 4, 14)
        );
        assert_eq!(info.u32(blocks[0].payload).unwrap(), 0x0010_0000);
        assert_eq!(
            (blocks[1].id, blocks[1].length, blocks[1].payload),
            (0x1F, 1, 21)
        );
        assert_eq!(info.byte(blocks[1].payload).unwrap(), 1);
    }

    #[test]
    fn short_and_unknown_answers() {
        assert!(matches!(InfoAnswer::new(b"NOK"), Err(Error::BadAnswer)));
        assert!(InfoAnswer::new(b"NOKU").unwrap().is_none());

        // The count promises a block that is not there.
        let info = InfoAnswer::new(b"NOKV\0\x02\x01\x0F\x02\x05\x01")
            .unwrap()
            .unwrap();
        assert!(matches!(info.subblocks(), Err(Error::BadAnswer)));

        // A block may claim to be longer than the answer as long as nothing follows it.
        let info = InfoAnswer::new(b"NOKV\0\x02\x01\x0F\x02\x05\x01\x77\xFF\xFF")
            .unwrap()
            .unwrap();
        assert_eq!(info.subblocks().unwrap().len(), 1);
        assert!(matches!(info.byte(14), Err(Error::BadAnswer)));
    }

    #[test]
    fn common_information_is_logged_in_two_lines() {
        let info = CommonPhoneInfo {
            version_major: 2,
            version_minor: 5,
            protocol_version_major: 1,
            protocol_version_minor: 15,
            ..CommonPhoneInfo::default()
        };
        assert_eq!(info.log_lines(), ["App: 2.5", "Protocol: 1.15"]);
    }
}
