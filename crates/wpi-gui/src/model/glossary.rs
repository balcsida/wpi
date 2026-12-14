//! The words a novice meets in this program, explained in plain words.
//!
//! A page shows a small "?" with the explanation where a term first appears
//! on it, and the Help page lists them all.

/// A term of the glossary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Term {
    /// The boot loader.
    BootLoader,
    /// An FFU image.
    Ffu,
    /// A donor FFU.
    DonorFfu,
    /// Flash mode.
    FlashMode,
    /// Mass storage mode.
    MassStorageMode,
    /// The EFIESP partition.
    Efiesp,
    /// Emergency files.
    EmergencyFiles,
    /// Root access.
    RootAccess,
}

impl Term {
    /// Every term, in the order of the glossary.
    pub const ALL: [Term; 8] = [
        Term::BootLoader,
        Term::Ffu,
        Term::DonorFfu,
        Term::FlashMode,
        Term::MassStorageMode,
        Term::Efiesp,
        Term::EmergencyFiles,
        Term::RootAccess,
    ];

    /// The term as the pages write it.
    pub fn name(self) -> &'static str {
        match self {
            Term::BootLoader => "Boot loader",
            Term::Ffu => "FFU",
            Term::DonorFfu => "Donor FFU",
            Term::FlashMode => "Flash mode",
            Term::MassStorageMode => "Mass storage mode",
            Term::Efiesp => "EFIESP",
            Term::EmergencyFiles => "Emergency files",
            Term::RootAccess => "Root access",
        }
    }

    /// What it is, in two or three plain sentences.
    pub fn explanation(self) -> &'static str {
        match self {
            Term::BootLoader => {
                "The first program that runs when the phone starts. It checks that Windows is \
                 signed by Microsoft before it starts it. Unlocking the boot loader turns that \
                 check off, so that changed or other systems can start."
            }
            Term::Ffu => {
                "A Full Flash Update file: the complete stock firmware of a phone model, as the \
                 factory writes it. It is needed to unlock the boot loader and to bring a phone \
                 back to how it came from the factory. LumiaDB keeps the FFU files of most \
                 Lumia phones."
            }
            Term::DonorFfu => {
                "An FFU file of another phone, often another model, with Windows 10 Mobile. The \
                 unlock only works with boot files of Windows 10 Mobile, so it takes them from \
                 the donor when the phone has an older Windows. Nothing else of the donor is \
                 used."
            }
            Term::FlashMode => {
                "A mode in which the phone does not start Windows but waits for a computer to \
                 write firmware to it. This program switches the phone to flash mode by itself when it needs it."
            }
            Term::MassStorageMode => {
                "A mode in which the phone shows up on the computer as a disk, so that its files \
                 can be read and changed. It only works after the boot loader was unlocked. \
                 Opening the disk needs extra rights on the computer."
            }
            Term::Efiesp => {
                "A small part of the phone's storage that holds the files the phone starts \
                 with. The unlock changes files there."
            }
            Term::EmergencyFiles => {
                "Small programs for the emergency mode of the phone's chip (also called \
                 programmer or loader). Some phones need them for the unlock; with others they \
                 make it faster. They come with the firmware on LumiaDB."
            }
            Term::RootAccess => {
                "Full rights over the files of Windows on the phone, which Windows normally \
                 keeps to itself. It needs an unlocked boot loader. Apps and tools that change \
                 the system need it."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_term_is_explained_in_plain_text() {
        for term in Term::ALL {
            let text = term.explanation();
            assert!(text.ends_with('.'), "{term:?}");
            assert!(!text.contains('!'), "{term:?}");
            assert!(!text.contains('\u{2014}'), "{term:?}");
            assert!(!term.name().is_empty());
        }
    }
}
