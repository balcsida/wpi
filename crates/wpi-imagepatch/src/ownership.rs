//! Patching files that belong to TrustedInstaller on a volume that Windows
//! has mounted.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use wpi_patch::{DirTarget, FileDigest, PatchTarget};

use crate::Error;

/// A folder of a mounted volume whose files may be owned by someone else,
/// as the system files of a phone belong to TrustedInstaller.
///
/// Around the writes to each file it does what `FilePatcher` of the original
/// does with the security API of Windows, but with the tools of Windows in
/// child processes, because this workspace has no `unsafe`:
///
/// * before the writes, the owner is read (`Get-Acl` of Windows
///   PowerShell), the access list is saved (`icacls /save`), the current
///   user takes ownership (`takeown /f`) and gets full control
///   (`icacls /grant`);
/// * after the writes, also when one failed, the owner is set back
///   (`icacls /setowner`) and then the access list (`icacls /restore`).
///
/// When a step before the writes fails, what was done is undone and the
/// file is not written. A file that is still taken when this value is
/// dropped is given back then.
///
/// Taking ownership of a file of someone else and giving it back to
/// TrustedInstaller needs the privileges of an elevated administrator.
/// Files of the current user work without them.
#[derive(Debug)]
pub struct OwnershipTarget {
    inner: DirTarget,
    user_sid: Option<String>,
    taken: Vec<Taken>,
}

/// A file whose rights were changed and have to be given back.
#[derive(Debug)]
struct Taken {
    /// The path of the definition, as the engine names it.
    path: String,
    file: PathBuf,
    owner_sid: String,
    /// The output of `icacls /save`.
    saved_acl: PathBuf,
}

impl OwnershipTarget {
    /// Wraps a folder target.
    pub fn new(inner: DirTarget) -> Self {
        OwnershipTarget {
            inner,
            user_sid: None,
            taken: Vec::new(),
        }
    }

    /// The folder target.
    pub fn inner(&self) -> &DirTarget {
        &self.inner
    }

    fn take(&mut self, path: &str) -> crate::Result<Taken> {
        let file = self
            .inner
            .resolve(path)?
            .ok_or_else(|| wpi_patch::Error::FileNotFound(path.to_owned()))?;
        let owner_sid = owner_sid(&file)?;
        let saved_acl = save_file_name();

        run(
            "icacls /save",
            &file,
            Command::new("icacls")
                .arg(&file)
                .arg("/save")
                .arg(&saved_acl),
        )?;
        let taken = Taken {
            path: path.to_owned(),
            file: file.clone(),
            owner_sid,
            saved_acl,
        };

        let granted = (|| {
            run(
                "takeown /f",
                &file,
                Command::new("takeown").arg("/f").arg(&file),
            )?;
            let user = self.user_sid()?;
            run(
                "icacls /grant",
                &file,
                Command::new("icacls")
                    .arg(&file)
                    .arg("/grant")
                    .arg(format!("*{user}:F")),
            )
        })();
        match granted {
            Ok(()) => Ok(taken),
            Err(error) => {
                // Give back what was changed; the first error is the one to report.
                let _ = give_back(&taken);
                Err(error)
            }
        }
    }

    fn user_sid(&mut self) -> crate::Result<String> {
        if let Some(sid) = &self.user_sid {
            return Ok(sid.clone());
        }
        let sid = powershell(
            "[System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value",
            self.inner.root(),
            &[],
        )?;
        self.user_sid = Some(sid.clone());
        Ok(sid)
    }
}

/// A name for the output of `icacls /save` in the temporary folder.
fn save_file_name() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "wpi-imagepatch-acl-{}-{number}.txt",
        std::process::id()
    ))
}

fn ownership_error(tool: &str, file: &Path, message: impl Into<String>) -> Error {
    Error::Ownership {
        tool: tool.to_owned(),
        path: file.to_owned(),
        message: message.into(),
    }
}

/// Runs a tool and fails with its output when it does not succeed.
fn run(tool: &str, file: &Path, command: &mut Command) -> crate::Result<()> {
    let output = command
        .output()
        .map_err(|error| ownership_error(tool, file, error.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        let mut message = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.trim().is_empty() {
            message.push(' ');
            message.push_str(stderr.trim());
        }
        Err(ownership_error(
            tool,
            file,
            format!("{} ({message})", output.status),
        ))
    }
}

/// Runs a line of Windows PowerShell and returns what it printed. Values go
/// through environment variables, so that they are not parsed as code.
fn powershell(script: &str, file: &Path, values: &[(&str, &OsStr)]) -> crate::Result<String> {
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    // A module path of PowerShell 7 in the environment makes Windows
    // PowerShell load modules it cannot use.
    command.env_remove("PSModulePath");
    command.env("WPI_IMAGEPATCH_PATH", file);
    for (name, value) in values {
        command.env(name, value);
    }
    let output = command
        .output()
        .map_err(|error| ownership_error("powershell", file, error.to_string()))?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ownership_error(
            "powershell",
            file,
            format!("{} ({text} {})", output.status, stderr.trim()),
        ));
    }
    Ok(text)
}

fn owner_sid(file: &Path) -> crate::Result<String> {
    let sid = powershell(
        "(Get-Acl -LiteralPath $env:WPI_IMAGEPATCH_PATH).GetOwner([System.Security.Principal.SecurityIdentifier]).Value",
        file,
        &[],
    )?;
    if sid.starts_with("S-") {
        Ok(sid)
    } else {
        Err(ownership_error(
            "Get-Acl",
            file,
            format!("no owner in \"{sid}\""),
        ))
    }
}

/// The access list in the output of `icacls /save`: UTF-16, the name of the
/// file on the first line and the list in SDDL on the second.
fn saved_sddl(saved: &Path) -> Option<String> {
    let bytes = std::fs::read(saved).ok()?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let sddl = text.lines().nth(1)?.trim().to_owned();
    (!sddl.is_empty()).then_some(sddl)
}

/// Sets the owner back, then the access list. Both are tried; the first
/// error is returned. The saved access list is removed when it was used.
///
/// `icacls /restore` needs the restore privilege, which only an elevated
/// process has. Without it the access list is written with the .NET
/// security classes of Windows PowerShell, which the owner of a file may do.
fn give_back(taken: &Taken) -> crate::Result<()> {
    let owner = run(
        "icacls /setowner",
        &taken.file,
        Command::new("icacls")
            .arg(&taken.file)
            .arg("/setowner")
            .arg(format!("*{}", taken.owner_sid)),
    );
    // `icacls /restore` takes the folder; the saved list names the file in it.
    let folder = taken.file.parent().unwrap_or(Path::new("."));
    let acl = run(
        "icacls /restore",
        &taken.file,
        Command::new("icacls")
            .arg(folder)
            .arg("/restore")
            .arg(&taken.saved_acl),
    )
    .or_else(|error| {
        let Some(sddl) = saved_sddl(&taken.saved_acl) else {
            return Err(error);
        };
        powershell(
            "$file = Get-Item -LiteralPath $env:WPI_IMAGEPATCH_PATH -Force; \
             $acl = $file.GetAccessControl('Access'); \
             $acl.SetSecurityDescriptorSddlForm($env:WPI_IMAGEPATCH_SDDL, 'Access'); \
             $file.SetAccessControl($acl)",
            &taken.file,
            &[("WPI_IMAGEPATCH_SDDL", OsStr::new(&sddl))],
        )
        .map(drop)
        .map_err(|_| error)
    });
    if acl.is_ok() {
        let _ = std::fs::remove_file(&taken.saved_acl);
    }
    owner.and(acl)
}

fn to_patch_error(path: &str, error: Error) -> wpi_patch::Error {
    match error {
        Error::Patch(error) => error,
        error => wpi_patch::Error::Io {
            path: path.to_owned(),
            source: io::Error::other(error),
        },
    }
}

impl PatchTarget for OwnershipTarget {
    fn exists(&mut self, path: &str) -> wpi_patch::Result<bool> {
        self.inner.exists(path)
    }

    fn read(&mut self, path: &str) -> wpi_patch::Result<Vec<u8>> {
        self.inner.read(path)
    }

    fn digest(&mut self, path: &str) -> wpi_patch::Result<FileDigest> {
        self.inner.digest(path)
    }

    fn start_patching(&mut self, path: &str) -> wpi_patch::Result<()> {
        let taken = self
            .take(path)
            .map_err(|error| to_patch_error(path, error))?;
        self.taken.push(taken);
        Ok(())
    }

    fn write_at(&mut self, path: &str, offset: u64, bytes: &[u8]) -> wpi_patch::Result<()> {
        self.inner.write_at(path, offset, bytes)
    }

    fn finish_patching(&mut self, path: &str) -> wpi_patch::Result<()> {
        let Some(index) = self.taken.iter().position(|taken| taken.path == path) else {
            return Ok(());
        };
        let taken = self.taken.remove(index);
        give_back(&taken).map_err(|error| to_patch_error(path, error))
    }
}

impl Drop for OwnershipTarget {
    fn drop(&mut self) {
        for taken in self.taken.drain(..) {
            let _ = give_back(&taken);
        }
    }
}
