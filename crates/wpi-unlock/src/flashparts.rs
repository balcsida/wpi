//! `LumiaFlashParts` and `LumiaV1FlashParts`: the entry the unlock and
//! relock of the original use to write partitions. Flash applications of
//! protocol 1 take plain sector writes; the rest get the custom flash.

use std::io::{Cursor, Read};

use wpi_core::{Bus, Phone, Session};
use wpi_customflash::payload::FlashPart;
use wpi_ffu::partition_image::PartitionImageReader;

use crate::error::{Error, Result};
use crate::flash::{CustomFlash, Flasher};
use crate::host::{Activity, Event};
use crate::tracker::Tracker;

/// How much `LumiaV1FlashParts` sends in one message.
const V1_BUFFER_SIZE: usize = 0x20_0000;
const SECTOR_SIZE: u64 = 0x200;

impl Flasher<'_> {
    /// `LumiaFlashParts`: writes `job.parts` with plain sector writes on a
    /// flash application of protocol 1, and with the custom flash
    /// ([`Flasher::custom_flash`]) on later ones. All other fields of `job`
    /// only matter for the custom flash.
    ///
    /// The parts may be partition images in the compressed format of the
    /// original (`CompressedPartition` header); the sector writes unpack
    /// them, the custom flash writes them as they are, as the original does.
    pub fn flash_parts<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        job: &CustomFlash<'_>,
    ) -> Result<Option<Phone<B::Link>>> {
        let mut tracker = Tracker::new(session, Some(phone));
        self.flash_parts_on(&mut tracker, job)?;
        Ok(tracker.into_phone())
    }

    /// [`Flasher::flash_parts`] on the phone of a tracker.
    pub(crate) fn flash_parts_on<B: Bus>(
        &mut self,
        tracker: &mut Tracker<'_, B>,
        job: &CustomFlash<'_>,
    ) -> Result<()> {
        let info = tracker.flash()?.read_phone_info(true)?;
        if info.flash_app_protocol_version_major < 2 {
            self.v1_flash_parts(tracker, job.parts)
        } else {
            self.dispatch(tracker, job)
        }
    }

    /// `LumiaV1FlashParts`.
    fn v1_flash_parts<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        parts: Option<&[FlashPart<'_>]>,
    ) -> Result<()> {
        self.status(Activity::Initializing, Some("Initializing flash..."), None);
        let parts = parts.unwrap_or_default();
        // The original counts the length of the parts as they are given, so
        // a compressed part makes the progress run beyond 100.
        let total_sectors =
            parts.iter().map(|part| part.data.len() as u64).sum::<u64>() / SECTOR_SIZE;
        let mut written_sectors = 0u64;
        let mut progress = 0i32;
        let mut buffer = vec![0u8; V1_BUFFER_SIZE];
        for part in parts {
            let mut reader = PartitionImageReader::new(Cursor::new(part.data))?;
            let mut offset = 0u64;
            loop {
                let read = fill(&mut reader, &mut buffer)?;
                if read > 0 {
                    let data = buffer.get(..read).unwrap_or_default();
                    // 32 bits in the original.
                    let sector =
                        u64::from(part.start_sector).wrapping_add(offset / SECTOR_SIZE) as u32;
                    // The original sends the progress before this write, as a byte.
                    t.flash()?.flash_sectors(sector, data, progress as u8)?;
                }
                self.status(Activity::Flashing, part.progress_text, None);
                self.event(Event::Progress {
                    done: u64::try_from(progress.max(0)).unwrap_or(0),
                    total: 100,
                });
                // The original counts the whole buffer, also when the last
                // read was shorter.
                written_sectors += V1_BUFFER_SIZE as u64 / SECTOR_SIZE;
                progress = percentage(written_sectors, total_sectors);
                offset += V1_BUFFER_SIZE as u64;
                if read != V1_BUFFER_SIZE {
                    break;
                }
            }
        }
        self.status(Activity::Flashing, None, None);
        self.event(Event::Progress {
            done: 100,
            total: 100,
        });
        Ok(())
    }
}

/// `(int)((double)written / total * 100)`. A division by zero gives what
/// .NET on x64 gives for the cast of an infinity or NaN.
fn percentage(written: u64, total: u64) -> i32 {
    let value = written as f64 / total as f64 * 100.0;
    if value.is_finite() {
        value as i32
    } else {
        i32::MIN
    }
}

/// Reads until `buffer` is full or the data ends. The original takes one
/// `Read`, which for a compressed part can come back short in the middle of
/// the data and end the part there; this reads on.
fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let Some(rest) = buffer.get_mut(filled..) else {
            break;
        };
        match reader.read(rest) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(source) => {
                return Err(Error::Io {
                    path: "<partition image>".into(),
                    source,
                });
            }
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_cast_like_dotnet() {
        assert_eq!(percentage(0x1000, 0x2000), 50);
        assert_eq!(percentage(0x3000, 0x2000), 150);
        assert_eq!(percentage(0x1000, 0), i32::MIN);
    }
}
