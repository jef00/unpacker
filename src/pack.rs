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
    /// Leave out files and folders whose *name* matches one of these, at any
    /// depth. `*` and `?` are wildcards; case doesn't matter.
    pub exclude: Vec<String>,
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
            exclude: Vec::new(),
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
    let total = size_of(input, &opts.exclude).map_err(|e| e.to_string())?;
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
    add(&mut builder, input, &name.to_string_lossy(), &opts.exclude)?;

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

/// Queues `path` as `name`, leaving out whatever `exclude` matches. A folder
/// with nothing to leave out goes in whole (rars keeps its times and modes).
fn add(builder: &mut Builder, path: &Path, name: &str, exclude: &[String]) -> Result<(), String> {
    let is_dir = fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_dir();
    if !is_dir || !contains_excluded(path, exclude).map_err(|e| e.to_string())? {
        return builder
            .add_path(path, name.as_bytes())
            .map_err(|e| e.to_string());
    }
    builder
        .add_directory(name.as_bytes().to_vec(), None, None)
        .map_err(|e| e.to_string())?;
    for child in children(path).map_err(|e| e.to_string())? {
        let Some(child_name) = child.file_name() else {
            continue;
        };
        let child_name = child_name.to_string_lossy();
        if !is_excluded(&child_name, exclude) {
            add(builder, &child, &format!("{name}/{child_name}"), exclude)?;
        }
    }
    Ok(())
}

/// A folder's entries, sorted, so the same folder packs the same way twice.
fn children(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

/// Whether anything inside `dir`, at any depth, is to be left out.
fn contains_excluded(dir: &Path, exclude: &[String]) -> io::Result<bool> {
    if exclude.is_empty() {
        return Ok(false);
    }
    for child in children(dir)? {
        let name = child.file_name().unwrap_or_default().to_string_lossy();
        if is_excluded(&name, exclude)
            || (fs::symlink_metadata(&child)?.is_dir() && contains_excluded(&child, exclude)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn is_excluded(name: &str, exclude: &[String]) -> bool {
    exclude.iter().any(|pattern| wildcard_match(pattern, name))
}

/// `*` = any run of characters, `?` = one character; case-insensitive.
fn wildcard_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    // Classic greedy match with backtracking to the last `*`.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ni));
                pi += 1;
            }
            Some(&c) if c == '?' || c == n[ni] => {
                pi += 1;
                ni += 1;
            }
            _ => match star {
                Some((sp, sn)) => {
                    pi = sp + 1;
                    ni = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Total size of a file, or of everything in a folder that isn't excluded
/// (links not followed).
pub fn size_of(path: &Path, exclude: &[String]) -> io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    let mut total = 0;
    for child in children(path)? {
        let name = child.file_name().unwrap_or_default().to_string_lossy();
        if !is_excluded(&name, exclude) {
            total += size_of(&child, exclude)?;
        }
    }
    Ok(total)
}

/// Removes what was packed: a file, or a folder and everything in it,
/// *except* what was excluded. Folders that still hold excluded things stay.
pub fn remove_input(path: &Path, exclude: &[String]) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    if exclude.is_empty() {
        return fs::remove_dir_all(path);
    }
    for child in children(path)? {
        let name = child.file_name().unwrap_or_default().to_string_lossy();
        if !is_excluded(&name, exclude) {
            remove_input(&child, exclude)?;
        }
    }
    // Only goes if it's empty now; otherwise it holds excluded things.
    let _ = fs::remove_dir(path);
    Ok(())
}

fn label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        for (pattern, name) in [
            ("downloads", "downloads"),
            ("downloads", "Downloads"),
            ("*.mkv", "Movie (2024).MKV"),
            ("*", "anything"),
            ("ep??.srt", "ep01.srt"),
            ("*cache*", "__pycache__"),
            ("a*b*c", "a-x-b-y-c"),
        ] {
            assert!(wildcard_match(pattern, name), "{pattern} vs {name}");
        }
        for (pattern, name) in [
            ("downloads", "downloads2"),
            ("*.mkv", "movie.mkv.part"),
            ("ep??.srt", "ep1.srt"),
            ("a*b*c", "a-x-b-y"),
            ("", "x"),
        ] {
            assert!(!wildcard_match(pattern, name), "{pattern} vs {name}");
        }
    }
}
