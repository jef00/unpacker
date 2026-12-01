//! Packing: files or folders → store-only RAR5 archives, split into parts
//! the size Telegram takes. The opposite of everything else in this crate.
//!
//! - Store-only by default (video doesn't shrink anyway, and this runs at
//!   disk speed); [`PackOptions`] has everything else rars can write:
//!   compression level, solid, password (with or without hidden names),
//!   recovery record, comment, RAR 4/5/7 format.
//! - Fits in one part: `<name>.rar`. Bigger: `<name>.part01.rar`, … next
//!   to what was packed. A file's archive drops its extension, like WinRAR:
//!   `movie.mkv` → `movie.rar`.
//! - Never overwrites: if the first archive name is taken, nothing is written.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rars::{ArchiveVersion, Builder, WriteProgressEvent, WriterResources};

pub const MIB: u64 = 1024 * 1024;

/// Telegram Premium takes files up to 4000 MiB; stay a little below.
pub const DEFAULT_PART_BYTES: u64 = 3995 * MIB;

/// Room for the archive's own headers when deciding "fits in one part":
/// 1 MiB, or less for tiny parts.
fn header_room(part_bytes: u64) -> u64 {
    (part_bytes / 64).min(MIB)
}

/// RAR flavours the packer can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// RAR 4 (2011): for very old unpackers only. Splits are built in memory.
    Rar4,
    /// RAR 5: what WinRAR writes by default. Opens everywhere.
    Rar5,
    /// RAR 7: RAR 5 with dictionaries over 4 GB. Needs WinRAR 7 to open.
    Rar7,
}

impl Format {
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "rar4" | "4" => Some(Self::Rar4),
            "rar5" | "5" => Some(Self::Rar5),
            "rar7" | "7" => Some(Self::Rar7),
            _ => None,
        }
    }

    fn version(self) -> ArchiveVersion {
        match self {
            Self::Rar4 => ArchiveVersion::Rar40,
            Self::Rar5 => ArchiveVersion::Rar50,
            Self::Rar7 => ArchiveVersion::Rar70,
        }
    }
}

/// How to pack. `Default` is what Telegram uploads need: store-only RAR 5
/// in 3995 MiB parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackOptions {
    pub part_bytes: u64,
    /// 0 = store (no compression) … 5 = best.
    pub level: u8,
    /// Compress files against each other: smaller for many similar files,
    /// but one damaged byte breaks everything after it.
    pub solid: bool,
    pub password: Option<String>,
    /// Also hide the file names (needs a password).
    pub encrypt_headers: bool,
    /// Recovery record, as a percentage of the archive: lets `--repair`
    /// fix that much damage.
    pub recovery_percent: Option<u64>,
    pub comment: Option<String>,
    pub format: Format,
}

impl Default for PackOptions {
    fn default() -> Self {
        Self {
            part_bytes: DEFAULT_PART_BYTES,
            level: 0,
            solid: false,
            password: None,
            encrypt_headers: false,
            recovery_percent: None,
            comment: None,
            format: Format::Rar5,
        }
    }
}

/// RAR 4 splits are built in memory by rars; refuse ones that wouldn't fit.
const RAR4_SPLIT_LIMIT: u64 = 1024 * MIB;

/// Packs one file or folder next to itself and returns the parts written.
/// `progress` gets the number of bytes packed so far, out of [`size_of`].
pub fn pack(
    input: &Path,
    opts: &PackOptions,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<Vec<PathBuf>, String> {
    let part_bytes = opts.part_bytes;
    if opts.encrypt_headers && opts.password.is_none() {
        return Err("hiding file names needs a password.".into());
    }
    if opts.solid && opts.level == 0 {
        return Err("solid needs compression (a level of 1 or more).".into());
    }
    let meta = fs::symlink_metadata(input).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        return Err("links aren't packed; pack what it points to instead.".into());
    }
    let name = input
        .file_name()
        .ok_or("can't pack a drive or root folder.")?;
    let base: OsString = if meta.is_dir() {
        name.to_os_string()
    } else {
        input.file_stem().unwrap_or(name).to_os_string()
    };
    let dir = input.parent().unwrap_or(Path::new("."));
    let total = size_of(input).map_err(|e| e.to_string())?;
    let split = total > part_bytes.saturating_sub(header_room(part_bytes));
    if split && opts.format == Format::Rar4 && total > RAR4_SPLIT_LIMIT {
        return Err("RAR 4 parts are built in memory; use RAR 5 for anything over 1 GB.".into());
    }

    let mut first = base;
    // RAR 4 names its parts name.rar, name.r00, name.r01, …
    first.push(if split && opts.format != Format::Rar4 {
        ".part01.rar"
    } else {
        ".rar"
    });
    let first = dir.join(first);
    if first.exists() {
        return Err(format!(
            "\"{}\" already exists. Move or delete it first.",
            label(&first)
        ));
    }

    let mut builder = Builder::new(opts.format.version())
        .store(opts.level == 0)
        .compression_level((opts.level > 0).then_some(opts.level))
        .solid(opts.solid)
        .password(opts.password.as_ref().map(|p| p.as_bytes().to_vec()))
        .header_encryption(opts.encrypt_headers)
        .recovery_percent(opts.recovery_percent)
        .comment(opts.comment.as_ref().map(|c| c.as_bytes().to_vec()));
    if split {
        let size = usize::try_from(part_bytes).map_err(|_| "the part size is too big.")?;
        builder = builder.volume_size(Some(size));
    }
    builder
        .add_path(input, name.to_string_lossy().as_bytes())
        .map_err(|e| e.to_string())?;

    let report = |event: WriteProgressEvent<'_>| {
        if let WriteProgressEvent::Advanced {
            completed_bytes, ..
        } = event
        {
            progress(completed_bytes);
        }
    };
    let written = if split {
        builder.write_volumes_to_path(&first, false, &WriterResources::default(), Some(&report))
    } else {
        builder
            .write_to_path(&first, Some(&report))
            .map(|()| vec![first.clone()])
    };
    written.map_err(|e| e.to_string())
}

/// Total size of a file, or of everything in a folder (links not followed).
pub fn size_of(path: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        total += size_of(&entry?.path())?;
    }
    Ok(total)
}

/// Removes what was packed: a file, or a folder and everything in it.
pub fn remove_input(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
