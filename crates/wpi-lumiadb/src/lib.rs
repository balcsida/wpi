//! Firmware downloads from LumiaDB (<https://lumiadb.com>), which keeps the
//! Lumia firmware that Microsoft no longer hosts.
//!
//! Ported from `Models\Lumia\LumiaDB\*.cs`, `ViewModels\HttpDownloader.cs`
//! and the download parts of `ViewModels\DownloadsViewModel.cs` and
//! `ViewModels\LumiaUnlockBootViewModel.cs` of the WPinternals fork that
//! added LumiaDB. WPinternals is Copyright (c) 2018, Rene Lergner -
//! @Heathcliff74xda, MIT licensed; `HttpDownloader.cs` is Copyright (c)
//! Gustave Monce, ADeltaX and Contributors, MIT licensed.
//!
//! - [`catalog`]: the catalog, lookups, addresses and the `User-Agent`.
//! - [`search`]: what LumiaDB has for a phone, and what "download all" takes.
//! - [`http`]: the HTTP that the rest needs, behind a trait, and the real
//!   client with `ureq`.
//! - [`remote`]: a file on a server, read by position with range requests.
//! - [`partial`]: only the part of an FFU image that unlocking and mass
//!   storage mode need, as a partial FFU.
//! - [`download`]: complete downloads in segments that go on where they
//!   stopped.
//! - [`donor`]: an FFU image with a supported OS version, for the unlock.
//! - [`store`]: where downloads go and what happens to them afterwards.
//!
//! Everything but [`http::UreqClient`] takes an [`http::HttpClient`], so
//! that it can be tested against a fake or a server on the loopback.
//!
//! The old command line help of the original lists download commands by
//! operator code as well. They are not ported: the LumiaDB catalog has no
//! operator field.

pub mod catalog;
pub mod donor;
pub mod download;
mod error;
pub mod http;
pub mod partial;
pub mod remote;
pub mod search;
pub mod store;

pub use error::{Error, Result};

/// The file name at the end of an address, without the query, with the
/// percent escapes undone.
///
/// The original takes the name as it is written in the address for some
/// uses and the unescaped one for others; the names on LumiaDB have nothing
/// to escape, so both are the same there. The name comes from the catalog,
/// which is data from the internet: a name that would land outside the
/// download folder (`..`, a path separator, a drive) is refused.
pub fn file_name_from_url(url: &str) -> Result<String> {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    let name = percent_decode(last).ok_or_else(|| Error::UnsafeName(last.to_owned()))?;
    safe_folder_name(&name)?;
    Ok(name)
}

/// Checks that a name that comes from the catalog is one plain file or
/// folder name. Returns it.
pub fn safe_folder_name(name: &str) -> Result<&str> {
    let unsafe_name = name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':' | '\0') || c.is_control());
    if unsafe_name {
        Err(Error::UnsafeName(name.to_owned()))
    } else {
        Ok(name)
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_from_addresses() {
        assert_eq!(
            file_name_from_url("https://api.lumiadb.com/RM-1077/RM1077_x.ffu").unwrap(),
            "RM1077_x.ffu"
        );
        assert_eq!(
            file_name_from_url("https://h/a/b%20c.zip?x=1/2#f").unwrap(),
            "b c.zip"
        );
        for bad in [
            "https://h/a/",
            "https://h/a/..",
            "https://h/a/%2E%2E",
            "https://h/a/..%2Fx",
            "https://h/a/x%5Cy",
            "https://h/a/C%3Ax",
            "https://h/a/%zz",
            "https://h/a/%FF",
            "https://h/a/%0A",
        ] {
            assert!(
                matches!(file_name_from_url(bad), Err(Error::UnsafeName(_))),
                "{bad}"
            );
        }
        assert!(safe_folder_name("RM-1077").is_ok());
        assert!(safe_folder_name("a/b").is_err());
    }
}
